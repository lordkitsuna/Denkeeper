//! `/api/v3/movie` (upstream Radarr's `MovieController`, `MovieLookupController`,
//! `AddMovieService` and `AddMovieValidator`; D98, D101).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use denkeeper_api::{
    AlternativeTitleResource, MovieCollectionResource, MovieRequest, MovieResource,
    MovieStatisticsResource, parse_minimum_availability,
};
use denkeeper_db::commands::{self, Priority, Trigger};
use denkeeper_db::library;
use denkeeper_db::movies::{self, MovieFileRow, MovieMetadata, MovieRow, NewMovie};
use denkeeper_metadata::MovieCandidate;
use denkeeper_organizer::movie_file_name_builder::{MovieNamingConfig, NamingMovie, movie_folder};
use denkeeper_parser::language::{IsoLanguage, Language};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::movie_file_routes::file_resource;
use crate::api::movie_history_routes::RecordedMovies;
use crate::api::query::Query;
use crate::api::series_add::{Failures, blank, text_value};
use crate::api::series_edit::read_body;
use crate::disk;

const ALREADY_ADDED: &str = "This movie has already been added";

/// The movie as Radarr shows it. `alternative_titles` are this movie's;
/// `roots` the movie root folders, for `rootFolderPath`; `file` its file
/// and that file's resource.
fn resource(
    row: &MovieRow,
    alternative_titles: &[(i32, i32, String, String, String)],
    roots: &[library::RootFolder],
    file: Option<&(MovieFileRow, Value)>,
    now: DateTime<Utc>,
) -> MovieResource {
    // Radarr's `MovieStatistics`: its one file's count, size and group.
    let statistics = file.map_or_else(MovieStatisticsResource::default, |(file, _)| {
        MovieStatisticsResource {
            movie_file_count: 1,
            size_on_disk: file.size,
            release_groups: file
                .release_group
                .clone()
                .filter(|group| !group.trim().is_empty())
                .into_iter()
                .collect(),
        }
    });
    let path = disk::clean_path(&row.path);
    let root_folder_path = roots
        .iter()
        .filter(|root| disk::is_parent_path(&root.path, &path))
        .max_by_key(|root| root.path.len())
        .map(|root| root.path.clone())
        .or_else(|| {
            std::path::Path::new(&path)
                .parent()
                .map(|parent| parent.display().to_string())
        });
    let folder = std::path::Path::new(&path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    MovieResource {
        id: row.id,
        title: row.title.clone(),
        original_title: row.original_title.clone(),
        original_language: language_value(row.original_language.as_deref()),
        alternate_titles: alternative_titles
            .iter()
            .filter(|(movie_id, ..)| *movie_id == row.id)
            .map(
                |(movie_id, id, title, clean, source)| AlternativeTitleResource {
                    id: *id,
                    source_type: source.clone(),
                    movie_metadata_id: *movie_id,
                    title: title.clone(),
                    clean_title: clean.clone(),
                },
            )
            .collect(),
        secondary_year: row.secondary_year,
        secondary_year_source_id: 0,
        sort_title: row.sort_title.clone(),
        size_on_disk: statistics.size_on_disk,
        status: row.status.clone(),
        overview: row.overview.clone(),
        in_cinemas: row.in_cinemas,
        physical_release: row.physical_release,
        digital_release: row.digital_release,
        release_date: release_date(
            &row.minimum_availability,
            row.in_cinemas,
            row.digital_release,
            row.physical_release,
        ),
        physical_release_note: None,
        images: with_urls(&row.images),
        website: row.website.clone(),
        remote_poster: remote_poster(&row.images),
        year: row.year,
        you_tube_trailer_id: row.youtube_trailer_id.clone(),
        studio: row.studio.clone(),
        path: Some(row.path.clone()),
        quality_profile_id: row.quality_profile_id,
        has_file: file.is_some(),
        movie_file_id: file.map_or(0, |(file, _)| file.id),
        monitored: row.monitored,
        minimum_availability: row.minimum_availability.clone(),
        is_available: is_available(
            &row.minimum_availability,
            row.in_cinemas,
            row.digital_release,
            row.physical_release,
            now,
        ),
        folder_name: Some(row.path.clone()),
        runtime: row.runtime,
        clean_title: row.clean_title.clone(),
        imdb_id: row.imdb_id.clone(),
        tmdb_id: row.tmdb_id,
        title_slug: row.title_slug.clone(),
        root_folder_path,
        folder,
        certification: row.certification.clone(),
        genres: row.genres.clone(),
        keywords: row.keywords.clone(),
        tags: row.tags.clone(),
        added: row.added,
        add_options: row.add_options.clone(),
        ratings: row.ratings.clone(),
        movie_file: file.map(|(_, resource)| resource.clone()),
        collection: collection(row.collection_tmdb_id, row.collection_title.as_deref()),
        popularity: row.popularity,
        last_search_time: row.last_search_time,
        statistics,
    }
}

/// A lookup result not in the library: no id or path, its folder name as
/// the default folder format builds it.
fn candidate_resource(
    candidate: &MovieCandidate,
    naming: &MovieNamingConfig,
    now: DateTime<Utc>,
) -> MovieResource {
    let meta = &candidate.metadata;
    MovieResource {
        id: 0,
        title: meta.title.clone(),
        original_title: meta.original_title.clone(),
        original_language: language_value(meta.original_language.as_deref()),
        alternate_titles: meta
            .alternative_titles
            .iter()
            .map(|(title, clean)| AlternativeTitleResource {
                id: 0,
                source_type: "tmdb".to_owned(),
                movie_metadata_id: 0,
                title: title.clone(),
                clean_title: clean.clone(),
            })
            .collect(),
        secondary_year: meta.secondary_year,
        secondary_year_source_id: 0,
        sort_title: meta.sort_title.clone(),
        size_on_disk: 0,
        status: meta.status.clone(),
        overview: meta.overview.clone(),
        in_cinemas: meta.in_cinemas,
        physical_release: meta.physical_release,
        digital_release: meta.digital_release,
        release_date: release_date(
            "released",
            meta.in_cinemas,
            meta.digital_release,
            meta.physical_release,
        ),
        physical_release_note: None,
        images: with_urls(&meta.images),
        website: meta.website.clone(),
        remote_poster: remote_poster(&meta.images),
        year: meta.year,
        you_tube_trailer_id: meta.youtube_trailer_id.clone(),
        studio: meta.studio.clone(),
        path: None,
        quality_profile_id: 0,
        has_file: false,
        movie_file_id: 0,
        monitored: false,
        minimum_availability: "released".to_owned(),
        is_available: is_available(
            "released",
            meta.in_cinemas,
            meta.digital_release,
            meta.physical_release,
            now,
        ),
        folder_name: None,
        runtime: meta.runtime,
        clean_title: meta.clean_title.clone(),
        imdb_id: meta.imdb_id.clone(),
        tmdb_id: meta.tmdb_id,
        title_slug: candidate.title_slug.clone(),
        root_folder_path: None,
        folder: Some(folder_name(naming, meta)),
        certification: meta.certification.clone(),
        genres: meta.genres.clone(),
        keywords: meta.keywords.clone(),
        tags: Vec::new(),
        added: DateTime::<Utc>::MIN_UTC,
        add_options: None,
        ratings: meta.ratings.clone(),
        movie_file: None,
        collection: collection(meta.collection_tmdb_id, meta.collection_title.as_deref()),
        popularity: meta.popularity,
        last_search_time: None,
        statistics: MovieStatisticsResource::default(),
    }
}

fn collection(tmdb_id: Option<i32>, title: Option<&str>) -> Option<MovieCollectionResource> {
    Some(MovieCollectionResource {
        title: title?.to_owned(),
        tmdb_id: tmdb_id?,
    })
}

/// `{id, name}` of the movie's original language; English when TMDB's code
/// is unknown, as upstream's `MapMovie`.
fn language_value(code: Option<&str>) -> Value {
    let language = code
        .and_then(IsoLanguage::find)
        .map_or(Language::ENGLISH, |iso| iso.language);
    json!({"id": language.id, "name": language.name})
}

/// Images with `url` set to the remote one; a local copy's address
/// replaces it where there is one (D147).
fn with_urls(images: &Value) -> Value {
    let mut images = images.clone();
    if let Some(list) = images.as_array_mut() {
        for image in list {
            let remote = image.get("remoteUrl").cloned().unwrap_or(Value::Null);
            image["url"] = remote;
        }
    }
    images
}

fn remote_poster(images: &Value) -> Option<String> {
    images.as_array()?.iter().find_map(|image| {
        (image.get("coverType")?.as_str()? == "poster")
            .then(|| image.get("remoteUrl")?.as_str().map(str::to_owned))
            .flatten()
    })
}

/// Upstream's `Movie.GetReleaseDate`.
fn release_date(
    minimum: &str,
    in_cinemas: Option<DateTime<Utc>>,
    digital: Option<DateTime<Utc>>,
    physical: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    if minimum == "tba" || minimum == "announced" {
        return [in_cinemas, digital, physical].into_iter().flatten().min();
    }
    if minimum == "inCinemas" && in_cinemas.is_some() {
        return in_cinemas;
    }
    if digital.is_some() || physical.is_some() {
        return [digital, physical].into_iter().flatten().min();
    }
    in_cinemas.map(|date| date + Duration::days(90))
}

/// Upstream's `Movie.IsAvailable()` (no delay).
fn is_available(
    minimum: &str,
    in_cinemas: Option<DateTime<Utc>>,
    digital: Option<DateTime<Utc>>,
    physical: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    if minimum == "tba" || minimum == "announced" {
        return true;
    }
    let from = if minimum == "inCinemas" && in_cinemas.is_some() {
        in_cinemas
    } else if physical.is_some() || digital.is_some() {
        [physical, digital].into_iter().flatten().min()
    } else {
        in_cinemas.map(|date| date + Duration::days(90))
    };
    from.is_some_and(|from| now >= from)
}

/// What naming reads of a movie's metadata.
pub(crate) fn naming_movie(meta: &MovieMetadata) -> NamingMovie {
    NamingMovie {
        title: meta.title.clone(),
        original_title: meta.original_title.clone(),
        year: meta.year,
        imdb_id: meta.imdb_id.clone(),
        tmdb_id: meta.tmdb_id.into(),
        certification: meta.certification.clone(),
        collection_title: meta.collection_title.clone(),
        translations: meta
            .translations
            .iter()
            .map(|translation| (translation.language_id, translation.title.clone()))
            .collect(),
    }
}

/// Radarr's `GetMovieFolder`: the movie folder format's name.
fn folder_name(config: &MovieNamingConfig, meta: &MovieMetadata) -> String {
    movie_folder(config, &naming_movie(meta))
}

pub(crate) async fn resources(
    api: &ApiState,
    rows: &[MovieRow],
) -> Result<Vec<MovieResource>, ApiError> {
    let ids: Vec<i32> = rows.iter().map(|row| row.id).collect();
    let titles = movies::alternative_titles(&api.pool, &ids).await?;
    let roots = library::movie_root_folders(&api.pool).await?;
    let files = movies::movie_files(&api.pool, Some(&ids), None).await?;
    let mut by_movie = std::collections::HashMap::new();
    if !files.is_empty() {
        let with_files: Vec<i32> = files.iter().map(|file| file.movie_id).collect();
        let recorded = RecordedMovies::load(api, &with_files).await?;
        for file in files {
            if let Some(movie) = recorded.movie(file.movie_id) {
                let shown = file_resource(&recorded, movie, &file);
                let shown = serde_json::to_value(shown).unwrap_or(Value::Null);
                by_movie.insert(file.movie_id, (file, shown));
            }
        }
    }
    let now = Utc::now();
    let mut shown: Vec<MovieResource> = rows
        .iter()
        .map(|row| resource(row, &titles, &roots, by_movie.get(&row.id), now))
        .collect();
    // Radarr's `ConvertToLocalUrls`: the covers kept on disk (D147).
    let url_base = api.url_base.clone();
    shown = tokio::task::spawn_blocking(move || {
        let root = crate::media_cover::root_folder();
        for movie in &mut shown {
            crate::media_cover::add_local_movie_urls(&mut movie.images, &url_base, &root, movie.id);
        }
        shown
    })
    .await
    .map_err(|error| ApiError::Internal(format!("cover check failed: {error}")))?;
    Ok(shown)
}

/// One movie's resource; `NotFound` if it is gone.
pub(crate) async fn movie_resource(api: &ApiState, id: i32) -> Result<MovieResource, ApiError> {
    let row = movies::movie(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    resources(api, std::slice::from_ref(&row))
        .await?
        .pop()
        .ok_or(ApiError::NotFound)
}

/// Every movie, or the one with `tmdbId`.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let rows = match query.int("tmdbId")? {
        Some(tmdb_id) => movies::movie_by_tmdb_id(&api.pool, tmdb_id)
            .await?
            .into_iter()
            .collect(),
        None => movies::movies(&api.pool).await?,
    };
    Ok(Json(resources(&api, &rows).await?))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<MovieResource>, ApiError> {
    Ok(Json(movie_resource(&api, id).await?))
}

fn tmdb(api: &ApiState) -> Result<&denkeeper_metadata::tmdb::TmdbClient, ApiError> {
    api.tmdb.as_deref().ok_or_else(|| {
        ApiError::Unavailable(
            "Movie lookup needs TMDB: set [metadata] tmdb_api_key or DENKEEPER_TMDB_API_KEY"
                .to_owned(),
        )
    })
}

/// Candidates for a term; those in the library come as the library has
/// them, as upstream.
async fn lookup_term(api: &ApiState, term: &str) -> Result<Vec<MovieResource>, ApiError> {
    let country = movies::movie_certification_country(&api.pool).await?;
    let candidates = denkeeper_metadata::lookup_movies(tmdb(api)?, term, &country)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "movie lookup failed at TMDB");
            ApiError::Unavailable(format!("TMDB lookup failed: {error}"))
        })?;
    let naming = movies::movie_naming_config(&api.pool).await?;
    let now = Utc::now();
    let mut found = Vec::with_capacity(candidates.len());
    for candidate in &candidates {
        match movies::movie_by_tmdb_id(&api.pool, candidate.metadata.tmdb_id).await? {
            Some(row) => found.extend(resources(api, std::slice::from_ref(&row)).await?),
            None => found.push(candidate_resource(candidate, &naming, now)),
        }
    }
    Ok(found)
}

pub async fn lookup(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    Ok(Json(
        lookup_term(&api, query.text("term").unwrap_or("")).await?,
    ))
}

/// One movie by TMDB id; 404 when TMDB doesn't know it.
pub async fn lookup_tmdb(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<MovieResource>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let id = query.int("tmdbId")?.unwrap_or(0);
    lookup_term(&api, &format!("tmdb:{id}"))
        .await?
        .pop()
        .map(Json)
        .ok_or(ApiError::NotFound)
}

/// One movie by IMDb id; 404 when TMDB doesn't know it.
pub async fn lookup_imdb(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<MovieResource>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let id = query.text("imdbId").unwrap_or("").trim().to_owned();
    lookup_term(&api, &format!("imdb:{id}"))
        .await?
        .pop()
        .map(Json)
        .ok_or(ApiError::NotFound)
}

/// Upstream's path rules for a movie folder, across both libraries' root
/// folders: valid, not a root folder, not another movie's, not above one,
/// not a system folder.
fn movie_path_failure(
    raw: &str,
    roots: &[String],
    movie_paths: &[String],
) -> Option<(&'static str, String)> {
    if !disk::is_valid_path(raw) {
        return Some(("PathValidator", format!("Invalid Path: '{raw}'")));
    }
    let path = disk::clean_path(raw);
    if roots.contains(&path) {
        return Some((
            "RootFolderValidator",
            format!("Path '{path}' is already configured as a root folder"),
        ));
    }
    if movie_paths.contains(&path) {
        return Some((
            "MoviePathValidator",
            format!("Path '{path}' is already configured for another movie"),
        ));
    }
    if movie_paths
        .iter()
        .any(|existing| disk::is_parent_path(&path, existing))
    {
        return Some((
            "MovieAncestorValidator",
            format!("Path '{path}' is an ancestor of an existing movie"),
        ));
    }
    if let Some((relation, folder)) = disk::system_folder(&path) {
        return Some((
            "SystemFolderValidator",
            format!("Path '{path}' is {relation} system folder {folder}"),
        ));
    }
    None
}

async fn all_roots(api: &ApiState) -> Result<(Vec<library::RootFolder>, Vec<String>), ApiError> {
    let movie_roots = library::movie_root_folders(&api.pool).await?;
    let mut roots: Vec<String> = movie_roots.iter().map(|root| root.path.clone()).collect();
    roots.extend(
        library::root_folders(&api.pool)
            .await?
            .into_iter()
            .map(|root| root.path),
    );
    Ok((movie_roots, roots))
}

async fn movie_paths(api: &ApiState, except: Option<i32>) -> Result<Vec<String>, ApiError> {
    let mut paths = Vec::new();
    for row in movies::movies(&api.pool).await? {
        if Some(row.id) != except {
            paths.push(disk::clean_path(&row.path));
        }
    }
    Ok(paths)
}

pub(crate) async fn profile_exists(api: &ApiState, id: i32) -> Result<bool, ApiError> {
    Ok(movies::movie_quality_profiles(&api.pool)
        .await?
        .iter()
        .any(|profile| profile.id == id))
}

/// 201 with the movie; 400 with upstream's validation failures. The
/// movie is written with TMDB's details at once.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: MovieRequest = read_body(&headers, &body, "movie")?;
    let minimum = match request.minimum_availability.as_deref() {
        None => "released",
        Some(text) => parse_minimum_availability(text)
            .ok_or_else(|| ApiError::BadRequest(format!("Invalid minimumAvailability: {text}")))?,
    };
    let (movie_roots, roots) = all_roots(&api).await?;
    let paths = movie_paths(&api, None).await?;
    let mut failures = Failures::default();
    let tmdb_id = request.tmdb_id.unwrap_or(0);
    if tmdb_id <= 0 {
        failures.add(
            "TmdbId",
            "GreaterThanValidator",
            "'Tmdb Id' must be greater than '0'.".to_owned(),
            json!(tmdb_id),
        );
    }
    let path = request.path.as_deref();
    let root = request.root_folder_path.as_deref();
    if !blank(path) {
        if let Some((code, message)) = movie_path_failure(path.unwrap_or_default(), &roots, &paths)
        {
            failures.add("Path", code, message, text_value(path));
        }
    } else if blank(root) {
        failures.empty("Path", "Path", text_value(path));
        failures.empty("RootFolderPath", "Root Folder Path", text_value(root));
    } else {
        let raw = root.unwrap_or_default();
        if !disk::is_valid_path(raw) {
            failures.add(
                "RootFolderPath",
                "PathValidator",
                format!("Invalid Path: '{raw}'"),
                text_value(root),
            );
        } else if !movie_roots
            .iter()
            .any(|folder| folder.path == disk::clean_path(raw))
        {
            failures.add(
                "RootFolderPath",
                "RootFolderExistsValidator",
                format!("Root folder '{raw}' does not exist"),
                text_value(root),
            );
        }
    }
    let profile = request.quality_profile_id.unwrap_or(0);
    if !profile_exists(&api, profile).await? {
        failures.add(
            "QualityProfileId",
            "QualityProfileExistsValidator",
            "Quality Profile does not exist".to_owned(),
            json!(profile),
        );
    }
    failures.into_result()?;
    if movies::movie_by_tmdb_id(&api.pool, tmdb_id)
        .await?
        .is_some()
    {
        return Err(ApiError::Validation(vec![
            denkeeper_api::ValidationFailure::rule(
                "TmdbId",
                "MovieExistsValidator",
                ALREADY_ADDED.to_owned(),
                json!(tmdb_id),
            ),
        ]));
    }
    let details = match tmdb(&api)?.movie_details(i64::from(tmdb_id)).await {
        Ok(details) => details,
        Err(denkeeper_metadata::tmdb::TmdbError::NotFound(_)) => {
            return Err(ApiError::BadRequest(format!(
                "A movie with this ID was not found ({tmdb_id})"
            )));
        }
        Err(error) => {
            return Err(ApiError::Unavailable(format!(
                "TMDB lookup failed: {error}"
            )));
        }
    };
    let metadata: MovieMetadata = denkeeper_metadata::movie_metadata(
        &details,
        &movies::movie_certification_country(&api.pool).await?,
        Utc::now(),
    );
    let movie_path = match path.filter(|path| !path.trim().is_empty()) {
        Some(path) => disk::clean_path(path),
        None => {
            let built = format!(
                "{}/{}",
                disk::clean_path(root.unwrap_or_default()),
                folder_name(&movies::movie_naming_config(&api.pool).await?, &metadata)
            );
            if let Some((code, message)) = movie_path_failure(&built, &roots, &paths) {
                return Err(ApiError::Validation(vec![
                    denkeeper_api::ValidationFailure::rule("Path", code, message, json!(built)),
                ]));
            }
            built
        }
    };
    let tags = request.tags.clone().unwrap_or_default();
    let known: Vec<i32> = library::tags(&api.pool)
        .await?
        .iter()
        .map(|tag| tag.id)
        .collect();
    if let Some(unknown) = tags.iter().find(|tag| !known.contains(tag)) {
        return Err(ApiError::BadRequest(format!(
            "Tag {unknown} does not exist"
        )));
    }
    let add_options = request
        .add_options
        .as_ref()
        .map(|options| serde_json::to_value(options).unwrap_or(Value::Null));
    let new = NewMovie {
        title_slug: denkeeper_metadata::movie_title_slug(&metadata.title, metadata.tmdb_id),
        metadata,
        path: movie_path,
        monitored: request.monitored.unwrap_or(true),
        minimum_availability: minimum.to_owned(),
        quality_profile_id: profile,
        tags,
        add_options,
    };
    let mut transaction = api.pool.begin().await?;
    let id = match movies::insert_movie(&mut transaction, &new).await {
        Ok(id) => id,
        Err(denkeeper_db::sqlx::Error::Database(error)) if error.is_unique_violation() => {
            return Err(ApiError::Validation(vec![
                denkeeper_api::ValidationFailure::rule(
                    "TmdbId",
                    "MovieExistsValidator",
                    ALREADY_ADDED.to_owned(),
                    json!(tmdb_id),
                ),
            ]));
        }
        Err(error) => return Err(error.into()),
    };
    movies::update_movie_metadata(&mut transaction, id, &new.metadata).await?;
    // Radarr's `MovieAddedHandler`: refresh the new movie, which scans its
    // folder and then runs the add options (D153).
    let refresh = api
        .registry
        .new_command(
            "RefreshMovie",
            json!({"movieIds": [id], "isNewMovie": true}),
            Priority::Normal,
            Trigger::Unspecified,
        )
        .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
    commands::push_in(&mut transaction, &refresh).await?;
    transaction.commit().await?;
    tracing::info!(movie_id = id, title = %new.metadata.title, "movie added");
    let location = format!("{}/api/v3/movie/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(movie_resource(&api, id).await?),
    )
        .into_response())
}

/// 202 with the movie: the user's settings (monitored, minimum
/// availability, profile, path, tags). With `moveFiles=true` a new path
/// is where `MoveMovie` moves the folder to: the path changes when the
/// folder has moved (D145).
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let move_files = Query::parse(raw.as_deref())?.bool("moveFiles", false)?;
    let request: MovieRequest = read_body(&headers, &body, "movie")?;
    let current = movies::movie(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let minimum = match request.minimum_availability.as_deref() {
        None => current.minimum_availability.clone(),
        Some(text) => parse_minimum_availability(text)
            .ok_or_else(|| ApiError::BadRequest(format!("Invalid minimumAvailability: {text}")))?
            .to_owned(),
    };
    let mut failures = Failures::default();
    let profile = request
        .quality_profile_id
        .unwrap_or(current.quality_profile_id);
    if !profile_exists(&api, profile).await? {
        failures.add(
            "QualityProfileId",
            "QualityProfileExistsValidator",
            "Quality Profile does not exist".to_owned(),
            json!(profile),
        );
    }
    let path = match request
        .path
        .as_deref()
        .filter(|path| !path.trim().is_empty())
    {
        Some(raw) if disk::clean_path(raw) != disk::clean_path(&current.path) => {
            let (_, roots) = all_roots(&api).await?;
            let paths = movie_paths(&api, Some(id)).await?;
            if let Some((code, message)) = movie_path_failure(raw, &roots, &paths) {
                failures.add("Path", code, message, json!(raw));
            }
            disk::clean_path(raw)
        }
        _ => current.path.clone(),
    };
    failures.into_result()?;
    let tags = request.tags.clone().unwrap_or_else(|| current.tags.clone());
    let known: Vec<i32> = library::tags(&api.pool)
        .await?
        .iter()
        .map(|tag| tag.id)
        .collect();
    if let Some(unknown) = tags.iter().find(|tag| !known.contains(tag)) {
        return Err(ApiError::BadRequest(format!(
            "Tag {unknown} does not exist"
        )));
    }
    let mut transaction = api.pool.begin().await?;
    let (stored_path, pending) = movies::movie_path_for_move(&mut transaction, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let changed = disk::clean_path(&path) != disk::clean_path(&stored_path);
    let saved_path = if pending.is_some() && changed {
        tracing::warn!(
            movie_id = id,
            "movie is already being moved; path not changed"
        );
        stored_path.clone()
    } else if move_files && changed {
        movies::set_movie_pending_path(&mut transaction, id, &path).await?;
        let command = api
            .registry
            .new_command(
                "MoveMovie",
                json!({"movieId": id, "sourcePath": stored_path, "destinationPath": path}),
                Priority::Normal,
                Trigger::Manual,
            )
            .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
        commands::push_in(&mut transaction, &command).await?;
        stored_path.clone()
    } else {
        path
    };
    movies::update_movie_settings(
        &mut transaction,
        id,
        &movies::MovieSettings {
            monitored: request.monitored.unwrap_or(current.monitored),
            minimum_availability: minimum,
            quality_profile_id: profile,
            path: saved_path,
            tags,
        },
    )
    .await?;
    transaction.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(movie_resource(&api, id).await?)).into_response())
}

/// 200; the folder goes too with `deleteFiles=true` (recycled as a
/// series folder is, D54). `addImportExclusion` waits for movie import
/// lists (17i).
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<StatusCode, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let delete_files = query.bool("deleteFiles", false)?;
    if remove_movie(&api, id, delete_files).await? {
        Ok(StatusCode::OK)
    } else {
        Err(ApiError::NotFound)
    }
}

/// Deletes a movie, its covers, and with `delete_files` its folder (in
/// the background); `false` when there is no such movie.
pub(crate) async fn remove_movie(
    api: &ApiState,
    id: i32,
    delete_files: bool,
) -> Result<bool, ApiError> {
    let Some(row) = movies::movie(&api.pool, id).await? else {
        return Ok(false);
    };
    if !movies::delete_movie(&api.pool, id).await? {
        return Ok(false);
    }
    tracing::info!(movie_id = id, delete_files, "movie deleted");
    // Radarr's `MediaCoverService` on `MoviesDeletedEvent` (D147).
    let _ = tokio::task::spawn_blocking(move || {
        let root = crate::media_cover::root_folder();
        crate::media_cover::remove_covers(&crate::media_cover::movie_root(&root), id);
    })
    .await;
    if delete_files {
        let pool = api.pool.clone();
        tokio::spawn(async move {
            crate::import::series_folder::delete_series_folder(&pool, row.path).await;
        });
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> Option<DateTime<Utc>> {
        Some(
            DateTime::parse_from_rfc3339(text)
                .unwrap()
                .with_timezone(&Utc),
        )
    }

    #[test]
    fn availability_follows_upstream() {
        let cinemas = day("2026-01-01T00:00:00Z");
        let digital = day("2026-03-01T00:00:00Z");
        let now = day("2026-02-01T00:00:00Z").unwrap();
        assert!(is_available("announced", None, None, None, now));
        assert!(is_available("inCinemas", cinemas, digital, None, now));
        assert!(!is_available("released", cinemas, digital, None, now));
        assert!(
            !is_available("released", None, None, None, now),
            "no dates: never"
        );
        assert!(
            is_available(
                "released",
                cinemas,
                None,
                None,
                day("2026-04-01T00:00:00Z").unwrap()
            ),
            "90 days after cinemas"
        );
        assert_eq!(release_date("released", cinemas, digital, None), digital);
        assert_eq!(release_date("announced", cinemas, digital, None), cinemas);
        assert_eq!(
            release_date("released", cinemas, None, None),
            day("2026-04-01T00:00:00Z")
        );
    }

    #[test]
    fn folders_and_paths() {
        let naming = MovieNamingConfig::default();
        let meta = |title: &str, year| MovieMetadata {
            title: title.to_owned(),
            year,
            ..MovieMetadata::default()
        };
        assert_eq!(folder_name(&naming, &meta("Heat", 1995)), "Heat (1995)");
        // Radarr keeps the brackets around a missing year.
        assert_eq!(folder_name(&naming, &meta("Untitled", 0)), "Untitled ()");
        assert_eq!(
            folder_name(&naming, &meta("Mission: Impossible", 1996)),
            "Mission - Impossible (1996)"
        );
        let roots = vec!["/movies".to_owned(), "/tv".to_owned()];
        let paths = vec!["/movies/Heat (1995)".to_owned()];
        assert_eq!(
            movie_path_failure("/movies/Alien (1979)", &roots, &paths),
            None
        );
        assert_eq!(
            movie_path_failure("/tv", &roots, &paths).map(|f| f.0),
            Some("RootFolderValidator")
        );
        assert_eq!(
            movie_path_failure("/movies/Heat (1995)/", &roots, &paths).map(|f| f.0),
            Some("MoviePathValidator")
        );
        assert_eq!(
            movie_path_failure("relative", &roots, &paths).map(|f| f.0),
            Some("PathValidator")
        );
    }
}

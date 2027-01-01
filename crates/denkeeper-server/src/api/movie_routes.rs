//! `/api/v3/movie` (upstream Radarr's `MovieController`, `MovieLookupController`,
//! `AddMovieService` and `AddMovieValidator`; D98, D101).

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use denkeeper_api::{
    AlternativeTitleResource, MovieCollectionResource, MovieRequest, MovieResource,
    MovieStatisticsResource, parse_minimum_availability,
};
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, NewCommand, Priority, Trigger};
use denkeeper_db::library;
use denkeeper_db::movies::{self, MovieFileRow, MovieRow, NewMovie};
use denkeeper_metadata::{MovieCandidate, RELEASE_AFTER_CINEMAS};
use denkeeper_organizer::movie_file_name_builder::MovieNamingConfig;
use denkeeper_parser::language::{IsoLanguage, Language};
use denkeeper_parser::movie_language::MovieLanguage;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::movie_file_routes::file_resource;
use crate::api::movie_history_routes::RecordedMovies;
use crate::api::query::Query;
use crate::api::series_add::{Failures, blank, text_value};
use crate::disk;
use crate::movie_adding::{
    self, MovieAddChoices, MovieAddError, MovieFolder, folder_name, movie_path_failure,
};
use crate::movie_removal;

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
pub(crate) fn candidate_resource(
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
    in_cinemas.map(|date| date + RELEASE_AFTER_CINEMAS)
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
        in_cinemas.map(|date| date + RELEASE_AFTER_CINEMAS)
    };
    from.is_some_and(|from| now >= from)
}

/// How `GET /api/v3/movie` shows its movies (Radarr's `AllMovie`
/// options); everywhere else shows them as the default.
#[derive(Debug, Clone, Copy, Default)]
struct Shown {
    /// Radarr's `excludeLocalCovers`: no local cover addresses.
    exclude_local_covers: bool,
    /// Radarr's `languageId`: the title and overview from the movie's
    /// translation into it, when it has one.
    language: Option<MovieLanguage>,
}

pub(crate) async fn resources(
    api: &ApiState,
    rows: &[MovieRow],
) -> Result<Vec<MovieResource>, ApiError> {
    resources_shown(api, rows, Shown::default()).await
}

/// Radarr's `MovieResourceMapper.ToResource` with a translation: its
/// title (and the sort title from it) and its overview, else the movie's.
/// The first translation into the language is taken, as Radarr's
/// `GetTranslationFromDict`; without one the movie keeps its own.
async fn translate(
    api: &ApiState,
    shown: &mut [MovieResource],
    language: MovieLanguage,
) -> Result<(), ApiError> {
    let ids: Vec<i32> = shown.iter().map(|movie| movie.id).collect();
    let mut by_movie: std::collections::HashMap<i32, movies::MovieTranslation> =
        std::collections::HashMap::new();
    for (movie_id, translation) in movies::translations(&api.pool, &ids).await? {
        if translation.language_id == language.id {
            by_movie.entry(movie_id).or_insert(translation);
        }
    }
    for movie in shown {
        let Some(translation) = by_movie.remove(&movie.id) else {
            continue;
        };
        movie.sort_title =
            denkeeper_metadata::movie_sort_title(&translation.title, i64::from(movie.tmdb_id));
        movie.title = translation.title;
        if translation.overview.is_some() {
            movie.overview = translation.overview;
        }
    }
    Ok(())
}

async fn resources_shown(
    api: &ApiState,
    rows: &[MovieRow],
    options: Shown,
) -> Result<Vec<MovieResource>, ApiError> {
    let ids: Vec<i32> = rows.iter().map(|row| row.id).collect();
    // Grouped once: `resource` reads only its movie's.
    let mut titles: std::collections::HashMap<i32, Vec<_>> = std::collections::HashMap::new();
    for title in movies::alternative_titles(&api.pool, &ids).await? {
        titles.entry(title.0).or_default().push(title);
    }
    let roots = library::movie_root_folders(&api.pool).await?;
    let files = movies::movie_files(&api.pool, Some(&ids), None).await?;
    let mut by_movie = std::collections::HashMap::new();
    if !files.is_empty() {
        // The rows in hand, not read again (D181).
        let with_files: std::collections::HashSet<i32> =
            files.iter().map(|file| file.movie_id).collect();
        let recorded = RecordedMovies::from_rows(
            api,
            rows.iter()
                .filter(|row| with_files.contains(&row.id))
                .cloned()
                .collect(),
        )
        .await?;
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
        .map(|row| {
            let own = titles.get(&row.id).map_or(&[][..], Vec::as_slice);
            resource(row, own, &roots, by_movie.get(&row.id), now)
        })
        .collect();
    if let Some(language) = options.language {
        translate(api, &mut shown, language).await?;
    }
    if options.exclude_local_covers {
        return Ok(shown);
    }
    // Radarr's `ConvertToLocalUrls`: the covers kept on disk (D147).
    let url_base = api.url_base.clone();
    let root = api.folders.covers().to_path_buf();
    shown = tokio::task::spawn_blocking(move || {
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

/// Every movie, or the one with `tmdbId`. Radarr's `languageId` (above
/// 0) shows each movie's translation into that language where it has
/// one; `excludeLocalCovers` leaves the local cover addresses out, but
/// only of the whole list, as Radarr.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let language = match query.int("languageId")? {
        Some(id) if id > 0 => Some(
            MovieLanguage::by_id(id)
                .ok_or_else(|| ApiError::BadRequest(format!("Invalid languageId: {id}")))?,
        ),
        _ => None,
    };
    let tmdb_id = query.int("tmdbId")?;
    let options = Shown {
        exclude_local_covers: tmdb_id.is_none() && query.bool("excludeLocalCovers", false)?,
        language,
    };
    let rows = match tmdb_id {
        Some(tmdb_id) => movies::movie_by_tmdb_id(&api.pool, tmdb_id)
            .await?
            .into_iter()
            .collect(),
        None => movies::movies(&api.pool).await?,
    };
    Ok(Json(resources_shown(&api, &rows, options).await?))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<MovieResource>, ApiError> {
    Ok(Json(movie_resource(&api, id).await?))
}

pub(crate) fn tmdb(api: &ApiState) -> Result<&denkeeper_metadata::tmdb::TmdbClient, ApiError> {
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
    for (id, path) in denkeeper_db::library::movie_folders(&api.pool).await? {
        if Some(id) != except {
            paths.push(disk::clean_path(&path));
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
/// 201 with the movie added from TMDB by the request's choices.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: MovieRequest = read_body(&headers, &body, "movie")?;
    let prepared = prepare_add(&api, &request).await?;
    let id = add_prepared(&api, &prepared).await?;
    let location = format!("{}/api/v3/movie/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(movie_resource(&api, id).await?),
    )
        .into_response())
}

/// Radarr's `MovieImportController`: 200 with the movies added, in the
/// order sent. Every movie is checked and looked up on TMDB, its path
/// decided, before any is added, so one that fails adds none (Radarr's
/// `AddMovies` validates the list, then inserts it); the same movie or
/// path twice is refused as already added. Then all are stored in one
/// transaction: a failure there adds none either.
pub async fn import(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<MovieResource>>, ApiError> {
    let requests: Vec<MovieRequest> = read_body(&headers, &body, "movies")?;
    let mut prepared: Vec<PreparedMovie> = Vec::with_capacity(requests.len());
    for request in &requests {
        let next = prepare_add(&api, request).await?;
        if prepared
            .iter()
            .any(|earlier| earlier.tmdb_id == next.tmdb_id)
        {
            return Err(exists(next.tmdb_id));
        }
        if let MovieFolder::Path(path) = &next.choices.folder
            && prepared.iter().any(|earlier| {
                matches!(&earlier.choices.folder, MovieFolder::Path(other)
                    if disk::clean_path(other) == disk::clean_path(path))
            })
        {
            return Err(ApiError::Validation(vec![
                denkeeper_api::ValidationFailure::rule(
                    "Path",
                    "MoviePathValidator",
                    format!("Path '{path}' is already configured for another movie"),
                    json!(path),
                ),
            ]));
        }
        prepared.push(next);
    }
    if prepared.is_empty() {
        return Ok(Json(Vec::new()));
    }
    let client = tmdb(&api)?;
    let mut ready: Vec<(i32, NewMovie)> = Vec::with_capacity(prepared.len());
    for movie in &prepared {
        let new = movie_adding::resolve_movie(&api.pool, client, movie.tmdb_id, &movie.choices)
            .await
            .map_err(|error| add_error(error, movie.tmdb_id))?;
        // Paths built from root folders, checked against each other as the
        // library's are.
        let earlier: Vec<String> = ready.iter().map(|(_, other)| other.path.clone()).collect();
        if let Some((code, message)) = movie_path_failure(&new.path, &[], &earlier) {
            return Err(path_refused(code, message, &new.path));
        }
        ready.push((movie.tmdb_id, new));
    }
    let mut transaction = api.pool.begin().await?;
    let mut ids = Vec::with_capacity(ready.len());
    for (tmdb_id, new) in &ready {
        let refresh = refresh_command(&api)?;
        let id = movie_adding::store_movie(&mut transaction, new, Some(refresh), true)
            .await
            .map_err(|error| add_error(error, *tmdb_id))?;
        ids.push(id);
    }
    transaction.commit().await?;
    let stored: Vec<(i32, &str)> = ids
        .iter()
        .zip(&ready)
        .map(|(id, (_, new))| (*id, new.metadata.title.as_str()))
        .collect();
    movie_adding::after_added(&api.pool, &stored).await;
    let mut added = Vec::with_capacity(ids.len());
    for id in ids {
        added.push(movie_resource(&api, id).await?);
    }
    Ok(Json(added))
}

/// Radarr's `MovieFolderController`: the folder name the naming settings
/// give the movie, without its root folder.
pub async fn folder(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let row = movies::movie(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let naming = movies::movie_naming_config(&api.pool).await?;
    let movie = crate::import::movie_import_download::naming_movie_of(&api.pool, &row).await?;
    Ok(Json(json!({
        "folder": denkeeper_organizer::movie_file_name_builder::movie_folder(&naming, &movie)
    })))
}

/// A movie to add: its TMDB id and the add choices, checked.
struct PreparedMovie {
    tmdb_id: i32,
    choices: MovieAddChoices,
}

fn exists(tmdb_id: i32) -> ApiError {
    ApiError::Validation(vec![denkeeper_api::ValidationFailure::rule(
        "TmdbId",
        "MovieExistsValidator",
        ALREADY_ADDED.to_owned(),
        json!(tmdb_id),
    )])
}

/// Radarr's add validators over a request, and the add choices it makes.
async fn prepare_add(api: &ApiState, request: &MovieRequest) -> Result<PreparedMovie, ApiError> {
    let minimum = match request.minimum_availability.as_deref() {
        None => "released",
        Some(text) => parse_minimum_availability(text)
            .ok_or_else(|| ApiError::BadRequest(format!("Invalid minimumAvailability: {text}")))?,
    };
    let (movie_roots, roots) = all_roots(api).await?;
    let paths = movie_paths(api, None).await?;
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
    if !profile_exists(api, profile).await? {
        failures.add(
            "QualityProfileId",
            "QualityProfileExistsValidator",
            "Quality Profile does not exist".to_owned(),
            json!(profile),
        );
    }
    failures.into_result()?;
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
    let choices = MovieAddChoices {
        folder: match path.filter(|path| !path.trim().is_empty()) {
            Some(path) => MovieFolder::Path(path.to_owned()),
            None => MovieFolder::Root(root.unwrap_or_default().to_owned()),
        },
        monitored: request.monitored.unwrap_or(true),
        minimum_availability: minimum.to_owned(),
        quality_profile_id: profile,
        tags,
        add_options: request
            .add_options
            .as_ref()
            .map(|options| serde_json::to_value(options).unwrap_or(Value::Null)),
    };
    Ok(PreparedMovie { tmdb_id, choices })
}

/// Adds a prepared movie and queues its refresh; the movie's id.
async fn add_prepared(api: &ApiState, prepared: &PreparedMovie) -> Result<i32, ApiError> {
    let PreparedMovie { tmdb_id, choices } = prepared;
    let tmdb_id = *tmdb_id;
    let refresh = refresh_command(api)?;
    movie_adding::add_movie(&api.pool, tmdb(api)?, tmdb_id, choices, refresh)
        .await
        .map(|(id, _)| id)
        .map_err(|error| add_error(error, tmdb_id))
}

/// Radarr's `MovieAddedHandler`: refresh the new movie, which scans its
/// folder and then runs the add options (D153).
fn refresh_command(api: &ApiState) -> Result<NewCommand, ApiError> {
    api.registry
        .new_command(
            command_names::REFRESH_MOVIE,
            Value::Null,
            Priority::Normal,
            Trigger::Unspecified,
        )
        .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))
}

/// A [`MovieAddError`] as the API answers it.
fn add_error(error: MovieAddError, tmdb_id: i32) -> ApiError {
    match error {
        MovieAddError::Exists => exists(tmdb_id),
        error @ MovieAddError::NotFound(_) => ApiError::BadRequest(error.to_string()),
        error @ MovieAddError::Tmdb(_) => ApiError::Unavailable(error.to_string()),
        MovieAddError::Path(code, message, built) => path_refused(code, message, &built),
        MovieAddError::Database(error) => error.into(),
    }
}

fn path_refused(code: &str, message: String, path: &str) -> ApiError {
    ApiError::Validation(vec![denkeeper_api::ValidationFailure::rule(
        "Path",
        code,
        message,
        json!(path),
    )])
}

/// The title the web UI's edit page chose for a movie (D191): `None` for
/// TMDB's. It reaches [`update`] as a request extension, which only the UI's
/// in-process calls can set: Radarr's wire has no such field. The UI sends it
/// with the settings so that both are saved in one transaction or neither is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MovieTitleChoice(pub Option<String>);

/// 202 with the movie: the user's settings (monitored, minimum
/// availability, profile, path, tags). With `moveFiles=true` a new path
/// is where `MoveMovie` moves the folder to: the path changes when the
/// folder has moved (D145). A [`MovieTitleChoice`] is saved with them, or
/// refuses the whole edit (400) when the movie has no such title.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
    title: Option<Extension<MovieTitleChoice>>,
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
    if let Some(Extension(MovieTitleChoice(choice))) = &title {
        // First, so a refused title writes nothing (the transaction rolls
        // back).
        if !movies::set_title_choice(&mut *transaction, id, choice.as_deref()).await? {
            let chosen = choice.clone().unwrap_or_default();
            return Err(ApiError::Validation(vec![
                denkeeper_api::ValidationFailure::rule(
                    "Title",
                    "TitleChoiceValidator",
                    format!("'{chosen}' isn't one of this movie's titles"),
                    json!(chosen),
                ),
            ]));
        }
    }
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
                command_names::MOVE_MOVIE,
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
    // Radarr's `UpdateTags` in `UpdateMovie` (D173).
    crate::auto_tagging::apply::apply_movie_auto_tags(&api.pool, &[id]).await?;
    Ok((StatusCode::ACCEPTED, Json(movie_resource(&api, id).await?)).into_response())
}

/// 200; the folder goes too with `deleteFiles=true` (recycled as a
/// series folder is, D54), and `addImportExclusion=true` excludes the
/// movie from import lists and collections (D159).
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<StatusCode, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let delete_files = query.bool("deleteFiles", false)?;
    let exclude = query.bool("addImportExclusion", false)?;
    if movie_removal::remove_movie(&api.pool, &api.folders, id, delete_files, exclude).await? {
        Ok(StatusCode::OK)
    } else {
        Err(ApiError::NotFound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_db::movies::MovieMetadata;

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
        assert!(
            is_available("announced", None, None, None, now),
            "a movie wanted once announced is always available"
        );
        assert!(
            is_available("inCinemas", cinemas, digital, None, now),
            "a movie in cinemas since January is available in February"
        );
        assert!(
            !is_available("released", cinemas, digital, None, now),
            "a movie out digitally only in March isn't released in February"
        );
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

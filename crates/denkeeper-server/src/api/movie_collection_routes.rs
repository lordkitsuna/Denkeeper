//! Radarr's `/api/v3/collection` (`CollectionController`; D157): the
//! collections, one edited, several edited at once.

use std::collections::HashSet;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    CollectionMovieResource, CollectionResource, ValidationFailure, parse_minimum_availability,
};
use denkeeper_db::commands::{self, Priority, Trigger};
use denkeeper_db::library;
use denkeeper_db::movies::{self, CollectionPart, CollectionSettings, MovieCollectionRow};
use denkeeper_organizer::movie_file_name_builder::{MovieNamingConfig, NamingMovie, movie_folder};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::movie_routes::profile_exists;
use crate::api::query::Query;
use crate::api::series_edit::read_body;

/// A collection without its movies, as Radarr's `ToResource` gives one.
fn bare_resource(row: MovieCollectionRow) -> CollectionResource {
    CollectionResource {
        id: row.id,
        title: row.title,
        sort_title: row.sort_title,
        tmdb_id: row.tmdb_id,
        images: row.images.as_array().cloned().unwrap_or_default(),
        overview: row.overview,
        monitored: row.monitored,
        root_folder_path: row.root_folder_path,
        quality_profile_id: row.quality_profile_id,
        search_on_add: row.search_on_add,
        minimum_availability: row.minimum_availability,
        movies: Vec::new(),
        missing_movies: 0,
        tags: row.tags,
    }
}

/// Radarr's `MapToResource`: each collection with its movies, each named
/// by the movie folder format and marked when in the library or excluded
/// (D159).
async fn resources(
    api: &ApiState,
    rows: Vec<MovieCollectionRow>,
) -> Result<Vec<CollectionResource>, ApiError> {
    let ids: Vec<i32> = rows.iter().map(|row| row.id).collect();
    let parts = movies::movie_collection_parts(&api.pool, &ids).await?;
    let naming = movies::movie_naming_config(&api.pool).await?;
    // Each collection's parts by id, not every part scanned per
    // collection (D181).
    let mut by_collection: std::collections::HashMap<i32, Vec<&CollectionPart>> =
        std::collections::HashMap::new();
    for part in &parts {
        by_collection
            .entry(part.collection_id)
            .or_default()
            .push(part);
    }
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut resource = bare_resource(row);
            resource.movies = by_collection
                .get(&resource.id)
                .into_iter()
                .flatten()
                .map(|part| movie_resource(&naming, part, &resource.title))
                .collect();
            resource.missing_movies = i32::try_from(
                resource
                    .movies
                    .iter()
                    .filter(|movie| !movie.is_existing && !movie.is_excluded)
                    .count(),
            )
            .unwrap_or(i32::MAX);
            resource
        })
        .collect())
}

fn movie_resource(
    naming: &MovieNamingConfig,
    part: &CollectionPart,
    collection_title: &str,
) -> CollectionMovieResource {
    let info = &part.part;
    let folder = movie_folder(
        naming,
        &NamingMovie {
            title: info.title.clone(),
            original_title: None,
            year: info.year,
            imdb_id: part.imdb_id.clone(),
            tmdb_id: info.tmdb_id.into(),
            certification: None,
            collection_title: Some(collection_title.to_owned()),
            translations: Vec::new(),
        },
    );
    CollectionMovieResource {
        tmdb_id: info.tmdb_id,
        imdb_id: part.imdb_id.clone(),
        title: info.title.clone(),
        clean_title: info.clean_title.clone(),
        sort_title: info.sort_title.clone(),
        status: info.status.clone(),
        overview: info.overview.clone(),
        runtime: part.runtime,
        images: info.images.as_array().cloned().unwrap_or_default(),
        year: info.year,
        ratings: info.ratings.clone(),
        genres: part.genres.clone(),
        folder,
        is_existing: part.movie_id.is_some(),
        is_excluded: part.excluded,
    }
}

/// `GET /api/v3/collection`: every collection, or the one with `tmdbId`
/// (an empty list without one).
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<CollectionResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let rows = match query.int("tmdbId")? {
        Some(tmdb_id) => match movies::movie_collection_id(&api.pool, tmdb_id).await? {
            Some(id) => movies::movie_collections(&api.pool, Some(&[id])).await?,
            None => Vec::new(),
        },
        None => movies::movie_collections(&api.pool, None).await?,
    };
    Ok(Json(resources(&api, rows).await?))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<CollectionResource>, ApiError> {
    let rows = movies::movie_collections(&api.pool, Some(&[id])).await?;
    resources(&api, rows)
        .await?
        .pop()
        .map(Json)
        .ok_or(ApiError::NotFound)
}

/// What a collection edit reads of a `CollectionResource`; anything
/// missing keeps its value.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CollectionEdit {
    monitored: Option<bool>,
    search_on_add: Option<bool>,
    quality_profile_id: Option<i32>,
    minimum_availability: Option<String>,
    root_folder_path: Option<String>,
    tags: Option<Vec<i32>>,
}

/// Radarr's `CollectionUpdateResource`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CollectionBulkEdit {
    collection_ids: Vec<i32>,
    monitored: Option<bool>,
    monitor_movies: Option<bool>,
    search_on_add: Option<bool>,
    quality_profile_id: Option<i32>,
    root_folder_path: Option<String>,
    minimum_availability: Option<String>,
}

/// The changes checked before anything is saved: the minimum
/// availability is one of Radarr's, the profile and tags exist (the
/// schema refers to both).
async fn check(
    api: &ApiState,
    profile: Option<i32>,
    minimum: Option<&str>,
    tags: Option<&[i32]>,
) -> Result<Option<&'static str>, ApiError> {
    let mut failures = Vec::new();
    let minimum = match minimum {
        None => None,
        Some(text) => {
            let parsed = parse_minimum_availability(text);
            if parsed.is_none() {
                failures.push(ValidationFailure::rule(
                    "MinimumAvailability",
                    "EnumValidator",
                    format!("'{text}' is not a valid minimum availability"),
                    json!(text),
                ));
            }
            parsed
        }
    };
    if let Some(profile) = profile
        && !profile_exists(api, profile).await?
    {
        failures.push(ValidationFailure::rule(
            "QualityProfileId",
            "QualityProfileExistsValidator",
            "Quality Profile does not exist".to_owned(),
            json!(profile),
        ));
    }
    if let Some(tags) = tags {
        let missing = library::missing_tags(&api.pool, tags).await?;
        if !missing.is_empty() {
            let list: Vec<String> = missing.iter().map(ToString::to_string).collect();
            failures.push(ValidationFailure::rule(
                "Tags",
                "TagExistsValidator",
                format!("Tag {} does not exist", list.join(", ")),
                json!(tags),
            ));
        }
    }
    if failures.is_empty() {
        Ok(minimum)
    } else {
        Err(ApiError::Validation(failures))
    }
}

/// A stored collection's settings.
fn settings_of(row: &MovieCollectionRow) -> CollectionSettings {
    CollectionSettings {
        monitored: row.monitored,
        search_on_add: row.search_on_add,
        quality_profile_id: row.quality_profile_id,
        minimum_availability: row.minimum_availability.clone(),
        root_folder_path: row.root_folder_path.clone(),
        tags: row.tags.clone(),
    }
}

/// `PUT /api/v3/collection/{id}`: Radarr's `ApplyChanges` (monitoring,
/// search on add, profile, minimum availability, root folder, tags);
/// 202 with the collection.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let edit: CollectionEdit = read_body(&headers, &body, "collection")?;
    let row = movies::movie_collections(&api.pool, Some(&[id]))
        .await?
        .pop()
        .ok_or(ApiError::NotFound)?;
    let minimum = check(
        &api,
        edit.quality_profile_id,
        edit.minimum_availability.as_deref(),
        edit.tags.as_deref(),
    )
    .await?;
    let mut settings = settings_of(&row);
    apply(
        &mut settings,
        edit.monitored,
        edit.search_on_add,
        edit.quality_profile_id,
        minimum,
        edit.root_folder_path,
    );
    if let Some(tags) = edit.tags {
        settings.tags = tags;
    }
    let mut connection = api.pool.acquire().await?;
    movies::update_movie_collection(&mut connection, id, &settings).await?;
    drop(connection);
    let rows = movies::movie_collections(&api.pool, Some(&[id])).await?;
    let resource = resources(&api, rows)
        .await?
        .pop()
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(resource)).into_response())
}

fn apply(
    settings: &mut CollectionSettings,
    monitored: Option<bool>,
    search_on_add: Option<bool>,
    profile: Option<i32>,
    minimum: Option<&str>,
    root: Option<String>,
) {
    if let Some(monitored) = monitored {
        settings.monitored = monitored;
    }
    if let Some(search) = search_on_add {
        settings.search_on_add = search;
    }
    if let Some(profile) = profile {
        settings.quality_profile_id = profile;
    }
    if let Some(minimum) = minimum {
        minimum.clone_into(&mut settings.minimum_availability);
    }
    if let Some(root) = root.filter(|root| !root.trim().is_empty()) {
        settings.root_folder_path = root;
    }
}

/// `PUT /api/v3/collection`: Radarr's `UpdateCollections`. The
/// collections named take the values given; `monitorMovies` monitors or
/// unmonitors their library movies. All in one transaction, then
/// `RefreshCollections`. The collections come back without their movies,
/// as Radarr's.
pub async fn update_many(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<CollectionResource>>, ApiError> {
    let edit: CollectionBulkEdit = read_body(&headers, &body, "collection update")?;
    let minimum = check(
        &api,
        edit.quality_profile_id,
        edit.minimum_availability.as_deref(),
        None,
    )
    .await?;
    let wanted: HashSet<i32> = edit.collection_ids.iter().copied().collect();
    let ids: Vec<i32> = wanted.into_iter().collect();
    let rows = movies::movie_collections(&api.pool, Some(&ids)).await?;
    let mut transaction = api.pool.begin().await?;
    for row in &rows {
        let mut settings = settings_of(row);
        apply(
            &mut settings,
            edit.monitored,
            edit.search_on_add,
            edit.quality_profile_id,
            minimum,
            edit.root_folder_path.clone(),
        );
        movies::update_movie_collection(&mut transaction, row.id, &settings).await?;
        if let Some(monitor) = edit.monitor_movies {
            movies::set_collection_movies_monitored(&mut transaction, row.tmdb_id, monitor).await?;
        }
    }
    let refresh = api
        .registry
        .new_command(
            "RefreshCollections",
            Value::Object(serde_json::Map::new()),
            Priority::Normal,
            Trigger::Unspecified,
        )
        .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
    commands::push_in(&mut transaction, &refresh).await?;
    transaction.commit().await?;
    Ok(Json(
        movies::movie_collections(&api.pool, Some(&ids))
            .await?
            .into_iter()
            .map(bare_resource)
            .collect(),
    ))
}

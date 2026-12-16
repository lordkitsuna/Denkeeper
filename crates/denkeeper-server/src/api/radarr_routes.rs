//! The rest of the first `/api/v3` routes (D98, D101): system status as
//! Radarr, movie root folders, tags with their movie usage, and movie
//! quality definitions and profiles (read only until 17d). Commands and
//! the tag routes are the shows' own handlers: their resources are the
//! same in both APIs.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{RootFolderRequest, UnmappedFolder, ValidationFailure};
use denkeeper_db::library::{self, AddRootFolderError, RootFolder};
use denkeeper_db::movies::{self, MovieQualityDefinitionRow, MovieQualityProfileRow};
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_profiles::movie_profiles::MovieProfileItem;
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::series_edit::read_body;
use crate::api::{command_routes, root_folder_routes, system_routes, tag_routes};
use crate::disk::{self, DETAILS_TIMEOUT, FolderDetails};

/// The Radarr release Denkeeper's `/api/v3` answers as (the reference
/// commit's version), for clients that check it.
const RADARR_VERSION: &str = "7.1.2.0";

/// A `Location` under `/api/v5/` moved to `/api/v3/`.
fn v3_location(mut response: Response) -> Response {
    let moved = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(|location| location.replacen("/api/v5/", "/api/v3/", 1))
        .and_then(|location| HeaderValue::from_str(&location).ok());
    if let Some(location) = moved {
        response.headers_mut().insert(header::LOCATION, location);
    }
    response
}

/// The shows' status with Radarr's name and version, and its
/// `isContainerized`.
pub async fn status(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    let Json(shows) = system_routes::status(State(api)).await?;
    let mut status = serde_json::to_value(shows).unwrap_or(Value::Null);
    status["appName"] = json!("Radarr");
    status["version"] = json!(RADARR_VERSION);
    let docker = status["isDocker"].clone();
    status["isContainerized"] = docker;
    Ok(Json(status))
}

/// `POST /api/v3/command`: the shared queue.
pub async fn create_command(
    state: State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    Ok(v3_location(
        command_routes::create(state, headers, body).await?,
    ))
}

/// `POST /api/v3/tag`: tags are shared by both libraries.
pub async fn create_tag(
    state: State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    Ok(v3_location(tag_routes::create(state, headers, body).await?))
}

/// `DELETE /api/v3/tag/{id}`: 200, as Radarr; 409 while something uses it.
pub async fn delete_tag(state: State<ApiState>, id: Path<i32>) -> Result<StatusCode, ApiError> {
    tag_routes::delete(state, id).await?;
    Ok(StatusCode::OK)
}

fn tag_details(usage: &library::TagUsage) -> Value {
    // The other kinds come with the movie library's own (17d, 17f, 17i).
    json!({
        "id": usage.id, "label": usage.label, "delayProfileIds": [], "importListIds": [],
        "notificationIds": [], "releaseProfileIds": [], "indexerIds": [],
        "downloadClientIds": [], "autoTagIds": [], "movieIds": usage.movie_ids,
    })
}

pub async fn list_tag_details(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(
        library::tag_usage(&api.pool)
            .await?
            .iter()
            .map(tag_details)
            .collect(),
    ))
}

pub async fn get_tag_details(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    library::tag_usage(&api.pool)
        .await?
        .iter()
        .find(|usage| usage.id == id)
        .map(|usage| Json(tag_details(usage)))
        .ok_or(ApiError::NotFound)
}

/// Radarr's `RootFolderResource`: the shows' without `isEmpty` and
/// `totalSpace`.
fn root_folder_resource(folder: &RootFolder, details: &FolderDetails) -> Value {
    let mut resource = json!({
        "id": folder.id,
        "path": folder.path,
        "accessible": details.accessible,
        "unmappedFolders": details
            .unmapped
            .iter()
            .map(|name| UnmappedFolder::in_root(&folder.path, name))
            .collect::<Vec<_>>(),
    });
    if let Some(free) = details.free_space {
        resource["freeSpace"] = json!(free);
    }
    resource
}

pub async fn list_root_folders(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    let folders = library::movie_root_folders(&api.pool).await?;
    let movie_paths = library::movie_paths(&api.pool).await?;
    let mut tasks = Vec::with_capacity(folders.len());
    for folder in &folders {
        tasks.push(tokio::spawn(disk::folder_details_within(
            folder.path.clone(),
            movie_paths.clone(),
            Some(DETAILS_TIMEOUT),
        )));
    }
    let mut resources = Vec::with_capacity(folders.len());
    for (folder, task) in folders.iter().zip(tasks) {
        let details = task.await.unwrap_or_default();
        resources.push(root_folder_resource(folder, &details));
    }
    Ok(Json(resources))
}

pub async fn get_root_folder(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let limit = match query.text("timeout").map(str::trim) {
        Some(text) if text.eq_ignore_ascii_case("false") => None,
        _ => Some(DETAILS_TIMEOUT),
    };
    let folder = library::movie_root_folder(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let movie_paths = library::movie_paths(&api.pool).await?;
    let details = disk::folder_details_within(folder.path.clone(), movie_paths, limit).await;
    Ok(Json(root_folder_resource(&folder, &details)))
}

/// 201 with the folder; the shows' path rules (D17). A path that is a
/// root folder of either library is refused.
pub async fn create_root_folder(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: RootFolderRequest = read_body(&headers, &body, "root folder")?;
    let path = root_folder_routes::validate_path(&api, request.path.unwrap_or_default()).await?;
    let folder = match library::insert_movie_root_folder(&api.pool, &path).await {
        Ok(folder) => folder,
        Err(AddRootFolderError::Exists(path)) => {
            return Err(ApiError::Validation(vec![ValidationFailure::rule(
                "Path",
                "RootFolderValidator",
                format!("Path '{path}' is already configured as a root folder"),
                json!(path),
            )]));
        }
        Err(AddRootFolderError::Database(error)) => return Err(error.into()),
    };
    let movie_paths = library::movie_paths(&api.pool).await?;
    let details =
        disk::folder_details_within(folder.path.clone(), movie_paths, Some(DETAILS_TIMEOUT)).await;
    let location = format!("{}/api/v3/rootfolder/{}", api.url_base, folder.id);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(root_folder_resource(&folder, &details)),
    )
        .into_response())
}

/// 200 whether or not it existed, as upstream. Movies are untouched.
pub async fn delete_root_folder(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    library::delete_movie_root_folder(&api.pool, id).await?;
    Ok(StatusCode::OK)
}

fn quality_value(id: i32) -> Value {
    let quality = MovieQuality::find_by_id(id).unwrap_or(MovieQuality::UNKNOWN);
    serde_json::to_value(quality).unwrap_or(Value::Null)
}

fn definition_resource(row: &MovieQualityDefinitionRow) -> Value {
    let mut resource = Map::new();
    resource.insert("id".to_owned(), json!(row.id));
    resource.insert("quality".to_owned(), quality_value(row.quality));
    resource.insert("title".to_owned(), json!(row.title));
    resource.insert("weight".to_owned(), json!(row.weight));
    for (name, size) in [
        ("minSize", row.min_size),
        ("maxSize", row.max_size),
        ("preferredSize", row.preferred_size),
    ] {
        if let Some(size) = size {
            resource.insert(name.to_owned(), json!(size));
        }
    }
    Value::Object(resource)
}

/// An item as `QualityProfileQualityItemResource`; nulls left out, as
/// upstream's serializer does.
fn item_resource(item: &MovieProfileItem) -> Value {
    let mut resource = Map::new();
    resource.insert("id".to_owned(), json!(item.id));
    if let Some(name) = &item.name {
        resource.insert("name".to_owned(), json!(name));
    }
    if let Some(quality) = item.quality {
        resource.insert("quality".to_owned(), quality_value(quality));
    }
    resource.insert(
        "items".to_owned(),
        Value::Array(item.items.iter().map(item_resource).collect()),
    );
    resource.insert("allowed".to_owned(), json!(item.allowed));
    Value::Object(resource)
}

fn profile_resource(row: &MovieQualityProfileRow) -> Value {
    let language = if row.language == -2 {
        json!({"id": -2, "name": "Original"})
    } else {
        let language = denkeeper_parser::language::Language::by_id(row.language)
            .unwrap_or(denkeeper_parser::language::Language::UNKNOWN);
        json!({"id": language.id, "name": language.name})
    };
    json!({
        "id": row.id, "name": row.name, "upgradeAllowed": row.upgrade_allowed,
        "cutoff": row.cutoff,
        "items": row.items.iter().map(item_resource).collect::<Vec<_>>(),
        "minFormatScore": row.min_format_score, "cutoffFormatScore": row.cutoff_format_score,
        "minUpgradeFormatScore": row.min_upgrade_format_score,
        // Movie custom formats come in 17d.
        "formatItems": [],
        "language": language,
    })
}

pub async fn list_definitions(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(
        movies::movie_quality_definitions(&api.pool)
            .await?
            .iter()
            .map(definition_resource)
            .collect(),
    ))
}

pub async fn get_definition(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    movies::movie_quality_definitions(&api.pool)
        .await?
        .iter()
        .find(|row| row.id == id)
        .map(|row| Json(definition_resource(row)))
        .ok_or(ApiError::NotFound)
}

pub async fn list_profiles(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(
        movies::movie_quality_profiles(&api.pool)
            .await?
            .iter()
            .map(profile_resource)
            .collect(),
    ))
}

pub async fn get_profile(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    movies::movie_quality_profiles(&api.pool)
        .await?
        .iter()
        .find(|row| row.id == id)
        .map(|row| Json(profile_resource(row)))
        .ok_or(ApiError::NotFound)
}

//! `/api/v5/remotepathmapping` (upstream's v5 `RemotePathMappingController`;
//! D41).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{RemotePathMappingResource, ValidationFailure};
use denkeeper_db::downloads::{self, RemotePathMappingRow, SaveMappingError};
use serde_json::Value;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;
use crate::disk;

fn resource(row: RemotePathMappingRow) -> RemotePathMappingResource {
    RemotePathMappingResource {
        id: row.id,
        host: Some(row.host),
        remote_path: Some(row.remote_path),
        local_path: Some(row.local_path),
    }
}

/// Upstream's validators: the host and remote path not empty, the remote
/// path without leading or trailing spaces; the local path valid,
/// existing, not a system folder and not `/` (stopping at the first).
/// Returns the row to save, paths as directories.
async fn validate(
    id: i32,
    request: RemotePathMappingResource,
) -> Result<RemotePathMappingRow, ApiError> {
    let host = request.host.unwrap_or_default();
    let remote = request.remote_path.unwrap_or_default();
    let local = request.local_path.unwrap_or_default();
    let mut failures = Vec::new();
    if host.trim().is_empty() {
        failures.push(ValidationFailure::not_blank(
            "Host",
            Value::String(host.clone()),
        ));
    }
    if remote.trim().is_empty() {
        failures.push(ValidationFailure::not_blank(
            "RemotePath",
            Value::String(remote.clone()),
        ));
    }
    if remote.starts_with(' ') {
        failures.push(ValidationFailure::rule(
            "RemotePath",
            "PredicateValidator",
            format!("Remote Path '{remote}' must not start with a space"),
            Value::String(remote.clone()),
        ));
    }
    if remote.ends_with(' ') {
        failures.push(ValidationFailure::rule(
            "RemotePath",
            "PredicateValidator",
            format!("Remote Path '{remote}' must not end with a space"),
            Value::String(remote.clone()),
        ));
    }
    if let Some(failure) = local_path_failure(&local).await {
        failures.push(failure);
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    Ok(RemotePathMappingRow {
        id,
        host,
        remote_path: denkeeper_download::as_directory(&remote),
        local_path: denkeeper_download::as_directory(&disk::clean_path(&local)),
    })
}

async fn local_path_failure(local: &str) -> Option<ValidationFailure> {
    let fail = |code: &str, message: String| {
        Some(ValidationFailure::rule(
            "LocalPath",
            code,
            message,
            Value::String(local.to_owned()),
        ))
    };
    if !disk::is_valid_path(local) {
        return fail("PathValidator", format!("Invalid Path: '{local}'"));
    }
    let path = disk::clean_path(local);
    let checked = path.clone();
    let exists = tokio::task::spawn_blocking(move || disk::folder_exists(&checked))
        .await
        .unwrap_or(false);
    if !exists {
        return fail(
            "PathExistsValidator",
            format!("Path '{path}' does not exist"),
        );
    }
    if let Some((relation, folder)) = disk::system_folder(&path) {
        return fail(
            "SystemFolderValidator",
            format!("Path '{path}' is {relation} system folder {folder}"),
        );
    }
    if path == "/" {
        return fail("NotEqualValidator", "Cannot be set to '/'".to_owned());
    }
    None
}

/// Upstream answers a duplicate with its `InvalidOperationException`: 400
/// with the message.
fn save_error(error: SaveMappingError) -> ApiError {
    match error {
        SaveMappingError::Duplicate => ApiError::BadRequest(error.to_string()),
        SaveMappingError::Database(error) => error.into(),
    }
}

async fn stored(api: &ApiState, id: i32) -> Result<RemotePathMappingResource, ApiError> {
    downloads::remote_path_mapping(&api.pool, id)
        .await?
        .map(resource)
        .ok_or(ApiError::NotFound)
}

pub async fn list(
    State(api): State<ApiState>,
) -> Result<Json<Vec<RemotePathMappingResource>>, ApiError> {
    Ok(Json(
        downloads::remote_path_mappings(&api.pool)
            .await?
            .into_iter()
            .map(resource)
            .collect(),
    ))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<RemotePathMappingResource>, ApiError> {
    Ok(Json(stored(&api, id).await?))
}

/// 201 with the new mapping.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_at(&api, &headers, &body, "v5").await
}

/// Radarr's `POST /api/v3/remotepathmapping`: the same mappings, which
/// both libraries' clients use (D170).
pub async fn create_v3(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_at(&api, &headers, &body, "v3").await
}

/// Lidarr's `POST /api/v1/remotepathmapping` (D177).
pub async fn create_v1(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_at(&api, &headers, &body, "v1").await
}

async fn create_at(
    api: &ApiState,
    headers: &HeaderMap,
    body: &Bytes,
    version: &str,
) -> Result<Response, ApiError> {
    let request: RemotePathMappingResource = read_body(headers, body, "remote path mapping")?;
    let row = validate(0, request).await?;
    let id = downloads::insert_remote_path_mapping(
        &api.pool,
        &row.host,
        &row.remote_path,
        &row.local_path,
    )
    .await
    .map_err(save_error)?;
    let location = format!("{}/api/{version}/remotepathmapping/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(stored(api, id).await?),
    )
        .into_response())
}

/// 200, as upstream; the route's id names the mapping.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<RemotePathMappingResource>, ApiError> {
    let request: RemotePathMappingResource = read_body(&headers, &body, "remote path mapping")?;
    let row = validate(id, request).await?;
    if !downloads::update_remote_path_mapping(&api.pool, &row)
        .await
        .map_err(save_error)?
    {
        return Err(ApiError::NotFound);
    }
    Ok(Json(stored(&api, id).await?))
}

/// 204.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    downloads::delete_remote_path_mapping(&api.pool, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Lidarr's update answers 202.
pub async fn update_v1(
    state: State<ApiState>,
    id: Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let saved = update(state, id, headers, body).await?;
    Ok((StatusCode::ACCEPTED, saved).into_response())
}

/// Radarr's and Lidarr's deletes answer 200.
pub async fn delete_v3(state: State<ApiState>, id: Path<i32>) -> Result<StatusCode, ApiError> {
    delete(state, id).await.map(|_| StatusCode::OK)
}

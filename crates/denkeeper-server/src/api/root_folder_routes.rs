//! `/api/v5/rootfolder` (upstream's `Sonarr.Api.V5/RootFolders/RootFolderController.cs`
//! and `RootFolderService.cs`; D17).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{RootFolderRequest, RootFolderResource, UnmappedFolder, ValidationFailure};
use denkeeper_db::library::{self, AddRootFolderError, RootFolder};
use serde_json::Value;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::command_routes::is_json;
use crate::api::query::Query;
use crate::disk::{self, DETAILS_TIMEOUT, FolderDetails};

/// Every root folder with its disk details, each read concurrently and limited
/// to [`DETAILS_TIMEOUT`], so one hung mount can't stall the list.
pub async fn list(State(api): State<ApiState>) -> Result<Json<Vec<RootFolderResource>>, ApiError> {
    let folders = library::root_folders(&api.pool).await?;
    let series_paths = library::series_paths(&api.pool).await?;
    let mut tasks = Vec::with_capacity(folders.len());
    for folder in &folders {
        tasks.push(tokio::spawn(disk::folder_details_within(
            folder.path.clone(),
            series_paths.clone(),
            Some(DETAILS_TIMEOUT),
        )));
    }
    let mut resources = Vec::with_capacity(folders.len());
    for (folder, task) in folders.iter().zip(tasks) {
        let details = task.await.unwrap_or_default();
        resources.push(resource(folder, details));
    }
    Ok(Json(resources))
}

/// `timeout=false` waits for the disk however long it takes, as upstream.
pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    RawQuery(raw): RawQuery,
) -> Result<Json<RootFolderResource>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let limit = match query.text("timeout").map(str::trim) {
        Some(text) if text.eq_ignore_ascii_case("false") => None,
        _ => Some(DETAILS_TIMEOUT),
    };
    let folder = library::root_folder(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let series_paths = library::series_paths(&api.pool).await?;
    let details = disk::folder_details_within(folder.path.clone(), series_paths, limit).await;
    Ok(Json(resource(&folder, details)))
}

/// 201 with the new folder and its `Location`; 400 with a `ValidationFailure`
/// for the first rule the path breaks, in upstream's order.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    if !is_json(&headers) {
        return Err(ApiError::UnsupportedMediaType);
    }
    let body = serde_json::from_slice::<Value>(&body)
        .map_err(|error| ApiError::BadRequest(format!("Invalid JSON: {error}")))?;
    let request: RootFolderRequest = denkeeper_api::case_insensitive::from_value(body)
        .map_err(|error| ApiError::BadRequest(format!("Invalid root folder: {error}")))?;
    let path = validate_path(&api, request.path.unwrap_or_default()).await?;
    let folder = match library::insert_root_folder(&api.pool, &path).await {
        Ok(folder) => folder,
        Err(AddRootFolderError::Exists(path)) => return Err(already_root_folder(&path)),
        Err(AddRootFolderError::Database(error)) => return Err(error.into()),
    };
    let series_paths = library::series_paths(&api.pool).await?;
    let details =
        disk::folder_details_within(folder.path.clone(), series_paths, Some(DETAILS_TIMEOUT)).await;
    let location = format!("{}/api/v5/rootfolder/{}", api.url_base, folder.id);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource(&folder, details)),
    )
        .into_response())
}

/// 204 whether or not the folder existed, as upstream. Series are untouched.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    library::delete_root_folder(&api.pool, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn resource(folder: &RootFolder, details: FolderDetails) -> RootFolderResource {
    RootFolderResource {
        id: folder.id,
        path: folder.path.clone(),
        accessible: details.accessible,
        is_empty: details.is_empty,
        free_space: details.free_space,
        total_space: details.total_space,
        unmapped_folders: details
            .unmapped
            .iter()
            .map(|name| UnmappedFolder::in_root(&folder.path, name))
            .collect(),
    }
}

/// Upstream's rules, stopping at the first failure: valid path, not already a
/// root folder, not the start-up folder, exists, not a system folder,
/// writable. Returns the cleaned path.
pub(crate) async fn validate_path(api: &ApiState, raw: String) -> Result<String, ApiError> {
    let fail = |code: &str, message: String| {
        ApiError::Validation(vec![ValidationFailure::rule(
            "Path",
            code,
            message,
            Value::String(raw.clone()),
        )])
    };
    if !disk::is_valid_path(&raw) {
        return Err(fail("PathValidator", format!("Invalid Path: '{raw}'")));
    }
    let path = disk::clean_path(&raw);
    let folders = library::root_folders(&api.pool).await?;
    if folders.iter().any(|folder| folder.path == path) {
        return Err(already_root_folder(&path));
    }
    // Upstream's `RecycleBinValidator`: the daily cleanup deletes old
    // files in the bin, so no library lives in it.
    let bin = crate::media_settings::media_management(&api.pool)
        .await?
        .recycle_bin;
    if !bin.trim().is_empty()
        && let Some(relation) = disk::relationship(&disk::clean_path(bin.trim()), &path)
    {
        return Err(fail(
            "RecycleBinValidator",
            format!("Path '{path}' is {relation} configured recycle bin folder"),
        ));
    }
    if let Some(relation) =
        disk::startup_folder().and_then(|startup| disk::relationship(&startup, &path))
    {
        return Err(fail(
            "StartupFolderValidator",
            format!("Path '{path}' cannot be {relation} the start up folder"),
        ));
    }
    let checked = path.clone();
    let (exists, writable) = tokio::task::spawn_blocking(move || {
        let exists = disk::folder_exists(&checked);
        (exists, exists && disk::folder_writable(&checked))
    })
    .await
    .unwrap_or((false, false));
    if !exists {
        return Err(fail(
            "PathExistsValidator",
            format!("Path '{path}' does not exist"),
        ));
    }
    if let Some((relation, folder)) = disk::system_folder(&path) {
        return Err(fail(
            "SystemFolderValidator",
            format!("Path '{path}' is {relation} system folder {folder}"),
        ));
    }
    if !writable {
        return Err(fail(
            "FolderWritableValidator",
            format!(
                "Folder '{path}' is not writable by user '{}'",
                disk::user_name()
            ),
        ));
    }
    Ok(path)
}

fn already_root_folder(path: &str) -> ApiError {
    ApiError::Validation(vec![ValidationFailure::rule(
        "Path",
        "RootFolderValidator",
        format!("Path '{path}' is already configured as a root folder"),
        Value::String(path.to_owned()),
    )])
}

//! `/api/v5/log/file` (upstream's `Logs/LogFileController.cs`): the log
//! files, archived days included under their original names (D33).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use denkeeper_api::LogFileResource;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;

/// Newest first, as upstream; empty when log files are off.
pub async fn list(State(api): State<ApiState>) -> Result<Json<Vec<LogFileResource>>, ApiError> {
    let Some(files) = &api.log_files else {
        return Ok(Json(Vec::new()));
    };
    let entries = files
        .list()
        .await
        .map_err(|error| ApiError::Internal(format!("Reading the log folder failed: {error}")))?;
    Ok(Json(
        entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| LogFileResource {
                id: i32::try_from(index + 1).unwrap_or(i32::MAX),
                contents_url: format!("{}/api/v5/log/file/{}", api.url_base, entry.name),
                download_url: format!("{}/logfile/{}", api.url_base, entry.name),
                filename: entry.name,
                last_write_time: entry.last_write,
            })
            .collect(),
    ))
}

/// One file as text; an archived day is decompressed for the request.
pub async fn file(
    State(api): State<ApiState>,
    Path(filename): Path<String>,
) -> Result<Response, ApiError> {
    let Some(files) = &api.log_files else {
        return Err(ApiError::NotFound);
    };
    let contents = files
        .read(&filename)
        .await
        .map_err(|error| ApiError::Internal(format!("Reading {filename} failed: {error}")))?
        .ok_or(ApiError::NotFound)?;
    Ok((
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        contents,
    )
        .into_response())
}

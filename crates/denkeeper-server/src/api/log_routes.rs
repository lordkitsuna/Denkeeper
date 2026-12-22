//! `/api/v5/log` (upstream's `Logs/LogController.cs`): the database log
//! (D124); `/api/v5/log/file` (`LogFileController.cs`): the log files,
//! archived days included under their original names (D33).

use axum::Json;
use axum::extract::{Path, RawQuery, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use denkeeper_api::{LogFileResource, LogResource, PagingResource};
use denkeeper_db::log_events;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;

/// Upstream's `level` filter: that level and the ones above it. Unknown
/// or absent: every event.
fn levels_from(level: Option<&str>) -> &'static [&'static str] {
    const ORDER: [&str; 6] = ["fatal", "error", "warn", "info", "debug", "trace"];
    match level.map(str::trim) {
        Some(level) => ORDER
            .iter()
            .position(|known| *known == level)
            .map_or(&[], |index| &ORDER[..=index]),
        None => &[],
    }
}

/// Paged events, newest first unless `sortDirection=ascending`. Upstream
/// sorts `time` by id, the order events were written in, and so does
/// this; the answer's `sortKey` is `time`.
pub async fn events(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<LogResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let ascending = query
        .text("sortDirection")
        .is_some_and(|direction| direction.trim().eq_ignore_ascii_case("ascending"));
    let levels = levels_from(query.text("level"));
    let total = log_events::log_event_count(&api.pool, levels).await?;
    let rows = log_events::log_event_page(
        &api.pool,
        levels,
        ascending,
        i64::from(page_size),
        i64::from(page - 1) * i64::from(page_size),
    )
    .await?;
    Ok(Json(PagingResource {
        page,
        page_size,
        sort_key: Some("time".to_owned()),
        sort_direction: if ascending { "ascending" } else { "descending" }.to_owned(),
        total_records: i32::try_from(total).unwrap_or(i32::MAX),
        records: rows
            .into_iter()
            .map(|row| LogResource {
                id: row.id,
                time: row.time,
                exception: row.exception,
                exception_type: row.exception_type,
                level: row.level,
                logger: row.logger,
                message: row.message,
            })
            .collect(),
    }))
}

/// Newest first, as upstream; empty when log files are off.
pub async fn list(State(api): State<ApiState>) -> Result<Json<Vec<LogFileResource>>, ApiError> {
    log_files(&api, "v5").await
}

/// Radarr's `GET /api/v3/log/file`: the same files, read through v3
/// (D169).
pub async fn list_v3(State(api): State<ApiState>) -> Result<Json<Vec<LogFileResource>>, ApiError> {
    log_files(&api, "v3").await
}

/// Lidarr's `GET /api/v1/log/file`, as [`list_v3`] (D177).
pub async fn list_v1(State(api): State<ApiState>) -> Result<Json<Vec<LogFileResource>>, ApiError> {
    log_files(&api, "v1").await
}

async fn log_files(api: &ApiState, version: &str) -> Result<Json<Vec<LogFileResource>>, ApiError> {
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
                contents_url: format!("{}/api/{version}/log/file/{}", api.url_base, entry.name),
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

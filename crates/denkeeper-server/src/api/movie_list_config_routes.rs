//! Radarr's `/api/v3/config/importlist` (`ImportListConfigController`;
//! D160): the list sync level.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::MovieImportListConfigResource;
use denkeeper_db::movies;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

/// The levels Radarr's UI offers.
const LEVELS: [&str; 5] = [
    "disabled",
    "logOnly",
    "keepAndUnmonitor",
    "removeAndKeep",
    "removeAndDelete",
];

fn resource(level: String) -> MovieImportListConfigResource {
    MovieImportListConfigResource {
        id: 1,
        list_sync_level: Some(level),
    }
}

pub async fn config(
    State(api): State<ApiState>,
) -> Result<Json<MovieImportListConfigResource>, ApiError> {
    Ok(Json(resource(
        movies::movie_list_sync_level(&api.pool).await?,
    )))
}

/// Any id answers with the one row, as Radarr.
pub async fn config_by_id(
    State(api): State<ApiState>,
    Path(_id): Path<i32>,
) -> Result<Json<MovieImportListConfigResource>, ApiError> {
    config(State(api)).await
}

/// 202 with the settings saved; none keeps the saved level. Radarr stores
/// any text and its sync acts on none but its five levels; another is a
/// 400 here (D160).
pub async fn update_config(
    State(api): State<ApiState>,
    Path(_id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: MovieImportListConfigResource = read_body(&headers, &body, "import list config")?;
    let level = match request.list_sync_level.as_deref() {
        None => movies::movie_list_sync_level(&api.pool).await?,
        Some(text) => {
            let level = LEVELS
                .into_iter()
                .find(|level| level.eq_ignore_ascii_case(text.trim()))
                .ok_or_else(|| ApiError::BadRequest(format!("Invalid listSyncLevel: {text}")))?;
            movies::save_movie_list_sync_level(&api.pool, level).await?;
            level.to_owned()
        }
    };
    Ok((StatusCode::ACCEPTED, Json(resource(level))).into_response())
}

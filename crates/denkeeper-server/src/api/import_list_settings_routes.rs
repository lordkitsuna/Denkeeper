//! `/api/v5/settings/importlist` (upstream's v5
//! `ImportListSettingsController`): the clean library level and tag (D47).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{ImportListSettingsResource, ValidationFailure};
use denkeeper_db::import_lists::{self, ListSyncConfig};
use denkeeper_db::library;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::{laid_over, read_body};

/// Upstream's `ListSyncLevelType` names.
const LEVELS: [&str; 4] = ["disabled", "logOnly", "keepAndUnmonitor", "keepAndTag"];

fn resource(id: i32, config: &ListSyncConfig) -> ImportListSettingsResource {
    ImportListSettingsResource {
        id,
        list_sync_level: config.list_sync_level.clone(),
        list_sync_tag: config.list_sync_tag.unwrap_or(0),
    }
}

/// The level as stored, matched case-insensitively as upstream's enum
/// reading is.
fn level(sent: &str) -> Result<&'static str, ApiError> {
    LEVELS
        .into_iter()
        .find(|level| level.eq_ignore_ascii_case(sent.trim()))
        .ok_or_else(|| ApiError::BadRequest(format!("Invalid listSyncLevel: {sent}")))
}

/// Upstream answers with the id asked for (`GetResourceById`).
pub async fn get(
    State(api): State<ApiState>,
) -> Result<Json<ImportListSettingsResource>, ApiError> {
    get_by_id(State(api), Path(1)).await
}

pub async fn get_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<ImportListSettingsResource>, ApiError> {
    let config = import_lists::list_sync_config(&api.pool).await?;
    Ok(Json(resource(id, &config)))
}

/// 202 with the settings saved, the fields sent laid over the stored ones
/// (a field left out keeps its value). A tag is required for `keepAndTag`
/// (upstream's `ValidId`, "Tag must be specified"); a tag that doesn't
/// exist counts as none, since the column refers to `tags`.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let what = "import list settings";
    let sent: Value = read_body(&headers, &body, what)?;
    let current = resource(id, &import_lists::list_sync_config(&api.pool).await?);
    let request: ImportListSettingsResource = laid_over(&current, &sent, what)?;
    let level = level(&request.list_sync_level)?;
    let tag = if request.list_sync_tag > 0
        && library::tag(&api.pool, request.list_sync_tag)
            .await?
            .is_some()
    {
        Some(request.list_sync_tag)
    } else {
        None
    };
    if level == "keepAndTag" && tag.is_none() {
        return Err(ApiError::Validation(vec![ValidationFailure::rule(
            "ListSyncTag",
            "GreaterThanValidator",
            "Tag must be specified".to_owned(),
            json!(request.list_sync_tag),
        )]));
    }
    let config = ListSyncConfig {
        list_sync_level: level.to_owned(),
        list_sync_tag: tag,
    };
    import_lists::save_list_sync_config(&api.pool, &config).await?;
    Ok((StatusCode::ACCEPTED, Json(resource(id, &config))).into_response())
}

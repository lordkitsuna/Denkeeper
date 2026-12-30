//! `/sonarr/api/v3/languageprofile` (D230): Sonarr v4's deprecated
//! `LanguageProfileController` and `LanguageProfileSchemaController`
//! (GPLv3, Copyright Team Sonarr). Language profiles are gone from
//! Sonarr; its v3 answers one fixed profile, which every series names
//! (`languageProfileId` 1), and accepts changes without keeping them.

use axum::Json;
use axum::body::Bytes;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::command_routes::is_json;

/// The one profile: Sonarr's "Deprecated", English allowed and the cutoff.
fn deprecated() -> Value {
    let english = json!({"id": 1, "name": "English"});
    json!({
        "id": 1,
        "name": "Deprecated",
        "upgradeAllowed": true,
        "cutoff": english,
        "languages": [{"id": 0, "language": english, "allowed": true}],
    })
}

pub async fn list() -> Json<Value> {
    Json(Value::Array(vec![deprecated()]))
}

/// Any id: upstream's `GetResourceById` ignores it.
pub async fn get(Path(_id): Path<i32>) -> Json<Value> {
    Json(deprecated())
}

pub async fn schema() -> Json<Value> {
    Json(deprecated())
}

/// 202 with the posted profile, kept nowhere (upstream's `Accepted`).
async fn accepted(headers: &HeaderMap, body: &Bytes) -> Result<Response, ApiError> {
    if !is_json(headers) {
        return Err(ApiError::UnsupportedMediaType);
    }
    let resource: Value = serde_json::from_slice(body)
        .map_err(|error| ApiError::BadRequest(format!("Invalid JSON: {error}")))?;
    Ok((StatusCode::ACCEPTED, Json(resource)).into_response())
}

pub async fn create(headers: HeaderMap, body: Bytes) -> Result<Response, ApiError> {
    accepted(&headers, &body).await
}

pub async fn update(
    Path(_id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    accepted(&headers, &body).await
}

/// `/sonarr/api/v3/qualitydefinition/limits`: upstream's
/// `QualityDefinitionLimits`, the size range in MB per minute.
pub async fn quality_limits() -> Json<Value> {
    Json(json!({"min": 0, "max": 1000}))
}

/// Nothing to delete: 200, as upstream's empty `DeleteProfile`.
pub async fn delete(Path(_id): Path<i32>) -> StatusCode {
    StatusCode::OK
}

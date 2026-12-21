//! Lidarr's `/api/v1/releaseprofile` (its `ReleaseProfileController`;
//! D177): the music library's release profiles, without a name.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{MovieReleaseProfileRequest, ValidationFailure, parse_terms};
use denkeeper_db::music::{self, MusicReleaseProfile};
use denkeeper_db::{indexers, profiles::SaveReleaseProfileError};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

/// Lidarr's `ReleaseProfileResource`.
fn resource(profile: MusicReleaseProfile) -> Value {
    json!({
        "id": profile.id,
        "enabled": profile.enabled,
        "required": profile.required,
        "ignored": profile.ignored,
        "indexerId": profile.indexer_id,
        "tags": profile.tags,
    })
}

/// Lidarr's validator: some term, and an indexer that exists when the
/// profile is enabled. Its terms are lists; a comma-separated string is
/// taken too, as the movies' (D105), and a name is ignored.
async fn validate(
    api: &ApiState,
    id: i32,
    request: MovieReleaseProfileRequest,
) -> Result<MusicReleaseProfile, ApiError> {
    let required = parse_terms(&request.required, "required").map_err(ApiError::BadRequest)?;
    let ignored = parse_terms(&request.ignored, "ignored").map_err(ApiError::BadRequest)?;
    let mut tags = request.tags.unwrap_or_default();
    tags.sort_unstable();
    tags.dedup();
    let mut failures = Vec::new();
    if required.is_empty() && ignored.is_empty() {
        failures.push(ValidationFailure::rule(
            "",
            "",
            "Either 'Must contain' or 'Must not contain' is required".to_owned(),
            Value::Null,
        ));
    }
    if request.enabled
        && request.indexer_id != 0
        && !indexers::indexers(&api.pool, denkeeper_profiles::Library::Music)
            .await?
            .iter()
            .any(|indexer| indexer.id == request.indexer_id)
    {
        failures.push(ValidationFailure::rule(
            "IndexerId",
            "",
            "Indexer does not exist".to_owned(),
            Value::Null,
        ));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    Ok(MusicReleaseProfile {
        id,
        enabled: request.enabled,
        required,
        ignored,
        indexer_id: request.indexer_id,
        tags,
    })
}

fn save_error(error: SaveReleaseProfileError) -> ApiError {
    match error {
        SaveReleaseProfileError::MissingTags(_) => ApiError::BadRequest(error.to_string()),
        SaveReleaseProfileError::Database(error) => error.into(),
    }
}

async fn stored(api: &ApiState, id: i32) -> Result<Value, ApiError> {
    music::music_release_profile(&api.pool, id)
        .await?
        .map(resource)
        .ok_or(ApiError::NotFound)
}

pub async fn list(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(
        music::music_release_profiles(&api.pool)
            .await?
            .into_iter()
            .map(resource)
            .collect(),
    ))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(stored(&api, id).await?))
}

/// 201 with the new profile.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: MovieReleaseProfileRequest = read_body(&headers, &body, "release profile")?;
    let profile = validate(&api, 0, request).await?;
    let id = music::insert_music_release_profile(&api.pool, &profile)
        .await
        .map_err(save_error)?;
    let location = format!("{}/api/v1/releaseprofile/{id}", api.url_base);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(stored(&api, id).await?),
    )
        .into_response())
}

/// 202; the route's id names the profile.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: MovieReleaseProfileRequest = read_body(&headers, &body, "release profile")?;
    let profile = validate(&api, id, request).await?;
    if !music::update_music_release_profile(&api.pool, &profile)
        .await
        .map_err(save_error)?
    {
        return Err(ApiError::NotFound);
    }
    Ok((StatusCode::ACCEPTED, Json(stored(&api, id).await?)).into_response())
}

/// 200, as Lidarr.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    music::delete_music_release_profile(&api.pool, id).await?;
    Ok(StatusCode::OK)
}

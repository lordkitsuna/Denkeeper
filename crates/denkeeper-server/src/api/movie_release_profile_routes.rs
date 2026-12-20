//! Radarr's `/api/v3/releaseprofile` (its `ReleaseProfileController`;
//! D105): the movies' release profiles.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    MovieReleaseProfileRequest, MovieReleaseProfileResource, ValidationFailure, parse_terms,
};
use denkeeper_db::movies::{self, MovieReleaseProfile};
use denkeeper_db::{indexers, profiles::SaveReleaseProfileError};
use serde_json::Value;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

fn resource(profile: MovieReleaseProfile) -> MovieReleaseProfileResource {
    MovieReleaseProfileResource {
        id: profile.id,
        name: profile.name,
        enabled: profile.enabled,
        required: profile.required,
        ignored: profile.ignored,
        indexer_id: profile.indexer_id,
        tags: profile.tags,
    }
}

/// Upstream's validator, in its order.
async fn validate(
    api: &ApiState,
    id: i32,
    request: MovieReleaseProfileRequest,
) -> Result<MovieReleaseProfile, ApiError> {
    let required = parse_terms(&request.required, "required").map_err(ApiError::BadRequest)?;
    let ignored = parse_terms(&request.ignored, "ignored").map_err(ApiError::BadRequest)?;
    let mut tags = request.tags.unwrap_or_default();
    tags.sort_unstable();
    tags.dedup();
    let mut failures = Vec::new();
    // `context.AddFailure` carries no code or attempted value.
    let custom = |property: &str, message: &str| {
        ValidationFailure::rule(property, "", message.to_owned(), Value::Null)
    };
    if required.is_empty() && ignored.is_empty() {
        failures.push(custom(
            "Required",
            "'Must contain' or 'Must not contain' is required",
        ));
    }
    if required.iter().any(|term| term.trim().is_empty()) {
        failures.push(custom(
            "Required",
            "'Must contain' should not contain whitespaces or an empty string",
        ));
    }
    if ignored.iter().any(|term| term.trim().is_empty()) {
        failures.push(custom(
            "Ignored",
            "'Must not contain' should not contain whitespaces or an empty string",
        ));
    }
    // The movies' own indexers (D129).
    if request.enabled
        && request.indexer_id != 0
        && !indexers::indexers(&api.pool, denkeeper_profiles::Library::Movies)
            .await?
            .iter()
            .any(|indexer| indexer.id == request.indexer_id)
    {
        failures.push(custom("IndexerId", "Indexer does not exist"));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    Ok(MovieReleaseProfile {
        id,
        name: request.name,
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

async fn stored(api: &ApiState, id: i32) -> Result<MovieReleaseProfileResource, ApiError> {
    movies::movie_release_profile(&api.pool, id)
        .await?
        .map(resource)
        .ok_or(ApiError::NotFound)
}

pub async fn list(
    State(api): State<ApiState>,
) -> Result<Json<Vec<MovieReleaseProfileResource>>, ApiError> {
    Ok(Json(
        movies::movie_release_profiles(&api.pool)
            .await?
            .into_iter()
            .map(resource)
            .collect(),
    ))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<MovieReleaseProfileResource>, ApiError> {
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
    let id = movies::insert_movie_release_profile(&api.pool, &profile)
        .await
        .map_err(save_error)?;
    let location = format!("{}/api/v3/releaseprofile/{id}", api.url_base);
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
    if !movies::update_movie_release_profile(&api.pool, &profile)
        .await
        .map_err(save_error)?
    {
        return Err(ApiError::NotFound);
    }
    Ok((StatusCode::ACCEPTED, Json(stored(&api, id).await?)).into_response())
}

/// 200, as Radarr.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    movies::delete_movie_release_profile(&api.pool, id).await?;
    Ok(StatusCode::OK)
}

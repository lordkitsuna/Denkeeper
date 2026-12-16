//! `/api/v5/delayprofile` (upstream's v5 `DelayProfileController`; D38).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{DelayProfileRequest, DelayProfileResource, ValidationFailure};
use denkeeper_db::profiles::{self, DEFAULT_DELAY_PROFILE, DelayProfile, SaveDelayProfileError};
use serde::Deserialize;
use serde_json::json;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

fn resource(profile: &DelayProfile) -> DelayProfileResource {
    DelayProfileResource {
        id: profile.id,
        enable_usenet: profile.enable_usenet,
        enable_torrent: profile.enable_torrent,
        preferred_protocol: profile.preferred_protocol.clone(),
        usenet_delay: profile.usenet_delay,
        torrent_delay: profile.torrent_delay,
        bypass_if_highest_quality: profile.bypass_if_highest_quality,
        bypass_if_above_custom_format_score: profile.bypass_if_above_custom_format_score,
        minimum_custom_format_score: profile.minimum_custom_format_score,
        order: profile.order,
        tags: profile.tags.clone(),
    }
}

/// Upstream's validators, in its order; `id` is the profile being saved
/// (0 for a new one).
async fn validate(
    api: &ApiState,
    id: i32,
    request: &DelayProfileRequest,
) -> Result<DelayProfile, ApiError> {
    let mut tags = request.tags.clone().unwrap_or_default();
    tags.sort_unstable();
    tags.dedup();
    let mut failures = Vec::new();
    if id != DEFAULT_DELAY_PROFILE && tags.is_empty() {
        failures.push(ValidationFailure::not_blank("Tags", json!(tags)));
    }
    if id == DEFAULT_DELAY_PROFILE && !tags.is_empty() {
        failures.push(ValidationFailure::rule(
            "Tags",
            "EmptyCollectionValidator",
            "Collection Must Be Empty".to_owned(),
            json!(tags),
        ));
    }
    if !tags.is_empty()
        && profiles::delay_profiles(&api.pool)
            .await?
            .iter()
            .any(|other| other.id != id && other.tags.iter().any(|tag| tags.contains(tag)))
    {
        failures.push(ValidationFailure::rule(
            "Tags",
            "DelayProfileTagInUseValidator",
            "One or more tags is used in another profile".to_owned(),
            json!(tags),
        ));
    }
    for (property, label, value) in [
        ("UsenetDelay", "Usenet Delay", request.usenet_delay),
        ("TorrentDelay", "Torrent Delay", request.torrent_delay),
    ] {
        if value < 0 {
            failures.push(ValidationFailure::rule(
                property,
                "GreaterThanOrEqualValidator",
                format!("'{label}' must be greater than or equal to '0'. You entered {value}."),
                json!(value),
            ));
        }
    }
    if !request.enable_usenet && !request.enable_torrent {
        failures.push(ValidationFailure::rule(
            "",
            "PredicateValidator",
            "Either Usenet or Torrent should be enabled".to_owned(),
            serde_json::Value::Null,
        ));
    }
    let Some(protocol) = request.protocol() else {
        failures.push(ValidationFailure::rule(
            "PreferredProtocol",
            "EnumValidator",
            "'Preferred Protocol' must be usenet or torrent.".to_owned(),
            request.preferred_protocol.clone(),
        ));
        return Err(ApiError::Validation(failures));
    };
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    Ok(DelayProfile {
        id,
        enable_usenet: request.enable_usenet,
        enable_torrent: request.enable_torrent,
        preferred_protocol: protocol.to_owned(),
        usenet_delay: request.usenet_delay,
        torrent_delay: request.torrent_delay,
        order: request.order,
        bypass_if_highest_quality: request.bypass_if_highest_quality,
        bypass_if_above_custom_format_score: request.bypass_if_above_custom_format_score,
        minimum_custom_format_score: request.minimum_custom_format_score,
        tags,
    })
}

fn save_error(error: SaveDelayProfileError) -> ApiError {
    match error {
        SaveDelayProfileError::MissingTags(_) => ApiError::BadRequest(error.to_string()),
        SaveDelayProfileError::Database(error) => error.into(),
    }
}

async fn stored(api: &ApiState, id: i32) -> Result<DelayProfileResource, ApiError> {
    profiles::delay_profile(&api.pool, id)
        .await?
        .as_ref()
        .map(resource)
        .ok_or(ApiError::NotFound)
}

pub async fn list(
    State(api): State<ApiState>,
) -> Result<Json<Vec<DelayProfileResource>>, ApiError> {
    Ok(Json(
        profiles::delay_profiles(&api.pool)
            .await?
            .iter()
            .map(resource)
            .collect(),
    ))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<DelayProfileResource>, ApiError> {
    Ok(Json(stored(&api, id).await?))
}

/// 201 with the new profile, ordered after the others.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: DelayProfileRequest = read_body(&headers, &body, "delay profile")?;
    let profile = validate(&api, 0, &request).await?;
    let id = profiles::insert_delay_profile(&api.pool, &profile)
        .await
        .map_err(save_error)?;
    let location = format!("{}/api/v5/delayprofile/{id}", api.url_base);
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
    let request: DelayProfileRequest = read_body(&headers, &body, "delay profile")?;
    let profile = validate(&api, id, &request).await?;
    if !profiles::update_delay_profile(&api.pool, &profile)
        .await
        .map_err(save_error)?
    {
        return Err(ApiError::NotFound);
    }
    Ok((StatusCode::ACCEPTED, Json(stored(&api, id).await?)).into_response())
}

/// 204; the default profile can't go (405).
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    if id == DEFAULT_DELAY_PROFILE {
        return Err(ApiError::MethodNotAllowed(
            "Cannot delete global delay profile".to_owned(),
        ));
    }
    profiles::delete_delay_profile(&api.pool, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct ReorderQuery {
    after: Option<i32>,
}

/// Moves a profile after another (to the top without `after`); every
/// profile back.
pub async fn reorder(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    Query(query): Query<ReorderQuery>,
) -> Result<Json<Vec<DelayProfileResource>>, ApiError> {
    if profiles::delay_profile(&api.pool, id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    Ok(Json(
        profiles::reorder_delay_profiles(&api.pool, id, query.after)
            .await?
            .iter()
            .map(resource)
            .collect(),
    ))
}

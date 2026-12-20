//! `/api/v5/releaseprofile` (upstream's v5 `ReleaseProfileController`; D40).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{ReleaseProfileRequest, ReleaseProfileResource, ValidationFailure};
use denkeeper_db::profiles::{self, SaveReleaseProfileError};
use denkeeper_db::{indexers, library};
use denkeeper_profiles::release_profile::ReleaseProfile;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

fn resource(profile: ReleaseProfile) -> ReleaseProfileResource {
    ReleaseProfileResource {
        id: profile.id,
        name: profile.name,
        enabled: profile.enabled,
        required: profile.required,
        ignored: profile.ignored,
        air_date_restriction: profile.air_date_restriction,
        air_date_grace_period: profile.air_date_grace_period,
        allow_season_pack_without_all_episodes_aired: profile
            .allow_season_pack_without_all_episodes_aired,
        indexer_ids: profile.indexer_ids,
        tags: profile.tags,
        excluded_tags: profile.excluded_tags,
    }
}

fn sorted(values: Option<Vec<i32>>) -> Vec<i32> {
    let mut values = values.unwrap_or_default();
    values.sort_unstable();
    values.dedup();
    values
}

/// Upstream's validators, in its order.
async fn validate(
    api: &ApiState,
    id: i32,
    request: ReleaseProfileRequest,
) -> Result<ReleaseProfile, ApiError> {
    let required = request.required.unwrap_or_default();
    let ignored = request.ignored.unwrap_or_default();
    let indexer_ids = request.indexer_ids.unwrap_or_default();
    let tags = sorted(request.tags);
    let excluded_tags = sorted(request.excluded_tags);
    let mut failures = Vec::new();
    // `context.AddFailure` carries no code or attempted value.
    let custom = |property: &str, message: &str| {
        ValidationFailure::rule(property, "", message.to_owned(), Value::Null)
    };
    if required.is_empty()
        && ignored.is_empty()
        && !request.air_date_restriction
        && !request.allow_season_pack_without_all_episodes_aired
    {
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
    if request.enabled && !indexer_ids.is_empty() {
        let known: Vec<i32> = indexers::indexers(&api.pool, denkeeper_profiles::Library::Series)
            .await?
            .iter()
            .map(|indexer| indexer.id)
            .collect();
        for missing in indexer_ids.iter().filter(|id| !known.contains(id)) {
            failures.push(custom(
                "IndexerIds",
                &format!("Indexer does not exist: {missing}"),
            ));
        }
    }
    if request.air_date_grace_period.is_none() {
        failures.push(ValidationFailure::rule(
            "AirDateGracePeriod",
            "NotNullValidator",
            "'Air Date Grace Period' must not be empty.".to_owned(),
            Value::Null,
        ));
    }
    let both: Vec<i32> = tags
        .iter()
        .copied()
        .filter(|tag| excluded_tags.contains(tag))
        .collect();
    if !both.is_empty() {
        let labels: Vec<String> = library::tags(&api.pool)
            .await?
            .into_iter()
            .filter(|tag| both.contains(&tag.id))
            .map(|tag| tag.label)
            .collect();
        failures.push(ValidationFailure::rule(
            "ExcludedTags",
            "EmptyValidator",
            format!(
                "'{}' cannot be in both 'Tags' and 'Excluded Tags'",
                labels.join(", ")
            ),
            json!(both),
        ));
    }
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    Ok(ReleaseProfile {
        id,
        name: request.name,
        enabled: request.enabled,
        required,
        ignored,
        air_date_restriction: request.air_date_restriction,
        air_date_grace_period: request.air_date_grace_period.unwrap_or_default(),
        allow_season_pack_without_all_episodes_aired: request
            .allow_season_pack_without_all_episodes_aired,
        indexer_ids,
        tags,
        excluded_tags,
    })
}

fn save_error(error: SaveReleaseProfileError) -> ApiError {
    match error {
        SaveReleaseProfileError::MissingTags(_) => ApiError::BadRequest(error.to_string()),
        SaveReleaseProfileError::Database(error) => error.into(),
    }
}

async fn stored(api: &ApiState, id: i32) -> Result<ReleaseProfileResource, ApiError> {
    profiles::release_profile(&api.pool, id)
        .await?
        .map(resource)
        .ok_or(ApiError::NotFound)
}

pub async fn list(
    State(api): State<ApiState>,
) -> Result<Json<Vec<ReleaseProfileResource>>, ApiError> {
    Ok(Json(
        profiles::release_profiles(&api.pool)
            .await?
            .into_iter()
            .map(resource)
            .collect(),
    ))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<ReleaseProfileResource>, ApiError> {
    Ok(Json(stored(&api, id).await?))
}

/// 201 with the new profile.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: ReleaseProfileRequest = read_body(&headers, &body, "release profile")?;
    let profile = validate(&api, 0, request).await?;
    let id = profiles::insert_release_profile(&api.pool, &profile)
        .await
        .map_err(save_error)?;
    let location = format!("{}/api/v5/releaseprofile/{id}", api.url_base);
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
    let request: ReleaseProfileRequest = read_body(&headers, &body, "release profile")?;
    let profile = validate(&api, id, request).await?;
    if !profiles::update_release_profile(&api.pool, &profile)
        .await
        .map_err(save_error)?
    {
        return Err(ApiError::NotFound);
    }
    Ok((StatusCode::ACCEPTED, Json(stored(&api, id).await?)).into_response())
}

/// 204.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    profiles::delete_release_profile(&api.pool, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

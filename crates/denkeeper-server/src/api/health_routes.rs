//! `GET /api/v5/health` (upstream's `Sonarr.Api.V5/Health/HealthController.cs`):
//! the failing checks, run now (`health_checks`); Radarr's `GET
//! /api/v3/health` the movies' (D168); Lidarr's `GET /api/v1/health`
//! the music's (D177). Issues the user dismissed or snoozed are left out
//! (D190).

use axum::Json;
use axum::extract::State;
use denkeeper_api::HealthResource;
use denkeeper_profiles::Library;
use serde_json::Value;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::health::health_checks;

pub async fn list(State(api): State<ApiState>) -> Result<Json<Vec<HealthResource>>, ApiError> {
    let issues =
        health_checks::visible_health(&api.pool, api.api_key.expose().len(), Library::Series)
            .await?;
    Ok(Json(
        issues
            .iter()
            .map(health_checks::HealthIssue::resource)
            .collect(),
    ))
}

/// Radarr's `GET /api/v3/health`: the movies' report.
pub async fn list_movies(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    let issues =
        health_checks::visible_health(&api.pool, api.api_key.expose().len(), Library::Movies)
            .await?;
    Ok(Json(
        issues
            .iter()
            .map(health_checks::HealthIssue::radarr_resource)
            .collect(),
    ))
}

/// Lidarr's `GET /api/v1/health`: the music's report.
pub async fn list_music(State(api): State<ApiState>) -> Result<Json<Vec<Value>>, ApiError> {
    let issues =
        health_checks::visible_health(&api.pool, api.api_key.expose().len(), Library::Music)
            .await?;
    Ok(Json(
        issues
            .iter()
            .map(health_checks::HealthIssue::radarr_resource)
            .collect(),
    ))
}

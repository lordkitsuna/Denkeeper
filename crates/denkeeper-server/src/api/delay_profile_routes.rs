//! `/api/v5/delayprofile` (upstream's v5 `DelayProfileController`; D38),
//! Radarr's `/api/v3/delayprofile` on the movies' own (D105), and Lidarr's
//! `/api/v1/delayprofile` on the music library's (D177).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{DelayProfileRequest, DelayProfileResource, ValidationFailure};
use denkeeper_db::profiles::{self, DEFAULT_DELAY_PROFILE, DelayProfile, SaveDelayProfileError};
use denkeeper_db::{movies, music};
use denkeeper_profiles::Library::{self, Movies, Music, Series};
use serde::Deserialize;
use serde_json::json;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;

async fn all(api: &ApiState, library: Library) -> Result<Vec<DelayProfile>, ApiError> {
    Ok(match library {
        Series => profiles::delay_profiles(&api.pool).await?,
        Movies => movies::movie_delay_profiles(&api.pool).await?,
        Music => music::music_delay_profiles(&api.pool).await?,
    })
}

async fn one(api: &ApiState, library: Library, id: i32) -> Result<Option<DelayProfile>, ApiError> {
    Ok(match library {
        Series => profiles::delay_profile(&api.pool, id).await?,
        Movies => movies::movie_delay_profile(&api.pool, id).await?,
        Music => music::music_delay_profile(&api.pool, id).await?,
    })
}

fn api_path(library: Library) -> &'static str {
    match library {
        Series => "/api/v5",
        Movies => "/api/v3",
        Music => "/api/v1",
    }
}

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
    library: Library,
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
        && all(api, library)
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

async fn stored(
    api: &ApiState,
    library: Library,
    id: i32,
) -> Result<DelayProfileResource, ApiError> {
    one(api, library, id)
        .await?
        .as_ref()
        .map(resource)
        .ok_or(ApiError::NotFound)
}

async fn list_in(
    api: &ApiState,
    library: Library,
) -> Result<Json<Vec<DelayProfileResource>>, ApiError> {
    Ok(Json(
        all(api, library).await?.iter().map(resource).collect(),
    ))
}

pub async fn list(
    State(api): State<ApiState>,
) -> Result<Json<Vec<DelayProfileResource>>, ApiError> {
    list_in(&api, Series).await
}

pub async fn list_movie(
    State(api): State<ApiState>,
) -> Result<Json<Vec<DelayProfileResource>>, ApiError> {
    list_in(&api, Movies).await
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<DelayProfileResource>, ApiError> {
    Ok(Json(stored(&api, Series, id).await?))
}

pub async fn get_movie(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<DelayProfileResource>, ApiError> {
    Ok(Json(stored(&api, Movies, id).await?))
}

async fn create_in(
    api: &ApiState,
    library: Library,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let request: DelayProfileRequest = read_body(headers, body, "delay profile")?;
    let profile = validate(api, library, 0, &request).await?;
    let id = match library {
        Series => profiles::insert_delay_profile(&api.pool, &profile).await,
        Movies => movies::insert_movie_delay_profile(&api.pool, &profile).await,
        Music => music::insert_music_delay_profile(&api.pool, &profile).await,
    }
    .map_err(save_error)?;
    let location = format!("{}{}/delayprofile/{id}", api.url_base, api_path(library));
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(stored(api, library, id).await?),
    )
        .into_response())
}

/// 201 with the new profile, ordered after the others.
pub async fn create(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_in(&api, Series, &headers, &body).await
}

pub async fn create_movie(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_in(&api, Movies, &headers, &body).await
}

async fn update_in(
    api: &ApiState,
    library: Library,
    id: i32,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let request: DelayProfileRequest = read_body(headers, body, "delay profile")?;
    let profile = validate(api, library, id, &request).await?;
    let updated = match library {
        Series => profiles::update_delay_profile(&api.pool, &profile).await,
        Movies => movies::update_movie_delay_profile(&api.pool, &profile).await,
        Music => music::update_music_delay_profile(&api.pool, &profile).await,
    }
    .map_err(save_error)?;
    if !updated {
        return Err(ApiError::NotFound);
    }
    Ok((StatusCode::ACCEPTED, Json(stored(api, library, id).await?)).into_response())
}

/// 202; the route's id names the profile.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    update_in(&api, Series, id, &headers, &body).await
}

pub async fn update_movie(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    update_in(&api, Movies, id, &headers, &body).await
}

fn refuse_default(id: i32) -> Result<(), ApiError> {
    if id == DEFAULT_DELAY_PROFILE {
        return Err(ApiError::MethodNotAllowed(
            "Cannot delete global delay profile".to_owned(),
        ));
    }
    Ok(())
}

/// 204; the default profile can't go (405).
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    refuse_default(id)?;
    profiles::delete_delay_profile(&api.pool, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 200, as Radarr; the default profile can't go (405).
pub async fn delete_movie(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    refuse_default(id)?;
    movies::delete_movie_delay_profile(&api.pool, id).await?;
    Ok(StatusCode::OK)
}

#[derive(Debug, Deserialize)]
pub struct ReorderQuery {
    after: Option<i32>,
}

async fn reorder_in(
    api: &ApiState,
    library: Library,
    id: i32,
    after: Option<i32>,
) -> Result<Json<Vec<DelayProfileResource>>, ApiError> {
    if one(api, library, id).await?.is_none() {
        return Err(ApiError::NotFound);
    }
    let all = match library {
        Series => profiles::reorder_delay_profiles(&api.pool, id, after).await?,
        Movies => movies::reorder_movie_delay_profiles(&api.pool, id, after).await?,
        Music => music::reorder_music_delay_profiles(&api.pool, id, after).await?,
    };
    Ok(Json(all.iter().map(resource).collect()))
}

/// Moves a profile after another (to the top without `after`); every
/// profile back.
pub async fn reorder(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    Query(query): Query<ReorderQuery>,
) -> Result<Json<Vec<DelayProfileResource>>, ApiError> {
    reorder_in(&api, Series, id, query.after).await
}

pub async fn reorder_movie(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    Query(query): Query<ReorderQuery>,
) -> Result<Json<Vec<DelayProfileResource>>, ApiError> {
    reorder_in(&api, Movies, id, query.after).await
}

// ---- Lidarr's `/api/v1/delayprofile` (D177) ----

pub async fn list_music(
    State(api): State<ApiState>,
) -> Result<Json<Vec<DelayProfileResource>>, ApiError> {
    list_in(&api, Music).await
}

pub async fn get_music(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<DelayProfileResource>, ApiError> {
    Ok(Json(stored(&api, Music, id).await?))
}

pub async fn create_music(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_in(&api, Music, &headers, &body).await
}

pub async fn update_music(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    update_in(&api, Music, id, &headers, &body).await
}

/// 200, as Lidarr; the default profile can't go (405).
pub async fn delete_music(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    refuse_default(id)?;
    music::delete_music_delay_profile(&api.pool, id).await?;
    Ok(StatusCode::OK)
}

/// Lidarr names the query `afterId`; `after`, as the others, is taken
/// too (the shared pages send it).
#[derive(Debug, Deserialize)]
pub struct MusicReorderQuery {
    #[serde(rename = "afterId", alias = "after")]
    after: Option<i32>,
}

pub async fn reorder_music(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    Query(query): Query<MusicReorderQuery>,
) -> Result<Json<Vec<DelayProfileResource>>, ApiError> {
    reorder_in(&api, Music, id, query.after).await
}

//! `/api/v5/settings/indexer` and `/api/v5/settings/downloadclient`
//! (upstream's v5 `IndexerSettingsController` and
//! `DownloadClientSettingsController`; D53). Each is one row; `GET /{id}`
//! answers with the id asked, as upstream's `GetResourceById`. Radarr's
//! `/api/v3/config/indexer` adds the movies' own options to the shared
//! ones (D134); Lidarr's `/api/v1/config/indexer` is the shared row as
//! the shows' (D177).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{
    DownloadClientSettingsResource, IndexerConfigResource, IndexerSettingsResource,
    ValidationFailure,
};
use denkeeper_db::client_settings::{
    self, DownloadClientSettings, IndexerSettings, MovieIndexerSettings,
};
use denkeeper_db::commands::command_names;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::{laid_over, read_body};

fn indexer_resource(id: i32, settings: IndexerSettings) -> IndexerSettingsResource {
    IndexerSettingsResource {
        id,
        minimum_age: settings.minimum_age,
        retention: settings.retention,
        maximum_size: settings.maximum_size,
        rss_sync_interval: settings.rss_sync_interval,
    }
}

pub async fn get_indexer(
    State(api): State<ApiState>,
) -> Result<Json<IndexerSettingsResource>, ApiError> {
    get_indexer_by_id(State(api), Path(1)).await
}

pub async fn get_indexer_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<IndexerSettingsResource>, ApiError> {
    let settings = client_settings::indexer_settings(&api.pool).await?;
    Ok(Json(indexer_resource(id, settings)))
}

fn at_least_zero(property: &str, label: &str, value: i32) -> Option<ValidationFailure> {
    (value < 0).then(|| {
        ValidationFailure::rule(
            property,
            "GreaterThanOrEqualValidator",
            format!("'{label}' must be greater than or equal to '0'."),
            json!(value),
        )
    })
}

/// 202 with the settings saved, the fields sent laid over the stored ones
/// (a field left out keeps its value); the RSS sync is scheduled anew at
/// once.
pub async fn update_indexer(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: Value = read_body(&headers, &body, "indexer settings")?;
    let current = indexer_resource(id, client_settings::indexer_settings(&api.pool).await?);
    let request: IndexerSettingsResource = laid_over(&current, &sent, "indexer settings")?;
    let settings = IndexerSettings {
        minimum_age: request.minimum_age,
        retention: request.retention,
        maximum_size: request.maximum_size,
        rss_sync_interval: request.rss_sync_interval,
    };
    validate_indexer(&settings)?;
    client_settings::save_indexer_settings(&api.pool, &settings).await?;
    crate::scheduler::apply_rss_interval(&api.pool, settings.rss_sync_interval).await?;
    Ok((StatusCode::ACCEPTED, Json(indexer_resource(id, settings))).into_response())
}

/// Upstream's rules (Sonarr's and Radarr's alike), and a maximum size of
/// at least 0 (Sonarr doesn't check it).
fn validate_indexer(settings: &IndexerSettings) -> Result<(), ApiError> {
    let mut failures: Vec<ValidationFailure> = [
        at_least_zero("MinimumAge", "Minimum Age", settings.minimum_age),
        at_least_zero("Retention", "Retention", settings.retention),
        at_least_zero("MaximumSize", "Maximum Size", settings.maximum_size),
    ]
    .into_iter()
    .flatten()
    .collect();
    let interval = settings.rss_sync_interval;
    // Upstream stops at 120 minutes; Denkeeper allows up to a day (D191).
    if interval != 0 && !(10..=1440).contains(&interval) {
        failures.push(ValidationFailure::rule(
            "RssSyncInterval",
            "RssSyncIntervalValidator",
            "Must be between 10 and 1440 or 0 to disable".to_owned(),
            json!(interval),
        ));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(ApiError::Validation(failures))
    }
}

fn movie_indexer_resource(
    id: i32,
    shared: IndexerSettings,
    movies: MovieIndexerSettings,
) -> IndexerConfigResource {
    IndexerConfigResource {
        id,
        minimum_age: shared.minimum_age,
        maximum_size: shared.maximum_size,
        retention: shared.retention,
        rss_sync_interval: shared.rss_sync_interval,
        prefer_indexer_flags: movies.prefer_indexer_flags,
        availability_delay: movies.availability_delay,
        allow_hardcoded_subs: movies.allow_hardcoded_subs,
        whitelisted_hardcoded_subs: Some(movies.whitelisted_hardcoded_subs),
    }
}

pub async fn get_movie_indexer(
    State(api): State<ApiState>,
) -> Result<Json<IndexerConfigResource>, ApiError> {
    get_movie_indexer_by_id(State(api), Path(1)).await
}

pub async fn get_movie_indexer_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<IndexerConfigResource>, ApiError> {
    let shared = client_settings::indexer_settings(&api.pool).await?;
    let movies = client_settings::movie_indexer_settings(&api.pool).await?;
    Ok(Json(movie_indexer_resource(id, shared, movies)))
}

/// 202 with the settings saved, the shared ones for the shows too; the
/// fields sent are laid over the stored ones, so a field left out (or a
/// null allowed-subs list) keeps its value.
pub async fn update_movie_indexer(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: Value = read_body(&headers, &body, "indexer config")?;
    let stored = client_settings::movie_indexer_settings(&api.pool).await?;
    let current = movie_indexer_resource(
        id,
        client_settings::indexer_settings(&api.pool).await?,
        stored.clone(),
    );
    let request: IndexerConfigResource = laid_over(&current, &sent, "indexer config")?;
    let shared = IndexerSettings {
        minimum_age: request.minimum_age,
        retention: request.retention,
        maximum_size: request.maximum_size,
        rss_sync_interval: request.rss_sync_interval,
    };
    validate_indexer(&shared)?;
    let movies = MovieIndexerSettings {
        availability_delay: request.availability_delay,
        prefer_indexer_flags: request.prefer_indexer_flags,
        allow_hardcoded_subs: request.allow_hardcoded_subs,
        whitelisted_hardcoded_subs: request
            .whitelisted_hardcoded_subs
            .unwrap_or(stored.whitelisted_hardcoded_subs),
    };
    client_settings::save_movie_indexer_settings(&api.pool, &shared, &movies).await?;
    crate::scheduler::apply_rss_interval(&api.pool, shared.rss_sync_interval).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(movie_indexer_resource(id, shared, movies)),
    )
        .into_response())
}

fn client_resource(id: i32, settings: DownloadClientSettings) -> DownloadClientSettingsResource {
    DownloadClientSettingsResource {
        id,
        download_client_working_folders: Some(settings.download_client_working_folders),
        enable_completed_download_handling: settings.enable_completed_download_handling,
        auto_redownload_failed: settings.auto_redownload_failed,
        auto_redownload_failed_from_interactive_search: settings
            .auto_redownload_failed_from_interactive_search,
    }
}

pub async fn get_download_client(
    State(api): State<ApiState>,
) -> Result<Json<DownloadClientSettingsResource>, ApiError> {
    get_download_client_by_id(State(api), Path(1)).await
}

pub async fn get_download_client_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<DownloadClientSettingsResource>, ApiError> {
    let settings = client_settings::download_client_settings(&api.pool).await?;
    Ok(Json(client_resource(id, settings)))
}

/// The download poll's interval in minutes: the scheduled task's.
async fn poll_interval(api: &ApiState) -> Result<i32, ApiError> {
    Ok(denkeeper_db::commands::scheduled_tasks(&api.pool)
        .await?
        .into_iter()
        .find(|task| task.name == command_names::REFRESH_MONITORED_DOWNLOADS)
        .map_or(1, |task| task.interval_minutes))
}

/// Radarr's `DownloadClientConfigResource`: the shared settings and its
/// `checkForFinishedDownloadInterval`, the one download poll's (D170).
fn movie_client_resource(id: i32, settings: DownloadClientSettings, interval: i32) -> Value {
    let mut resource = serde_json::to_value(client_resource(id, settings)).unwrap_or_default();
    resource["checkForFinishedDownloadInterval"] = json!(interval);
    resource
}

/// Radarr's `GET /api/v3/config/downloadclient`.
pub async fn get_movie_download_client(
    State(api): State<ApiState>,
) -> Result<Json<Value>, ApiError> {
    get_movie_download_client_by_id(State(api), Path(1)).await
}

pub async fn get_movie_download_client_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let settings = client_settings::download_client_settings(&api.pool).await?;
    Ok(Json(movie_client_resource(
        id,
        settings,
        poll_interval(&api).await?,
    )))
}

/// 202 with the settings saved: the shows' too, and the poll's interval
/// (at least a minute, as Radarr schedules it; a missing one is kept).
pub async fn update_movie_download_client(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    // The shared settings, as the shows' route saves them.
    update_download_client(State(api.clone()), Path(id), headers.clone(), body.clone()).await?;
    let request: Value = read_body(&headers, &body, "download client settings")?;
    let sent = request
        .as_object()
        .and_then(|fields| {
            fields
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case("checkForFinishedDownloadInterval"))
        })
        .and_then(|(_, value)| value.as_i64());
    if let Some(minutes) = sent {
        let minutes = i32::try_from(minutes.max(1)).unwrap_or(i32::MAX);
        denkeeper_db::commands::ensure_scheduled_task(
            &api.pool,
            command_names::REFRESH_MONITORED_DOWNLOADS,
            minutes,
        )
        .await?;
    }
    let settings = client_settings::download_client_settings(&api.pool).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(movie_client_resource(
            id,
            settings,
            poll_interval(&api).await?,
        )),
    )
        .into_response())
}

/// 202 with the settings saved, the fields sent laid over the stored ones
/// (a field left out keeps its value, a null working folders value too).
/// Upstream has no rules here.
pub async fn update_download_client(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let what = "download client settings";
    let sent: Value = read_body(&headers, &body, what)?;
    let stored = client_settings::download_client_settings(&api.pool).await?;
    let current = client_resource(id, stored.clone());
    let request: DownloadClientSettingsResource = laid_over(&current, &sent, what)?;
    let settings = DownloadClientSettings {
        download_client_working_folders: request
            .download_client_working_folders
            .unwrap_or(stored.download_client_working_folders),
        enable_completed_download_handling: request.enable_completed_download_handling,
        auto_redownload_failed: request.auto_redownload_failed,
        auto_redownload_failed_from_interactive_search: request
            .auto_redownload_failed_from_interactive_search,
    };
    client_settings::save_download_client_settings(&api.pool, &settings).await?;
    Ok((StatusCode::ACCEPTED, Json(client_resource(id, settings))).into_response())
}

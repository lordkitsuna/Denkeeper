//! `/api/v1/albumstudio` (Lidarr's `AlbumStudioController`; D177):
//! monitoring for several artists and their albums at once.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_db::music;
use serde::Deserialize;
use serde_json::json;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::monitor_new_items;
use crate::api::series_edit::read_body;
use crate::music_artists::{MonitoringOptions, set_album_monitored_status};

/// Lidarr's `AlbumStudioResource`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlbumStudioRequest {
    artist: Vec<StudioArtist>,
    monitoring_options: Option<MonitoringOptions>,
    monitor_new_items: Option<String>,
}

/// Lidarr's `AlbumStudioArtistResource`; its `albums` are ignored, as
/// Lidarr's.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StudioArtist {
    id: i32,
    monitored: Option<bool>,
}

/// `POST`: 202 with `{}`. Each artist's monitoring as sent (`none`
/// unmonitors it), its new items' monitoring, and its albums' by the
/// monitoring options (Lidarr's `SetAlbumMonitoredStatus`). An unknown
/// artist is skipped (Lidarr fails the request).
pub async fn update(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: AlbumStudioRequest = read_body(&headers, &body, "album studio")?;
    let none = request.monitoring_options.as_ref().is_some_and(|options| {
        options
            .monitor
            .as_deref()
            .is_some_and(|monitor| monitor.eq_ignore_ascii_case("none"))
    });
    for entry in &request.artist {
        let Some(artist) = music::artist_views(&api.pool, Some(entry.id)).await?.pop() else {
            continue;
        };
        let monitored = !none && entry.monitored.unwrap_or(artist.monitored);
        let new_items = request.monitor_new_items.as_deref().map_or_else(
            || artist.monitor_new_items.clone(),
            |text| monitor_new_items(Some(text)),
        );
        set_album_monitored_status(
            &api.pool,
            &artist,
            request.monitoring_options.as_ref(),
            monitored,
            &new_items,
        )
        .await?;
    }
    Ok((StatusCode::ACCEPTED, Json(json!({}))).into_response())
}

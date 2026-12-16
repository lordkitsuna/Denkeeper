//! `/api/v5/episode` reads (upstream's `Sonarr.Api.V5/Episodes/EpisodeController.cs`).
//! Numbers come from the series' display ordering; episodes it doesn't number
//! aren't listed (D16).

use axum::Json;
use axum::extract::{Path, RawQuery, State};
use denkeeper_api::EpisodeResource;
use denkeeper_db::library::{self, EpisodeFilter};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;

/// Upstream's precedence: `seriesId` (with an optional `seasonNumber`), else
/// `episodeIds`, else `episodeFileId`, else 400. Of `includeSubresources`,
/// `images` adds each episode's images (D90); `series` and `episodeFile`
/// are accepted and ignored for now.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<EpisodeResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let series_id = query.int("seriesId")?;
    let season_number = query.int("seasonNumber")?;
    let episode_ids = query.ints("episodeIds")?;
    let episode_file_id = query.int("episodeFileId")?;
    let filter = if let Some(series_id) = series_id {
        EpisodeFilter {
            series_ids: Some(vec![series_id]),
            season_number,
            ..EpisodeFilter::default()
        }
    } else if !episode_ids.is_empty() {
        EpisodeFilter {
            episode_ids: Some(episode_ids),
            ..EpisodeFilter::default()
        }
    } else if let Some(episode_file_id) = episode_file_id {
        EpisodeFilter {
            episode_file_id: Some(episode_file_id),
            ..EpisodeFilter::default()
        }
    } else {
        return Err(ApiError::BadRequest(
            "seriesId or episodeIds must be provided".to_owned(),
        ));
    };
    let views = library::episode_views(&api.pool, &filter).await?;
    let resource = if query.includes("images") {
        EpisodeResource::with_images
    } else {
        EpisodeResource::from_view
    };
    Ok(Json(views.iter().map(resource).collect()))
}

/// One episode, always with its images, as upstream.
pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<EpisodeResource>, ApiError> {
    let filter = EpisodeFilter {
        episode_ids: Some(vec![id]),
        ..EpisodeFilter::default()
    };
    library::episode_views(&api.pool, &filter)
        .await?
        .first()
        .map(|view| Json(EpisodeResource::with_images(view)))
        .ok_or(ApiError::NotFound)
}

//! `/api/v5/rename` and `/api/v5/rename/bulk` (upstream's v5
//! `RenameEpisodeController`; D44): what renaming would change.

use axum::Json;
use axum::extract::{RawQuery, State};
use denkeeper_api::RenameEpisodeResource;
use denkeeper_db::library;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::import::rename::{self, RenamePreview};

fn resource(preview: RenamePreview) -> RenameEpisodeResource {
    RenameEpisodeResource {
        id: preview.episode_file_id,
        series_id: preview.series_id,
        season_number: preview.season_number,
        episode_numbers: preview.episode_numbers,
        episode_file_id: preview.episode_file_id,
        existing_path: preview.existing_path,
        new_path: preview.new_path,
    }
}

/// One series, or one season of it; 404 for a series that doesn't exist,
/// as upstream's lookup throws.
pub async fn previews(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<RenameEpisodeResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let series_id = query.int("seriesId")?.unwrap_or(0);
    if library::series_location(&api.pool, series_id)
        .await?
        .is_none()
    {
        return Err(ApiError::NotFound);
    }
    let season = query.int("seasonNumber")?;
    Ok(Json(
        rename::previews(&api.pool, series_id, season)
            .await?
            .into_iter()
            .map(resource)
            .collect(),
    ))
}

/// Several series; ids that don't exist are left out.
pub async fn bulk(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<RenameEpisodeResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let ids = query.ints("seriesIds")?;
    if ids.is_empty() {
        return Err(ApiError::BadRequest(
            "seriesIds must be provided".to_owned(),
        ));
    }
    if ids.iter().any(|id| *id <= 0) {
        return Err(ApiError::BadRequest(
            "seriesIds must be positive integers".to_owned(),
        ));
    }
    Ok(Json(
        rename::bulk_previews(&api.pool, &ids)
            .await?
            .into_iter()
            .map(resource)
            .collect(),
    ))
}

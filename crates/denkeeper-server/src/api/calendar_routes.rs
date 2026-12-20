//! `/api/v5/calendar` (upstream's `Calendar/CalendarController.cs`):
//! episodes airing between `start` and `end`.

use axum::Json;
use axum::extract::{Path, RawQuery, State};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use denkeeper_api::EpisodeResource;
use denkeeper_db::library;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::api::wanted_routes;

/// An ISO date or date-time; a bare date is its start (UTC).
pub(crate) fn instant(text: &str) -> Result<DateTime<Utc>, ApiError> {
    let text = text.trim();
    if let Ok(when) = text.parse::<DateTime<Utc>>() {
        return Ok(when);
    }
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|start| start.and_utc())
        .ok_or_else(|| ApiError::BadRequest(format!("Invalid date: {text}")))
}

/// Upstream's defaults: from today to two days on; unmonitored left out,
/// specials in; `tags` keeps series with any of them.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<EpisodeResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let today = Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map_or_else(Utc::now, |start| start.and_utc());
    let start = query
        .text("start")
        .map(instant)
        .transpose()?
        .unwrap_or(today);
    let end = query
        .text("end")
        .map(instant)
        .transpose()?
        .unwrap_or(today + TimeDelta::days(2));
    let include_unmonitored = query.bool("includeUnmonitored", false)?;
    let include_specials = query.bool("includeSpecials", true)?;
    let tags: Vec<i32> = query
        .text("tags")
        .unwrap_or_default()
        .split(',')
        .filter_map(|tag| tag.trim().parse().ok())
        .collect();
    let include_series = query.includes("series");
    let include_images = query.includes("images");
    let ids: Vec<i32> = library::calendar_entries(&api.pool, start, end)
        .await?
        .into_iter()
        .filter(|entry| {
            (include_unmonitored || entry.monitored)
                && (include_specials || entry.season_number > 0)
                && (tags.is_empty() || entry.series_tags.iter().any(|tag| tags.contains(tag)))
        })
        .map(|entry| entry.episode_id)
        .collect();
    Ok(Json(
        wanted_routes::resources(&api, &ids, include_series, include_images).await?,
    ))
}

/// One calendar episode, with its images as upstream's base controller
/// gives them.
pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<EpisodeResource>, ApiError> {
    wanted_routes::resources(&api, &[id], false, true)
        .await?
        .pop()
        .map(Json)
        .ok_or(ApiError::NotFound)
}

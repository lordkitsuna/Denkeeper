//! `/feed/v5/calendar/sonarr.ics` (upstream's v5 `CalendarFeedController`;
//! D75): the calendar as iCalendar for calendar apps, behind the API key
//! like the rest of the API (`?apikey=` works, as upstream).

use std::collections::HashMap;

use axum::extract::{RawQuery, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveTime, TimeDelta, Utc};
use denkeeper_db::library::{self, EpisodeFilter, SeriesType};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::ical::{Event, Ical, When};
use crate::api::query::Query;

/// Upstream's calendar name.
const NAME: &str = "Sonarr TV Schedule";

/// Tags by id or label, as upstream's `GetTag(string)`; unknown ones match
/// nothing.
pub(crate) async fn tag_ids(api: &ApiState, text: &str) -> Result<Vec<i32>, ApiError> {
    let wanted: Vec<&str> = text
        .split(',')
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let known = library::tags(&api.pool).await?;
    Ok(wanted
        .iter()
        .map(|wanted| {
            known
                .iter()
                .find(|tag| tag.id.to_string() == *wanted || tag.label.eq_ignore_ascii_case(wanted))
                .map_or(0, |tag| tag.id)
        })
        .collect())
}

/// The feed's days, `past_days` before `today` to `future_days` after:
/// 400 when a count runs past the dates there are, rather than a panic.
///
/// # Errors
/// A day count out of range.
pub fn feed_window(
    today: DateTime<Utc>,
    past_days: i32,
    future_days: i32,
) -> Result<(DateTime<Utc>, DateTime<Utc>), ApiError> {
    let start = today.checked_sub_signed(TimeDelta::days(i64::from(past_days)));
    let end = today.checked_add_signed(TimeDelta::days(i64::from(future_days)));
    start
        .zip(end)
        .ok_or_else(|| ApiError::BadRequest("pastDays or futureDays is out of range".to_owned()))
}

/// Upstream's defaults: a week back, four weeks on, monitored only,
/// specials in. TMDB has dates without air times, so an episode with no
/// time is an all-day event on its air date (upstream's `asAllDay` for
/// all).
pub async fn get(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let past_days = query.int("pastDays")?.unwrap_or(7);
    let future_days = query.int("futureDays")?.unwrap_or(28);
    let unmonitored = query.bool("unmonitored", false)?;
    let premieres_only = query.bool("premieresOnly", false)?;
    let as_all_day = query.bool("asAllDay", false)?;
    let include_specials = query.bool("includeSpecials", true)?;
    let tags = tag_ids(&api, query.text("tags").unwrap_or_default()).await?;
    let now = Utc::now();
    let today = now.date_naive().and_time(NaiveTime::MIN).and_utc();
    let (start, end) = feed_window(today, past_days, future_days)?;

    let entries: Vec<_> = library::calendar_entries(&api.pool, start, end)
        .await?
        .into_iter()
        .filter(|entry| {
            (unmonitored || entry.monitored)
                && (include_specials || entry.season_number > 0)
                && (tags.is_empty() || entry.series_tags.iter().any(|tag| tags.contains(tag)))
        })
        .collect();
    let filter = EpisodeFilter {
        episode_ids: Some(entries.iter().map(|entry| entry.episode_id).collect()),
        ..EpisodeFilter::default()
    };
    let episodes: HashMap<i32, _> = library::episode_views(&api.pool, &filter)
        .await?
        .into_iter()
        .map(|episode| (episode.id, episode))
        .collect();
    let mut series_ids: Vec<i32> = episodes.values().map(|episode| episode.series_id).collect();
    series_ids.sort_unstable();
    series_ids.dedup();
    let series: HashMap<i32, _> = library::series_views(&api.pool, Some(&series_ids))
        .await?
        .into_iter()
        .map(|series| (series.id, series))
        .collect();

    let mut calendar = Ical::new(NAME);
    for entry in &entries {
        let Some(episode) = episodes.get(&entry.episode_id) else {
            continue;
        };
        let Some(series) = series.get(&episode.series_id) else {
            continue;
        };
        if premieres_only && (episode.season_number == 0 || episode.episode_number != 1) {
            continue;
        }
        let (start, end) = match (episode.air_date_utc, episode.air_date) {
            (Some(at), _) if as_all_day => (When::Day(at.date_naive()), None),
            (Some(at), _) => (
                When::At(at),
                Some(When::At(
                    at + TimeDelta::minutes(i64::from(series.runtime.unwrap_or(0))),
                )),
            ),
            (None, Some(day)) => (When::Day(day), None),
            (None, None) => continue,
        };
        let title = episode.title.as_deref().unwrap_or_default();
        let summary = match series.series_type {
            SeriesType::Daily => format!("{} - {title}", series.title),
            _ => format!(
                "{} - {}x{:02} - {title}",
                series.title, episode.season_number, episode.episode_number
            ),
        };
        let uid = format!("NzbDrone_episode_{}", episode.id);
        calendar.event(&Event {
            uid: &uid,
            confirmed: Some(episode.episode_file_id.is_some()),
            description: episode.overview.as_deref(),
            category: series.network.as_deref(),
            start,
            end,
            summary: &summary,
            stamp: now,
        });
    }
    Ok((
        [(header::CONTENT_TYPE, "text/calendar; charset=utf-8")],
        calendar.finish(),
    )
        .into_response())
}

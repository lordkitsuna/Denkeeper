//! Radarr's movie calendar and Wanted lists (D154): `/api/v3/calendar`
//! (`CalendarController`), `/feed/v3/calendar/radarr.ics`
//! (`CalendarFeedController`), `/api/v3/wanted/missing`
//! (`MissingController`) and `/api/v3/wanted/cutoff` (`CutoffController`).

use axum::Json;
use axum::extract::{RawQuery, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveTime, TimeDelta, Utc};
use denkeeper_api::{MovieResource, PagingResource};
use denkeeper_db::movies::{self, MovieRow};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::calendar_feed::tag_ids;
use crate::api::calendar_routes::instant;
use crate::api::ical::{Event, Ical, When};
use crate::api::movie_routes::resources;
use crate::api::query::Query;
use crate::movie_search::movie_search_commands::{movies_below_cutoff, movies_without_files};

/// Radarr's calendar name.
const NAME: &str = "Radarr Movies Calendar";

/// Radarr's `CalendarReleaseType`, in its order (an enum's number is its
/// index).
const RELEASE_TYPES: [&str; 3] = ["cinemaRelease", "digitalRelease", "physicalRelease"];

/// Radarr's `MoviesBetweenDates`: a release of any kind from `start` to
/// `end`, both included; monitored ones unless `unmonitored`.
fn released_between(
    row: &MovieRow,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    unmonitored: bool,
) -> bool {
    (unmonitored || row.monitored)
        && [row.in_cinemas, row.physical_release, row.digital_release]
            .into_iter()
            .flatten()
            .any(|date| start <= date && date <= end)
}

/// Movies with any of `tags`, or all when there are none.
fn tagged(row: &MovieRow, tags: &[i32]) -> bool {
    tags.is_empty() || row.tags.iter().any(|tag| tags.contains(tag))
}

fn today() -> DateTime<Utc> {
    Utc::now().date_naive().and_time(NaiveTime::MIN).and_utc()
}

/// `GET /api/v3/calendar`: from today to two days on by default, ordered
/// by the cinema, digital and physical release dates (no date first, as
/// .NET orders nullable dates). `tags` by id or label.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let start = query
        .text("start")
        .map(instant)
        .transpose()?
        .unwrap_or_else(today);
    let end = query
        .text("end")
        .map(instant)
        .transpose()?
        .unwrap_or_else(|| today() + TimeDelta::days(2));
    let unmonitored = query.bool("unmonitored", false)?;
    let tags = tag_ids(&api, query.text("tags").unwrap_or_default()).await?;
    let mut rows: Vec<MovieRow> = movies::movies(&api.pool)
        .await?
        .into_iter()
        .filter(|row| released_between(row, start, end, unmonitored) && tagged(row, &tags))
        .collect();
    rows.sort_by_key(|row| (row.in_cinemas, row.digital_release, row.physical_release));
    Ok(Json(resources(&api, &rows).await?))
}

/// The release types asked for, by name (case ignored) or number; all
/// when none are.
fn release_types(query: &Query) -> Result<Vec<&'static str>, ApiError> {
    let mut types = Vec::new();
    for text in query.texts("releaseTypes") {
        let found = match text.parse::<usize>() {
            Ok(number) => RELEASE_TYPES.get(number).copied(),
            Err(_) => RELEASE_TYPES
                .iter()
                .copied()
                .find(|name| name.eq_ignore_ascii_case(text)),
        };
        types.push(found.ok_or_else(|| {
            ApiError::BadRequest(format!("The value '{text}' is not valid for releaseTypes."))
        })?);
    }
    if types.is_empty() {
        types.extend(RELEASE_TYPES);
    }
    Ok(types)
}

/// `GET /feed/v3/calendar/radarr.ics`: a week back and four weeks on by
/// default, the movies in the order they were added, an all-day event
/// per release date of the types asked for. Behind the API key as the
/// rest of the API (`?apikey=` works, as Radarr).
pub async fn feed(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let past_days = query.int("pastDays")?.unwrap_or(7);
    let future_days = query.int("futureDays")?.unwrap_or(28);
    let unmonitored = query.bool("unmonitored", false)?;
    let tags = tag_ids(&api, query.text("tags").unwrap_or_default()).await?;
    let types = release_types(&query)?;
    let now = Utc::now();
    let start = today() - TimeDelta::days(i64::from(past_days));
    let end = today() + TimeDelta::days(i64::from(future_days));
    let mut rows: Vec<MovieRow> = movies::movies(&api.pool)
        .await?
        .into_iter()
        .filter(|row| released_between(row, start, end, unmonitored) && tagged(row, &tags))
        .collect();
    rows.sort_by_key(|row| row.added);
    let mut calendar = Ical::with_product("-//radarr.video//Radarr//EN", NAME);
    for row in &rows {
        for kind in &types {
            let (date, suffix, label) = match *kind {
                "cinemaRelease" => (row.in_cinemas, "_cinemas", "(Theatrical Release)"),
                "digitalRelease" => (row.digital_release, "_digital", "(Digital Release)"),
                _ => (row.physical_release, "_physical", "(Physical Release)"),
            };
            let Some(date) = date else {
                continue;
            };
            let day = When::Day(date.date_naive());
            // Radarr names the movie's metadata id; a movie here has one.
            let uid = format!("Radarr_movie_{}{suffix}", row.id);
            let summary = format!("{} {label}", row.title);
            calendar.event(&Event {
                uid: &uid,
                confirmed: Some(row.status != "announced"),
                description: row.overview.as_deref(),
                category: row.studio.as_deref(),
                start: day,
                end: Some(day),
                summary: &summary,
                stamp: now,
            });
        }
    }
    Ok((
        [(header::CONTENT_TYPE, "text/calendar; charset=utf-8")],
        calendar.finish(),
    )
        .into_response())
}

/// Radarr's Wanted sort keys (case ignored); anything else is the sort
/// title.
const SORT_KEYS: [&str; 6] = [
    "movieMetadata.digitalRelease",
    "movieMetadata.inCinemas",
    "movieMetadata.physicalRelease",
    "movieMetadata.sortTitle",
    "movieMetadata.year",
    "movies.lastSearchTime",
];

/// Sorts `rows` by Radarr's key, then by id so pages are stable.
fn sort_rows(rows: &mut [MovieRow], key: &str, ascending: bool) {
    rows.sort_by(|a, b| {
        let order = match key {
            "movieMetadata.digitalRelease" => a.digital_release.cmp(&b.digital_release),
            "movieMetadata.inCinemas" => a.in_cinemas.cmp(&b.in_cinemas),
            "movieMetadata.physicalRelease" => a.physical_release.cmp(&b.physical_release),
            "movieMetadata.year" => a.year.cmp(&b.year),
            "movies.lastSearchTime" => a.last_search_time.cmp(&b.last_search_time),
            _ => a.sort_title.cmp(&b.sort_title),
        };
        let order = if ascending { order } else { order.reverse() };
        order.then(a.id.cmp(&b.id))
    });
}

/// A page of `rows` (all of them, before paging) as Radarr's
/// `PagingResource`: ascending by sort title unless asked otherwise.
async fn page(
    api: &ApiState,
    query: &Query,
    mut rows: Vec<MovieRow>,
) -> Result<PagingResource<MovieResource>, ApiError> {
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let key = query
        .text("sortKey")
        .map(str::trim)
        .and_then(|key| SORT_KEYS.iter().find(|name| name.eq_ignore_ascii_case(key)))
        .copied()
        .unwrap_or("movieMetadata.sortTitle");
    let ascending = !query
        .text("sortDirection")
        .is_some_and(|direction| direction.trim().eq_ignore_ascii_case("descending"));
    sort_rows(&mut rows, key, ascending);
    let total = rows.len();
    let skip = usize::try_from(page - 1)
        .unwrap_or_default()
        .saturating_mul(usize::try_from(page_size).unwrap_or(10));
    let shown: Vec<MovieRow> = rows
        .into_iter()
        .skip(skip)
        .take(usize::try_from(page_size).unwrap_or(10))
        .collect();
    Ok(PagingResource {
        page,
        page_size,
        sort_key: Some(key.to_owned()),
        sort_direction: if ascending { "ascending" } else { "descending" }.to_owned(),
        total_records: i32::try_from(total).unwrap_or(i32::MAX),
        records: resources(api, &shown).await?,
    })
}

/// `GET /api/v3/wanted/missing`: movies of a known year without a file,
/// monitored ones unless `monitored=false`.
pub async fn missing(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<MovieResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let monitored = query.bool("monitored", true)?;
    let rows = movies_without_files(&api.pool, monitored).await?;
    Ok(Json(page(&api, &query, rows).await?))
}

/// `GET /api/v3/wanted/cutoff`: movies whose file is below their
/// profile's cutoff, monitored ones unless `monitored=false`.
pub async fn cutoff(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<MovieResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let monitored = query.bool("monitored", true)?;
    let rows = movies_below_cutoff(&api.pool, monitored).await?;
    Ok(Json(page(&api, &query, rows).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_types_by_name_or_number() {
        let query = Query::parse(Some("releaseTypes=DigitalRelease&releaseTypes=2")).unwrap();
        assert_eq!(
            release_types(&query).unwrap(),
            ["digitalRelease", "physicalRelease"]
        );
        let none = Query::parse(None).unwrap();
        assert_eq!(release_types(&none).unwrap(), RELEASE_TYPES);
        let bad = Query::parse(Some("releaseTypes=tv")).unwrap();
        assert!(release_types(&bad).is_err());
    }
}

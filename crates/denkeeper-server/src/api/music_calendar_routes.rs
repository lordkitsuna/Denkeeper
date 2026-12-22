//! Lidarr's calendar (D177): `/api/v1/calendar` (`CalendarController`),
//! `/api/v1/calendar/{id}` and `/feed/v1/calendar/lidarr.ics`
//! (`CalendarFeedController`): albums by release date.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, RawQuery, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, NaiveDate, NaiveTime, TimeDelta, Utc};
use denkeeper_db::music::{self, AlbumSelection, AlbumView};
use serde_json::Value;

use crate::api::album_routes::{album_resource, album_with_artist};
use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::{ArtistContext, Covers, resource as artist_json};
use crate::api::calendar_feed::tag_ids;
use crate::api::calendar_routes::instant;
use crate::api::ical::{Event, Ical, When};
use crate::api::query::Query;

/// Lidarr's calendar name.
const NAME: &str = "Lidarr Music Schedule";

fn today() -> DateTime<Utc> {
    Utc::now().date_naive().and_time(NaiveTime::MIN).and_utc()
}

/// Lidarr's `AlbumsBetweenDates`: a release date (midnight UTC, as Lidarr
/// keeps it) from `start` to `end`, both included; monitored albums of
/// monitored artists unless `unmonitored`. Then those of artists with
/// any of `tags` (all when there are none), by release date.
async fn albums_between(
    api: &ApiState,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    unmonitored: bool,
    tags: &[i32],
) -> Result<Vec<AlbumView>, ApiError> {
    let first: NaiveDate = if start.time() == NaiveTime::MIN {
        start.date_naive()
    } else {
        start.date_naive() + TimeDelta::days(1)
    };
    let albums = music::album_views(
        &api.pool,
        &AlbumSelection {
            released_from: Some(first),
            released_to: Some(end.date_naive()),
            monitored_only: !unmonitored,
            ..AlbumSelection::default()
        },
    )
    .await?;
    if tags.is_empty() {
        return Ok(albums);
    }
    let tagged: Vec<i32> = music::artist_briefs(&api.pool)
        .await?
        .into_iter()
        .filter(|artist| artist.tags.iter().any(|tag| tags.contains(tag)))
        .map(|artist| artist.id)
        .collect();
    Ok(albums
        .into_iter()
        .filter(|album| tagged.contains(&album.artist_id))
        .collect())
}

/// `GET /api/v1/calendar`: from today to two days on by default, by
/// release date, with each album's artist when `includeArtist`. `tags`
/// by id or label.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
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
    let include_artist = query.bool("includeArtist", false)?;
    let tags = tag_ids(&api, query.text("tags").unwrap_or_default()).await?;
    let albums = albums_between(&api, start, end, unmonitored, &tags).await?;
    let covers = Covers::of(&api);
    let mut resources: Vec<Value> = albums
        .iter()
        .map(|album| album_resource(album, true, &covers))
        .collect();
    if include_artist && !albums.is_empty() {
        let mut shown: Vec<i32> = albums.iter().map(|album| album.artist_id).collect();
        shown.sort_unstable();
        shown.dedup();
        let context = ArtistContext::load_for(&api, &shown).await?;
        let artists: HashMap<i32, Value> = music::artist_views_of(&api.pool, &shown)
            .await?
            .iter()
            .map(|artist| (artist.id, artist_json(artist, &context)))
            .collect();
        for (resource, album) in resources.iter_mut().zip(&albums) {
            if let Some(artist) = artists.get(&album.artist_id) {
                resource["artist"] = artist.clone();
            }
        }
    }
    Ok(Json(resources))
}

/// `GET /api/v1/calendar/{id}`: the album with its artist.
pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(album_with_artist(&api, id).await?))
}

/// `GET /feed/v1/calendar/lidarr.ics`: a week back and four weeks on by
/// default, an all-day event per album on its release date, named
/// `{artist} - {album}`. Lidarr sets no status (its line is commented
/// out) and the album's overview and genres, which Denkeeper doesn't
/// keep. Behind the API key as the rest of the API.
pub async fn feed(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let past_days = query.int("pastDays")?.unwrap_or(7);
    let future_days = query.int("futureDays")?.unwrap_or(28);
    let unmonitored = query.bool("unmonitored", false)?;
    let tags = tag_ids(&api, query.text("tags").unwrap_or_default()).await?;
    let start = today() - TimeDelta::days(i64::from(past_days));
    let end = today() + TimeDelta::days(i64::from(future_days));
    let albums = albums_between(&api, start, end, unmonitored, &tags).await?;
    let names: HashMap<i32, String> = music::artist_briefs(&api.pool)
        .await?
        .into_iter()
        .map(|artist| (artist.id, artist.name))
        .collect();
    let now = Utc::now();
    let mut calendar = Ical::with_product("-//lidarr.audio//Lidarr//EN", NAME);
    for album in &albums {
        let Some(date) = album.release_date else {
            continue;
        };
        let day = When::Day(date);
        let uid = format!("Lidarr_album_{}", album.id);
        let artist = names.get(&album.artist_id).map_or("", String::as_str);
        let summary = format!("{artist} - {}", album.title);
        calendar.event(&Event {
            uid: &uid,
            confirmed: None,
            description: None,
            category: None,
            start: day,
            end: Some(day),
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

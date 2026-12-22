//! Lidarr's `GET /api/v1/parse` (`Lidarr.Api.V1/Parse/ParseController`;
//! D177): parses a release title, maps it to a library artist and its
//! albums as release decisions do, and scores its custom formats by the
//! artist's profile.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{RawQuery, State};
use chrono::Utc;
use denkeeper_db::music::{self, AlbumSelection};
use denkeeper_db::profiles;
use denkeeper_matching::find_music;
use denkeeper_parser::music_title_parser::{ParsedAlbumInfo, parse_album_title};
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::{FormatInput, matching_formats};
use serde_json::{Value, json};

use crate::api::album_routes::album_resource;
use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::{Covers, artist_resource};
use crate::api::music_release_routes::quality_json;
use crate::api::query::Query;
use crate::music_search::music_decision::MusicContext;
use crate::music_search::music_release_search::{
    Mapped, Searched, load_artist, map, music_decision_settings,
};
use crate::search::release_specs::Mode;

/// Lidarr's `ParsedAlbumInfo` as its API writes it (nulls left out; its
/// `ArtistTitleInfo` holds the artist's name and a year of 0).
fn parsed_json(parsed: &ParsedAlbumInfo) -> Value {
    let mut value = json!({
        "releaseTitle": parsed.release_title,
        "albumTitle": parsed.album_title,
        "artistName": parsed.artist_name,
        "artistTitleInfo": {"title": parsed.artist_name, "year": 0},
        "quality": quality_json(&parsed.quality),
        "releaseDate": parsed.release_date,
        "discography": parsed.discography,
        "discographyStart": parsed.discography_start,
        "discographyEnd": parsed.discography_end,
        "releaseVersion": parsed.release_version,
    });
    if let Some(group) = &parsed.release_group {
        value["releaseGroup"] = json!(group);
    }
    value
}

/// Lidarr's `Parse`: a blank title answers with nothing (`null`), one
/// that doesn't parse with the title alone. Otherwise the parsed title,
/// the artist and albums it maps to (none, as Lidarr's `Map` leaves
/// them, when no artist fits; several artists of the name, where
/// Lidarr fails, count as none), the custom formats (`{id, name}`, size
/// 0) and their score by the artist's profile, 0 without an artist.
pub async fn parse(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let Some(title) = query.text("title").filter(|title| !title.trim().is_empty()) else {
        return Ok(Json(Value::Null));
    };
    let Some(first) = parse_album_title(title) else {
        return Ok(Json(json!({"id": 0, "title": title})));
    };
    let identities = music::music_artist_identities(&api.pool).await?;
    let mut loaded = HashMap::new();
    if let Ok(Some(artist)) =
        find_music::find_artist_by_name(&identities, &first.artist_name).map(|found| {
            found.or_else(|| {
                find_music::find_artist_by_name_inexact(&identities, &first.artist_name)
            })
        })
        && let Some(found) = load_artist(&api.pool, artist.id).await?
    {
        loaded.insert(artist.id, found);
    }
    let context = MusicContext {
        mode: Mode::Rss,
        searched: None,
        settings: music_decision_settings(&api.pool).await?,
        now: Utc::now(),
    };
    let searched = Searched::of(None, &context);
    let (parsed, found) = match map(&identities, &loaded, &searched, title) {
        Mapped::Artist(parsed, artist_id, album_ids) => (parsed, Some((artist_id, album_ids))),
        Mapped::NoArtist(parsed) => (parsed, None),
        Mapped::Unparsed | Mapped::Ambiguous => (first, None),
    };
    let mut value = json!({
        "id": 0,
        "title": title,
        "parsedAlbumInfo": parsed_json(&parsed),
        "albums": [],
    });
    let judged = found
        .as_ref()
        .and_then(|(artist_id, _)| loaded.get(artist_id));
    let (formats, score) = match judged {
        Some(artist) => {
            artist
                .judge
                .formats_for(&parsed.release_title, parsed.release_group.as_deref(), 0, 0)
        }
        None => {
            let all = profiles::formats_in(&api.pool, Library::Music).await?;
            let input = FormatInput {
                release_title: Some(&parsed.release_title),
                release_group: parsed.release_group.as_deref(),
                ..FormatInput::default()
            };
            let formats = matching_formats(&all, &input)
                .into_iter()
                .map(|format| (format.id, format.name.clone()))
                .collect();
            (formats, 0)
        }
    };
    value["customFormats"] = formats
        .iter()
        .map(|(id, name)| json!({"id": id, "name": name}))
        .collect();
    value["customFormatScore"] = json!(score);
    if let Some((artist_id, album_ids)) = found {
        value["artist"] = artist_resource(&api, artist_id).await?;
        if !album_ids.is_empty() {
            let covers = Covers::of(&api);
            let albums = music::album_views(
                &api.pool,
                &AlbumSelection {
                    album_ids: Some(album_ids),
                    ..AlbumSelection::default()
                },
            )
            .await?;
            value["albums"] = albums
                .iter()
                .map(|album| album_resource(album, false, &covers))
                .collect();
        }
    }
    Ok(Json(value))
}

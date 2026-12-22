//! Lidarr's `/api/v1/manualimport` (its `ManualImportController`;
//! D177): the files a folder, a file or a download offers for import,
//! and the user's matches decided again. Ported from Lidarr's
//! `ManualImportController` and `ManualImportResource` (GPLv3,
//! Copyright Team Lidarr).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::Path;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_db::music::{self, AlbumSelection, TrackSelection};
use denkeeper_matching::iso_countries::find_iso_country;
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_quality_parser::MusicQualityModel;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::album_routes::{album_resource, track_resource, without_nulls};
use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::{ArtistContext, Covers, resource as artist_json};
use crate::api::music_release_routes::quality_json;
use crate::api::query::Query;
use crate::api::series_edit::read_body;
use crate::api::system_routes::time_span;
use crate::api::track_file_routes::quality_weight;
use crate::music_import::music_manual_import::{
    MusicManualItem, MusicManualListing, MusicManualUpdate, music_manual_items,
    update_music_manual_items,
};
use crate::upstream_hash::hash_int31;

/// `GET /api/v1/manualimport`: Lidarr's `GetMediaFiles`, existing files
/// filtered and replaced unless told otherwise.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let listing = MusicManualListing {
        folder: query.text("folder").map(str::to_owned),
        download_id: query.text("downloadId").map(str::to_owned),
        artist_id: query.int("artistId")?,
        filter_existing_files: query.bool("filterExistingFiles", true)?,
        replace_existing_files: query.bool("replaceExistingFiles", true)?,
    };
    let items = music_manual_items(&api.pool, &listing).await?;
    Ok(Json(resources(&api, &items).await?))
}

/// One of the user's items (Lidarr's `ManualImportUpdateResource`).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct UpdateRequest {
    path: String,
    artist_id: Option<i32>,
    album_id: Option<i32>,
    album_release_id: Option<i32>,
    quality: Option<QualityRequest>,
    release_group: Option<String>,
    indexer_flags: i32,
    download_id: Option<String>,
    additional_file: bool,
    replace_existing_files: bool,
    disable_release_switching: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct QualityRequest {
    quality: QualityId,
    revision: RevisionRequest,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct QualityId {
    id: i32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RevisionRequest {
    version: i32,
    real: i32,
    is_repack: bool,
}

impl Default for RevisionRequest {
    fn default() -> Self {
        Self {
            version: 1,
            real: 0,
            is_repack: false,
        }
    }
}

/// `POST /api/v1/manualimport`: 202 with the items decided again.
pub async fn update(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let requests: Vec<UpdateRequest> = read_body(&headers, &body, "manual import items")?;
    let updates: Vec<MusicManualUpdate> = requests
        .into_iter()
        .map(|request| MusicManualUpdate {
            path: request.path,
            artist_id: request.artist_id.filter(|id| *id > 0),
            album_id: request.album_id.filter(|id| *id > 0),
            release_id: request.album_release_id.filter(|id| *id > 0),
            quality: request.quality.map(|quality| {
                let mut model = MusicQualityModel {
                    quality: MusicQuality::find_by_id(quality.quality.id)
                        .unwrap_or(MusicQuality::UNKNOWN),
                    ..MusicQualityModel::default()
                };
                model.revision.version = quality.revision.version;
                model.revision.real = quality.revision.real;
                model.revision.is_repack = quality.revision.is_repack;
                model
            }),
            release_group: request.release_group,
            indexer_flags: request.indexer_flags,
            download_id: request.download_id,
            additional_file: request.additional_file,
            replace_existing_files: request.replace_existing_files,
            disable_release_switching: request.disable_release_switching,
        })
        .collect();
    let items = update_music_manual_items(&api.pool, &updates).await?;
    Ok((StatusCode::ACCEPTED, Json(resources(&api, &items).await?)).into_response())
}

/// The items as Lidarr's `ManualImportResource`s, artists and albums
/// loaded once each.
async fn resources(api: &ApiState, items: &[MusicManualItem]) -> Result<Vec<Value>, ApiError> {
    let context = ArtistContext::load(api).await?;
    let covers = Covers::of(api);
    let mut artists: HashMap<i32, Option<Value>> = HashMap::new();
    let mut albums: HashMap<i32, Option<Value>> = HashMap::new();
    let mut resources = Vec::new();
    for item in items {
        let artist = match item.artist_id {
            Some(id) => match artists.entry(id) {
                Entry::Occupied(entry) => entry.get().clone(),
                Entry::Vacant(entry) => {
                    let found = music::artist_views(&api.pool, Some(id))
                        .await?
                        .first()
                        .map(|artist| artist_json(artist, &context));
                    entry.insert(found).clone()
                }
            },
            None => None,
        };
        let album = match item.album_id {
            Some(id) => match albums.entry(id) {
                Entry::Occupied(entry) => entry.get().clone(),
                Entry::Vacant(entry) => {
                    let found = music::album_views(
                        &api.pool,
                        &AlbumSelection {
                            album_ids: Some(vec![id]),
                            ..AlbumSelection::default()
                        },
                    )
                    .await?
                    .first()
                    .map(|album| album_resource(album, false, &covers));
                    entry.insert(found).clone()
                }
            },
            None => None,
        };
        let tracks = if item.track_ids.is_empty() {
            Vec::new()
        } else {
            music::track_views(&api.pool, &TrackSelection::Ids(item.track_ids.clone()))
                .await?
                .iter()
                .map(track_resource)
                .collect()
        };
        resources.push(resource(item, artist, album, tracks));
    }
    Ok(resources)
}

/// Lidarr's `ToResource` with `AddQualityWeight`; nulls left out as its
/// JSON writer does.
fn resource(
    item: &MusicManualItem,
    artist: Option<Value>,
    album: Option<Value>,
    tracks: Vec<Value>,
) -> Value {
    let name = Path::new(&item.path)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned());
    without_nulls(json!({
        "id": hash_int31(&item.path),
        "path": item.path,
        "name": name,
        "size": item.size,
        "artist": artist,
        "album": album,
        "albumReleaseId": item.release_id.unwrap_or(0),
        "tracks": tracks,
        "quality": quality_json(&item.quality),
        "releaseGroup": item.release_group,
        "qualityWeight": quality_weight(&item.quality),
        "downloadId": item.download_id,
        "indexerFlags": item.indexer_flags,
        "rejections": item
            .rejections
            .iter()
            .map(|reason| json!({"reason": reason, "type": "permanent"}))
            .collect::<Vec<_>>(),
        "audioTags": item.tags.as_ref().map(|(info, media)| audio_tags(info, media, &item.quality)),
        "additionalFile": item.additional_file,
        "replaceExistingFiles": item.replace_existing_files,
        "disableReleaseSwitching": item.disable_release_switching,
    }))
}

/// Lidarr's `ParsedTrackInfo` as `AudioTag` fills it.
fn audio_tags(
    info: &denkeeper_matching::music_distance::FileTrackInfo,
    media: &crate::music_import::audio_tag::MediaInfo,
    quality: &MusicQualityModel,
) -> Value {
    let country = info
        .country
        .as_deref()
        .and_then(find_iso_country)
        .map(|country| json!({"twoLetterCode": country.two_letter_code, "name": country.name}));
    let duration = std::time::Duration::try_from_secs_f64(info.duration.max(0.0))
        .ok()
        .and_then(|duration| chrono::TimeDelta::from_std(duration).ok())
        .unwrap_or_default();
    without_nulls(json!({
        "title": info.title,
        "cleanTitle": info.clean_title,
        "artistTitle": info.artist_title,
        "albumTitle": info.album_title,
        "artistTitleInfo": without_nulls(json!({"title": info.artist_title, "year": info.year})),
        "albumMBId": info.album_mb_id,
        "releaseMBId": info.release_mb_id,
        "recordingMBId": info.recording_mb_id,
        "discNumber": info.disc_number,
        "discCount": info.disc_count,
        "country": country,
        "year": info.year,
        "label": info.label,
        "disambiguation": info.disambiguation,
        "duration": time_span(duration),
        "quality": quality_json(quality),
        "mediaInfo": media.to_json(),
        "trackNumbers": info.track_numbers,
    }))
}

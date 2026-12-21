//! Lidarr's `/api/v1/trackfile` (its `TrackFileController`; D177): list,
//! get (with the file's tags read), edit and delete track files, one or
//! in bulk. Deleting a file removes it from disk
//! (`music_import::track_file_deletion`).

use std::path::PathBuf;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::time_span;
use denkeeper_db::music::{self, TrackFileEdit, TrackFileRow, TrackFileSelection};
use denkeeper_matching::iso_countries::find_iso_country;
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_quality_parser::{Codec, MusicQualityModel, parse_codec};
use denkeeper_parser::music_title_parser::clean_track_title;
use denkeeper_profiles::music_profiles::music_default_definitions;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::album_routes::without_nulls;
use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::timestamp;
use crate::api::music_history_routes::RecordedArtists;
use crate::api::music_release_routes::quality_json;
use crate::api::query::Query;
use crate::api::series_edit::read_body;
use crate::music_import::audio_tag::{AudioTag, read_audio_tag};
use crate::music_import::track_file_deletion::{DeleteTrackFileError, delete_track_files};
use crate::music_search::music_release_search::stored_music_quality;

impl From<DeleteTrackFileError> for ApiError {
    fn from(error: DeleteTrackFileError) -> Self {
        match error {
            DeleteTrackFileError::RootFolder(message) => Self::Conflict(message),
            DeleteTrackFileError::Disk => Self::Internal(error.to_string()),
            DeleteTrackFileError::Database(error) => error.into(),
            DeleteTrackFileError::Task(error) => Self::Internal(error.to_string()),
        }
    }
}

fn file_quality(file: &TrackFileRow) -> MusicQualityModel {
    stored_music_quality(
        file.quality_id,
        file.revision_version,
        file.revision_real,
        file.revision_is_repack,
    )
}

/// Lidarr's resource `QualityWeight`: the quality's default weight, ten a
/// real revision, one a version.
fn quality_weight(quality: &MusicQualityModel) -> i32 {
    let weight = music_default_definitions()
        .iter()
        .find(|definition| definition.quality == quality.quality)
        .map_or(0, |definition| definition.weight);
    weight + quality.revision.real * 10 + quality.revision.version
}

/// Lidarr's `MediaInfoFormatter.CodecNames` over `ParseCodec`.
fn codec_name(format: &str) -> &'static str {
    match parse_codec(format) {
        Codec::Mp1 => "MP1",
        Codec::Mp2 => "MP2",
        Codec::Aac => "AAC",
        Codec::Alac => "ALAC",
        Codec::Ape => "APE",
        Codec::Flac => "FLAC",
        Codec::Mp3Cbr | Codec::Mp3Vbr => "MP3",
        Codec::Ogg => "OGG",
        Codec::Opus => "OPUS",
        Codec::Wav => "PCM",
        Codec::WavPack => "WavPack",
        Codec::Wma => "WMA",
        Codec::Unknown => "Unknown",
    }
}

/// Lidarr's `MediaInfoResource` of a stored `MediaInfoModel`; `None` when
/// none was stored.
fn media_info_resource(media: &Value) -> Option<Value> {
    if media.as_object().is_none_or(serde_json::Map::is_empty) {
        return None;
    }
    let number = |key: &str| media[key].as_i64().unwrap_or(0);
    let bits = number("audioBits");
    let rate = format!("{:.1}", number("audioSampleRate") as f64 / 1000.0);
    Some(json!({
        "id": 0,
        "audioChannels": number("audioChannels"),
        "audioBitRate": format!("{} kbps", number("audioBitrate")),
        "audioCodec": codec_name(media["audioFormat"].as_str().unwrap_or_default()),
        "audioBits": if bits == 0 { String::new() } else { format!("{bits}bit") },
        // .NET's `0.#`.
        "audioSampleRate": format!("{}kHz", rate.strip_suffix(".0").unwrap_or(&rate)),
    }))
}

/// Lidarr's `TrackFileResourceMapper.ToResource`: with the artist's
/// formats and cutoff for a file of a library artist's album, the bare
/// mapping (artist 0, no formats) for an unmapped one.
fn file_resource(artists: &RecordedArtists, file: &TrackFileRow) -> Value {
    let quality = file_quality(file);
    let mut resource = without_nulls(json!({
        "id": file.id,
        "artistId": 0,
        "albumId": file.album_id.unwrap_or(0),
        "path": file.path,
        "size": file.size,
        "dateAdded": timestamp(file.date_added),
        "sceneName": file.scene_name,
        "releaseGroup": file.release_group,
        "quality": quality_json(&quality),
        "qualityWeight": quality_weight(&quality),
        "customFormatScore": 0,
        "indexerFlags": 0,
        "mediaInfo": media_info_resource(&file.media_info),
        "qualityCutoffNotMet": false,
    }));
    let artist = file
        .album_id
        .and(file.artist_id)
        .filter(|id| artists.knows(*id));
    if let Some(artist_id) = artist {
        let (formats, score, cutoff_not_met) = artists.track_file_formats(artist_id, file);
        resource["artistId"] = json!(artist_id);
        resource["customFormats"] = json!(formats);
        resource["customFormatScore"] = json!(score);
        resource["indexerFlags"] = json!(file.indexer_flags);
        resource["qualityCutoffNotMet"] = json!(cutoff_not_met);
    }
    resource
}

async fn file_resources(api: &ApiState, files: &[TrackFileRow]) -> Result<Vec<Value>, ApiError> {
    let ids: Vec<i32> = files.iter().filter_map(|file| file.artist_id).collect();
    let artists = RecordedArtists::load(api, &ids).await?;
    Ok(files
        .iter()
        .map(|file| file_resource(&artists, file))
        .collect())
}

/// Lidarr's `ParsedTrackInfo` of a file's tags (its `implicit operator`):
/// for an unreadable file only the quality (from the path) and media.
fn audio_tags_resource(tag: &AudioTag) -> Value {
    let quality = quality_json(&tag.quality);
    let media = tag.media_info.to_json();
    if !tag.is_valid {
        return json!({
            "discNumber": 0,
            "discCount": 0,
            "year": 0,
            "duration": "00:00:00",
            "quality": quality,
            "mediaInfo": media,
            "trackNumbers": [],
        });
    }
    let artist = tag
        .album_artists
        .first()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| tag.performers.first());
    let country = tag
        .musicbrainz_release_country
        .as_deref()
        .and_then(find_iso_country)
        .map(|country| json!({"twoLetterCode": country.two_letter_code, "name": country.name}));
    without_nulls(json!({
        "title": tag.title,
        "cleanTitle": tag.title.as_deref().map(clean_track_title),
        "artistTitle": artist,
        "albumTitle": tag.album,
        "artistTitleInfo": without_nulls(json!({"title": artist, "year": tag.year})),
        "artistMBId": tag.musicbrainz_release_artist_id,
        "albumMBId": tag.musicbrainz_release_group_id,
        "releaseMBId": tag.musicbrainz_release_id,
        // Picard's mapping: the recording id is in this field.
        "recordingMBId": tag.musicbrainz_recording_id,
        "trackMBId": tag.musicbrainz_track_id,
        "discNumber": tag.disc,
        "discCount": tag.disc_count,
        "country": country,
        "year": tag.year,
        "label": tag.publisher,
        "disambiguation": tag.musicbrainz_album_comment,
        "duration": time_span(Duration::from_secs_f64(tag.duration.max(0.0))),
        "quality": quality,
        "mediaInfo": media,
        "trackNumbers": [tag.track],
    }))
}

/// `GET /api/v1/trackfile`: unmapped files with `unmapped=true`, else an
/// artist's (`artistId` without `albumId`), the albums' in the order
/// asked, or those with `trackFileIds`; 400 with none of them, 404 for an
/// unknown artist or album.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let artist_id = query.int("artistId")?;
    let ids = query.ints("trackFileIds")?;
    let album_ids = query.ints("albumId")?;
    let unmapped = match query.text("unmapped") {
        Some(_) => Some(query.bool("unmapped", false)?),
        None => None,
    };
    if artist_id.is_none() && ids.is_empty() && album_ids.is_empty() && unmapped.is_none() {
        return Err(ApiError::BadRequest(
            "artistId, albumId, trackFileIds or unmapped must be provided".to_owned(),
        ));
    }
    let files = if unmapped == Some(true) {
        music::track_files(&api.pool, &TrackFileSelection::Unmapped).await?
    } else if let Some(artist_id) = artist_id.filter(|_| album_ids.is_empty()) {
        if music::artist_views(&api.pool, Some(artist_id))
            .await?
            .is_empty()
        {
            return Err(ApiError::NotFound);
        }
        music::track_files(&api.pool, &TrackFileSelection::Artist(artist_id)).await?
    } else if !album_ids.is_empty() {
        let mut files = Vec::new();
        for album_id in album_ids {
            if music::album_artist(&api.pool, album_id).await?.is_none() {
                return Err(ApiError::NotFound);
            }
            files.extend(
                music::track_files(&api.pool, &TrackFileSelection::Albums(vec![album_id])).await?,
            );
        }
        files
    } else {
        music::track_files(&api.pool, &TrackFileSelection::Ids(ids)).await?
    };
    Ok(Json(file_resources(&api, &files).await?))
}

async fn one(api: &ApiState, id: i32) -> Result<TrackFileRow, ApiError> {
    music::track_files(&api.pool, &TrackFileSelection::Ids(vec![id]))
        .await?
        .pop()
        .ok_or(ApiError::NotFound)
}

/// The file's resource with `audioTags`, its tags read from disk now.
async fn resource_with_tags(api: &ApiState, id: i32) -> Result<Value, ApiError> {
    let file = one(api, id).await?;
    let mut resource = file_resources(api, std::slice::from_ref(&file))
        .await?
        .pop()
        .ok_or(ApiError::NotFound)?;
    let path = PathBuf::from(&file.path);
    let tag = tokio::task::spawn_blocking(move || read_audio_tag(&path))
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    resource["audioTags"] = audio_tags_resource(&tag);
    Ok(resource)
}

/// `GET /api/v1/trackfile/{id}`: 404 for an unknown file.
pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(resource_with_tags(&api, id).await?))
}

/// What the edits read of a `TrackFileResource` or
/// `TrackFileListResource`. A scene name is never taken: Lidarr's
/// `SceneChecker` wants a release group its track parser never sets.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct TrackFileRequest {
    track_file_ids: Vec<i32>,
    quality: Option<Value>,
    release_group: Option<String>,
}

impl TrackFileRequest {
    fn edit(&self) -> Result<TrackFileEdit, ApiError> {
        Ok(TrackFileEdit {
            quality: self
                .quality
                .as_ref()
                .filter(|quality| !quality.is_null())
                .map(quality_of)
                .transpose()?,
            scene_name: None,
            release_group: self.release_group.clone(),
        })
    }
}

/// A quality body (`{quality: {id}, revision: {...}}`) as a known Lidarr
/// quality id and revision.
fn quality_of(value: &Value) -> Result<(i32, i16, i16, bool), ApiError> {
    let id = value["quality"]["id"]
        .as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .filter(|id| MusicQuality::find_by_id(*id).is_some())
        .ok_or_else(|| ApiError::BadRequest(format!("Invalid quality: {value}")))?;
    let revision = &value["revision"];
    let small = |field: &str, default: i16| {
        revision[field]
            .as_i64()
            .and_then(|number| i16::try_from(number).ok())
            .unwrap_or(default)
    };
    Ok((
        id,
        small("version", 1),
        small("real", 0),
        revision["isRepack"].as_bool().unwrap_or(false),
    ))
}

/// `PUT /api/v1/trackfile/{id}`: the quality and release group; 202 with
/// the file.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: TrackFileRequest = read_body(&headers, &body, "track file")?;
    if music::update_track_files(&api.pool, &[id], &request.edit()?).await? == 0 {
        return Err(ApiError::NotFound);
    }
    let resource = resource_with_tags(&api, id).await?;
    Ok((StatusCode::ACCEPTED, Json(resource)).into_response())
}

/// `PUT /api/v1/trackfile/editor`: the same changes to every file named;
/// 202 with them.
pub async fn editor(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: TrackFileRequest = read_body(&headers, &body, "track files")?;
    music::update_track_files(&api.pool, &request.track_file_ids, &request.edit()?).await?;
    let files = music::track_files(
        &api.pool,
        &TrackFileSelection::Ids(request.track_file_ids.clone()),
    )
    .await?;
    let resources = file_resources(&api, &files).await?;
    Ok((StatusCode::ACCEPTED, Json(resources)).into_response())
}

/// `DELETE /api/v1/trackfile/{id}`: 200; 404 for an unknown file, 409
/// when the artist's root folder is missing or empty.
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    let file = one(&api, id).await?;
    delete_track_files(&api.pool, &[file]).await?;
    Ok(StatusCode::OK)
}

/// `DELETE /api/v1/trackfile/bulk`: 200 with `{}`; unknown ids skipped.
pub async fn delete_bulk(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: TrackFileRequest = read_body(&headers, &body, "track files")?;
    let files =
        music::track_files(&api.pool, &TrackFileSelection::Ids(request.track_file_ids)).await?;
    delete_track_files(&api.pool, &files).await?;
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_info_reads_as_lidarr_formats_it() {
        let media = json!({
            "audioFormat": "MPEG Version 1 Audio, Layer 3 VBR",
            "audioBitrate": 245,
            "audioChannels": 2,
            "audioBits": 0,
            "audioSampleRate": 44100,
        });
        let resource = media_info_resource(&media).unwrap();
        assert_eq!(resource["audioCodec"], "MP3");
        assert_eq!(resource["audioBitRate"], "245 kbps");
        assert_eq!(resource["audioBits"], "");
        assert_eq!(resource["audioSampleRate"], "44.1kHz");
        let flac = json!({"audioFormat": "Flac Audio", "audioBits": 24, "audioSampleRate": 48000});
        let resource = media_info_resource(&flac).unwrap();
        assert_eq!(resource["audioCodec"], "FLAC");
        assert_eq!(resource["audioBits"], "24bit");
        assert_eq!(resource["audioSampleRate"], "48kHz");
        assert!(media_info_resource(&json!({})).is_none());
    }

    #[test]
    fn quality_weight_is_the_default_weight_and_revision() {
        let mut quality = MusicQualityModel {
            quality: MusicQuality::FLAC,
            ..MusicQualityModel::default()
        };
        quality.revision.version = 2;
        quality.revision.real = 1;
        assert_eq!(quality_weight(&quality), 22 + 10 + 2);
    }
}

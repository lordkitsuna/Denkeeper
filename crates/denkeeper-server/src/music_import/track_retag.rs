//! Lidarr's `AudioTagService` (D177): the tags a track file of the
//! library should carry (`GetTrackMetadata`), written by the "write
//! audio tags" setting after imports and refreshes (`WriteTags`,
//! `SyncTags`), with a `trackFileRetagged` history row per track.
//! Ported from Lidarr (GPLv3, Copyright Team Lidarr).

use std::path::PathBuf;

use chrono::{DateTime, Datelike, Utc};
use denkeeper_db::client_settings;
use denkeeper_db::music::{self, NewMusicHistory, TrackFileRow, TrackFileSelection, TrackTagFacts};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_matching::iso_countries::find_iso_country;
use serde_json::{Map, Value, json};

use super::audio_tag::{AudioTag, read_audio_tag};
use super::audio_tag_write::{TagChange, remove_all_tags, tag_diff, write_audio_tag};

/// Lidarr's `WriteAudioTagsType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WriteAudioTags {
    No,
    NewFiles,
    AllFiles,
    Sync,
}

/// Lidarr's tag settings (`/api/v1/config/metadataprovider`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagSettings {
    pub write: WriteAudioTags,
    /// Every tag removed before writing.
    pub scrub: bool,
    /// The album's cover embedded; Lidarr's default is on.
    pub embed_cover: bool,
}

/// The stored tag settings over Lidarr's defaults (no writing, no
/// scrubbing, covers embedded).
///
/// # Errors
/// The database's.
pub async fn tag_settings(pool: &PgPool) -> Result<TagSettings, sqlx::Error> {
    let stored = client_settings::media_management_settings(pool).await?;
    Ok(TagSettings {
        write: match stored.get("writeAudioTags").and_then(Value::as_str) {
            Some("newFiles") => WriteAudioTags::NewFiles,
            Some("allFiles") => WriteAudioTags::AllFiles,
            Some("sync") => WriteAudioTags::Sync,
            _ => WriteAudioTags::No,
        },
        scrub: stored
            .get("scrubAudioTags")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        embed_cover: stored
            .get("embedCoverArt")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    })
}

/// Lidarr's `GetTrackMetadata` for a file holding `track`: the tag
/// without its cover.
#[must_use]
pub fn track_metadata(track: &TrackTagFacts) -> AudioTag {
    let medium_format = track
        .release_media
        .as_array()
        .into_iter()
        .flatten()
        .find(|medium| medium["mediumNumber"].as_i64() == Some(i64::from(track.medium_number)))
        .and_then(|medium| medium["mediumFormat"].as_str())
        .map(str::to_owned);
    let disc_count = track.release_media.as_array().map_or(0, Vec::len);
    let year = track
        .album_release_date
        .and_then(|date| u32::try_from(date.year()).ok())
        .unwrap_or(0);
    let some = |text: &str| Some(text.to_owned());
    AudioTag {
        title: some(&track.title),
        performers: vec![track.track_artist.clone()],
        album_artists: vec![track.album_artist.clone()],
        track: u32::try_from(track.absolute_track_number).unwrap_or(0),
        track_count: u32::try_from(track.medium_track_count).unwrap_or(0),
        album: some(&track.album_title),
        disc: u32::try_from(track.medium_number).unwrap_or(0),
        disc_count: u32::try_from(disc_count).unwrap_or(0),
        media: medium_format,
        date: track.release_date,
        year,
        original_release_date: track.album_release_date,
        original_year: year,
        publisher: track.release_labels.first().cloned(),
        // Lidarr's albums' genres, else the track artist's; albums
        // carry none here.
        genres: track.track_artist_genres.clone(),
        musicbrainz_release_country: track
            .release_countries
            .first()
            .and_then(|country| find_iso_country(country))
            .map(|country| country.two_letter_code.to_owned()),
        musicbrainz_release_status: some(&track.release_status.to_lowercase()),
        musicbrainz_release_type: some(&track.album_type.to_lowercase()),
        musicbrainz_release_id: some(&track.foreign_release_id),
        musicbrainz_artist_id: some(&track.track_artist_foreign_id),
        musicbrainz_release_artist_id: some(&track.album_artist_foreign_id),
        musicbrainz_release_group_id: some(&track.foreign_album_id),
        musicbrainz_track_id: some(&track.foreign_track_id),
        musicbrainz_recording_id: some(&track.foreign_recording_id),
        musicbrainz_album_comment: some(&track.album_disambiguation),
        is_valid: true,
        ..AudioTag::default()
    }
}

/// The album's kept cover, when there is one.
fn cover_file(track: &TrackTagFacts) -> Option<PathBuf> {
    let root = crate::music_covers::album_root(&crate::media_cover::root_folder());
    crate::music_covers::kept_images(&root, track.album_id, &track.album_images)
        .into_iter()
        .find(|(kind, _)| kind == "cover")
        .map(|(_, path)| path)
}

/// What a rewrite changed on disk.
struct Rewritten {
    changes: Vec<TagChange>,
    size: i64,
    modified: DateTime<Utc>,
}

/// Reads the file's tags, compares, and writes `new` when they differ
/// (scrubbing first when asked). Blocking.
fn rewrite_file(
    path: &std::path::Path,
    mut new: AudioTag,
    cover: Option<PathBuf>,
    scrub: bool,
) -> Option<Rewritten> {
    let old = read_audio_tag(path);
    let cover = cover.and_then(|cover| std::fs::read(cover).ok());
    match &cover {
        Some(bytes) => new.image_size = bytes.len() as u64,
        // Lidarr keeps the file's picture when there is none to embed.
        None if !scrub => new.image_size = old.image_size,
        None => {}
    }
    let changes = tag_diff(&old, &new);
    if changes.is_empty() {
        tracing::debug!(path = %path.display(), "no tag changes");
        return None;
    }
    if scrub && let Err(error) = remove_all_tags(path) {
        tracing::warn!(path = %path.display(), %error, "tag removal failed");
    }
    if let Err(error) = write_audio_tag(path, &new, cover.as_deref()) {
        tracing::warn!(path = %path.display(), %error, "tag writing failed");
        return None;
    }
    let metadata = std::fs::metadata(path).ok()?;
    Some(Rewritten {
        changes,
        size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
        modified: metadata
            .modified()
            .map_or_else(|_| Utc::now(), DateTime::from),
    })
}

/// Lidarr's `WriteTags`: `file`'s tags from the library, by the setting
/// (a new download's under "new files", any under "all files" or
/// "sync"; any when `force`d). A file holding several tracks is left
/// alone. Writes the new size and a `trackFileRetagged` history row per
/// track; returns the changes made.
///
/// # Errors
/// The database's.
pub async fn write_tags(
    pool: &PgPool,
    file: &TrackFileRow,
    new_download: bool,
    force: bool,
    settings: TagSettings,
) -> Result<Vec<TagChange>, sqlx::Error> {
    if !force
        && (settings.write == WriteAudioTags::No
            || (settings.write == WriteAudioTags::NewFiles && !new_download))
    {
        return Ok(Vec::new());
    }
    let tracks = music::track_tag_facts(pool, file.id).await?;
    let [track] = tracks.as_slice() else {
        if tracks.is_empty() {
            tracing::warn!(path = %file.path, "tags not written: track information is missing");
        } else {
            tracing::debug!(path = %file.path, "linked to several tracks: tags not written");
        }
        return Ok(Vec::new());
    };
    let new = track_metadata(track);
    let path = PathBuf::from(&file.path);
    let cover = settings.embed_cover.then(|| track.clone());
    let scrub = settings.scrub;
    let rewritten = tokio::task::spawn_blocking(move || {
        let cover = cover.as_ref().and_then(cover_file);
        rewrite_file(&path, new, cover, scrub)
    })
    .await
    .ok()
    .flatten();
    let Some(rewritten) = rewritten else {
        return Ok(Vec::new());
    };
    record(pool, file, &rewritten, scrub).await?;
    Ok(rewritten.changes)
}

/// The new size and Lidarr's `trackFileRetagged` history, one
/// transaction.
async fn record(
    pool: &PgPool,
    file: &TrackFileRow,
    rewritten: &Rewritten,
    scrubbed: bool,
) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    music::set_track_file_size(
        &mut transaction,
        file.id,
        rewritten.size,
        rewritten.modified,
    )
    .await?;
    if let Some(artist_id) = file.artist_id {
        let diff: Vec<Value> = rewritten
            .changes
            .iter()
            .map(|(field, old, new)| json!({"field": field, "oldValue": old, "newValue": new}))
            .collect();
        let mut data = Map::new();
        data.insert(
            "tagsScrubbed".to_owned(),
            Value::from(if scrubbed { "True" } else { "False" }),
        );
        if let Some(group) = &file.release_group {
            data.insert("releaseGroup".to_owned(), Value::from(group.as_str()));
        }
        data.insert(
            "diff".to_owned(),
            Value::from(Value::Array(diff).to_string()),
        );
        let data = Value::Object(data);
        for track_id in &file.track_ids {
            NewMusicHistory {
                artist_id,
                album_id: file.album_id,
                track_id: Some(*track_id),
                event_type: "trackFileRetagged",
                quality_id: file.quality_id,
                revision_version: file.revision_version,
                revision_real: file.revision_real,
                revision_is_repack: file.revision_is_repack,
                source_title: file.path.clone(),
                download_id: None,
                data: data.clone(),
            }
            .insert(&mut transaction)
            .await?;
        }
    }
    transaction.commit().await
}

/// `write_tags` for one stored file by id, by the stored settings.
///
/// # Errors
/// The database's.
pub async fn write_file_tags(
    pool: &PgPool,
    track_file_id: i32,
    new_download: bool,
) -> Result<(), sqlx::Error> {
    let settings = tag_settings(pool).await?;
    if settings.write == WriteAudioTags::No {
        return Ok(());
    }
    let files = music::track_files(pool, &TrackFileSelection::Ids(vec![track_file_id])).await?;
    for file in &files {
        write_tags(pool, file, new_download, false, settings).await?;
    }
    Ok(())
}

/// Lidarr's `SyncTags`, under "sync" only: the files of `selection`
/// rewritten after a refresh. Lidarr rewrites the files of the tracks
/// the refresh changed; every file is compared here, and only those
/// whose tags differ are written.
///
/// # Errors
/// The database's.
pub async fn sync_tags(pool: &PgPool, selection: &TrackFileSelection) -> Result<(), sqlx::Error> {
    let settings = tag_settings(pool).await?;
    if settings.write != WriteAudioTags::Sync {
        return Ok(());
    }
    for file in music::track_files(pool, selection).await? {
        write_tags(pool, &file, false, false, settings).await?;
    }
    Ok(())
}

//! Lidarr's `AudioTagService` (D177): the tags a track file of the
//! library should carry (`GetTrackMetadata`), written by the "write
//! audio tags" setting after imports and refreshes (`WriteTags`,
//! `SyncTags`), with a `trackFileRetagged` history row per track. A
//! local album's files (D198) get no MusicBrainz ids, and lose those
//! they had. Ported from Lidarr (GPLv3, Copyright Team Lidarr).

use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, Utc};
use denkeeper_db::client_settings;
use denkeeper_db::commands::{Command, CommandError, HandlerResult};
use denkeeper_db::music::{
    self, MusicHistoryEvent, NewMusicHistory, TrackFileRow, TrackFileSelection, TrackTagFacts,
};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_matching::iso_countries::find_iso_country;
use serde_json::{Map, Value, json};

use super::audio_tag::{AudioTag, read_audio_tag};
use super::audio_tag_write::{TagChange, remove_all_tags, tag_diff, write_audio_tag};
use crate::folders::Folders;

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

/// Whether `track` is of a local album (D198): its album, release or
/// track has a local id rather than MusicBrainz's.
fn is_local_track(track: &TrackTagFacts) -> bool {
    [
        &track.foreign_album_id,
        &track.foreign_release_id,
        &track.foreign_track_id,
        &track.foreign_recording_id,
    ]
    .into_iter()
    .any(|id| music::is_local_id(id))
}

/// Lidarr's `GetTrackMetadata` for a file holding `track`: the tag
/// without its cover. A local album's track (D198) has none of the
/// MusicBrainz ids (they're left out, so a write removes those in the
/// file), nor does a local artist's id stand in for one; everything else
/// is as for any album.
#[must_use]
pub fn track_metadata(track: &TrackTagFacts) -> AudioTag {
    let local = is_local_track(track);
    let musicbrainz_id = |id: &str| (!local && !music::is_local_id(id)).then(|| id.to_owned());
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
        musicbrainz_release_id: musicbrainz_id(&track.foreign_release_id),
        musicbrainz_artist_id: musicbrainz_id(&track.track_artist_foreign_id),
        musicbrainz_release_artist_id: musicbrainz_id(&track.album_artist_foreign_id),
        musicbrainz_release_group_id: musicbrainz_id(&track.foreign_album_id),
        musicbrainz_track_id: musicbrainz_id(&track.foreign_track_id),
        musicbrainz_recording_id: musicbrainz_id(&track.foreign_recording_id),
        musicbrainz_album_comment: some(&track.album_disambiguation),
        is_valid: true,
        ..AudioTag::default()
    }
}

/// The album's kept cover under the covers' `root`, when there is one.
fn cover_file(root: &Path, track: &TrackTagFacts) -> Option<PathBuf> {
    let albums = crate::music_covers::album_root(root);
    crate::music_covers::kept_images(&albums, track.album_id, &track.album_images)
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

/// Whether a write may tag a file as another MusicBrainz recording than
/// the one its tags name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Recording {
    /// Imports and retags: the file is the track's, as the import or
    /// the user matched it.
    Rewrite,
    /// A refresh's sync: the track a file holds may be a guess (a dropped
    /// release's file moved by medium and position), so a file tagged as
    /// another recording is left as it is.
    Keep,
}

/// What a write would do: the tag with its cover's size, the cover's
/// bytes and the changes; `None` when nothing would change. Blocking.
struct Planned {
    new: AudioTag,
    cover: Option<Vec<u8>>,
    changes: Vec<TagChange>,
}

fn planned(
    path: &std::path::Path,
    mut new: AudioTag,
    cover: Option<PathBuf>,
    scrub: bool,
    recording: Recording,
) -> Option<Planned> {
    let old = read_audio_tag(path);
    if recording == Recording::Keep
        && let (Some(tagged), Some(track)) = (
            old.musicbrainz_recording_id
                .as_deref()
                .filter(|id| !id.is_empty()),
            new.musicbrainz_recording_id.as_deref(),
        )
        && tagged != track
    {
        tracing::info!(
            path = %path.display(),
            tagged,
            track,
            "tags not synced: the file is tagged as another recording than its track"
        );
        return None;
    }
    let cover = cover.and_then(|cover| std::fs::read(cover).ok());
    match &cover {
        Some(bytes) => new.image_size = bytes.len() as u64,
        // Lidarr keeps the file's picture when there is none to embed.
        None if !scrub => new.image_size = old.image_size,
        None => {}
    }
    let changes = tag_diff(&old, &new);
    (!changes.is_empty()).then_some(Planned {
        new,
        cover,
        changes,
    })
}

/// Whether the track file is a symbolic link. Its tags aren't written:
/// the copy renamed over it would replace the link with a file, and
/// writing through it would change the file it points to, which may be a
/// download client's seeding copy. Logged. Blocking.
fn is_link(path: &std::path::Path) -> bool {
    let linked = std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink());
    if linked {
        tracing::warn!(path = %path.display(), "tags not written: the track file is a symbolic link");
    }
    linked
}

/// Reads the file's tags, compares, and writes the new ones when they
/// differ (scrubbing first when asked); a link is left alone
/// ([`is_link`]). Blocking.
fn rewrite_file(
    path: &std::path::Path,
    new: AudioTag,
    cover: Option<PathBuf>,
    scrub: bool,
    recording: Recording,
) -> Option<Rewritten> {
    if is_link(path) {
        return None;
    }
    let Some(Planned {
        new,
        cover,
        changes,
    }) = planned(path, new, cover, scrub, recording)
    else {
        tracing::debug!(path = %path.display(), "no tag changes");
        return None;
    };
    // On a copy beside the file, renamed over it once written and
    // flushed (D181): a crash or a full disk mid-write leaves the original
    // whole, and a hardlink shared with the download client's copy is
    // broken off instead of the seeding file being rewritten.
    // Its own name, not an import's `.partial~` of the same file
    // (D182); the scans skip both.
    let mut name = path
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(".retag.partial~");
    let copy = path.with_file_name(name);
    if let Err(error) = std::fs::copy(path, &copy) {
        tracing::warn!(path = %path.display(), %error, "tag writing failed: the file can't be copied");
        let _ = std::fs::remove_file(&copy);
        return None;
    }
    if scrub && let Err(error) = remove_all_tags(&copy) {
        tracing::warn!(path = %path.display(), %error, "tag removal failed");
    }
    let written = write_audio_tag(&copy, &new, cover.as_deref())
        .map_err(|error| error.to_string())
        .and_then(|()| {
            std::fs::File::open(&copy)
                .and_then(|file| file.sync_all())
                .and_then(|()| std::fs::rename(&copy, path))
                .map_err(|error| error.to_string())
        });
    if let Err(error) = written {
        tracing::warn!(path = %path.display(), %error, "tag writing failed");
        let _ = std::fs::remove_file(&copy);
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
/// track; returns the changes made. The cover embedded is the album's
/// kept in `folders`.
///
/// # Errors
/// The database's.
pub async fn write_tags(
    pool: &PgPool,
    folders: &Folders,
    file: &TrackFileRow,
    new_download: bool,
    force: bool,
    settings: TagSettings,
) -> Result<Vec<TagChange>, sqlx::Error> {
    write_tags_as(
        pool,
        folders,
        file,
        new_download,
        force,
        settings,
        Recording::Rewrite,
    )
    .await
}

/// [`write_tags`], keeping a file's recording or not.
async fn write_tags_as(
    pool: &PgPool,
    folders: &Folders,
    file: &TrackFileRow,
    new_download: bool,
    force: bool,
    settings: TagSettings,
    recording: Recording,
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
    let root = folders.covers().to_path_buf();
    if crate::dry_run::active() {
        // Dry run (D178): only what would change is planned.
        let (checked, artist) = (path.clone(), track.track_artist.clone());
        let changes = tokio::task::spawn_blocking(move || {
            let cover = cover.as_ref().and_then(|track| cover_file(&root, track));
            !is_link(&checked) && planned(&checked, new, cover, scrub, recording).is_some()
        })
        .await
        .unwrap_or(false);
        if changes {
            crate::dry_run::plan_paths(
                pool,
                denkeeper_profiles::Library::Music,
                crate::dry_run::PlannedKind::WriteTags,
                &artist,
                &path,
                std::path::Path::new(""),
            )
            .await;
        }
        return Ok(Vec::new());
    }
    let rewritten = tokio::task::spawn_blocking(move || {
        let cover = cover.as_ref().and_then(|track| cover_file(&root, track));
        rewrite_file(&path, new, cover, scrub, recording)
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
                event_type: MusicHistoryEvent::TrackFileRetagged,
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
        // Lidarr's `TrackFileRetaggedEvent` notice.
        let mut notice = crate::notifications::notice_builder::artist_notice(
            &mut transaction,
            denkeeper_notifications::Event::TrackRetag,
            artist_id,
            &Vec::from_iter(file.album_id),
        )
        .await?;
        notice.file = Some(crate::notifications::notice_builder::track_notice_file(
            file,
        ));
        notice.tag_changes = rewritten
            .changes
            .iter()
            .map(
                |(field, old, new)| denkeeper_notifications::NoticeTagChange {
                    field: (*field).to_owned(),
                    old_value: old.clone(),
                    new_value: new.clone(),
                },
            )
            .collect();
        crate::notifications::notice_builder::queue(&mut transaction, &notice).await?;
    }
    transaction.commit().await
}

/// `write_tags` for one stored file by id, by the stored settings.
///
/// # Errors
/// The database's.
pub async fn write_file_tags(
    pool: &PgPool,
    folders: &Folders,
    track_file_id: i32,
    new_download: bool,
) -> Result<(), sqlx::Error> {
    let settings = tag_settings(pool).await?;
    if settings.write == WriteAudioTags::No {
        return Ok(());
    }
    let files = music::track_files(pool, &TrackFileSelection::Ids(vec![track_file_id])).await?;
    for file in &files {
        write_tags(pool, folders, file, new_download, false, settings).await?;
    }
    Ok(())
}

/// Lidarr's `SyncTags`, under "sync" only: the files of `selection`
/// rewritten after a refresh. Lidarr rewrites the files of the tracks
/// the refresh changed; every file is compared here, and only those
/// whose tags differ are written. A file tagged as another MusicBrainz
/// recording than its track is left alone: the refresh may have moved it
/// there by position only (our own guard).
///
/// # Errors
/// The database's.
pub async fn sync_tags(
    pool: &PgPool,
    folders: &Folders,
    selection: &TrackFileSelection,
) -> Result<(), sqlx::Error> {
    let settings = tag_settings(pool).await?;
    if settings.write != WriteAudioTags::Sync {
        return Ok(());
    }
    for file in music::track_files(pool, selection).await? {
        write_tags_as(
            pool,
            folders,
            &file,
            false,
            false,
            settings,
            Recording::Keep,
        )
        .await?;
    }
    Ok(())
}

/// One file `/api/v1/retag` lists (Lidarr's `RetagTrackFilePreview`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetagPreview {
    pub artist_id: i32,
    pub album_id: i32,
    pub track_numbers: Vec<i32>,
    pub track_file_id: i32,
    pub path: String,
    pub changes: Vec<TagChange>,
    /// For Lidarr's order: the album's title, then the track's medium
    /// and number.
    order: (String, i32, i32),
}

/// Lidarr's `GetRetagPreviewsByArtist` / `ByAlbum`: the files whose
/// tags a retag would change, by album title, medium and track. A file
/// holding no track or several is left out. The cover a retag would
/// embed is the album's kept in `folders`.
///
/// # Errors
/// The database's.
pub async fn retag_previews(
    pool: &PgPool,
    folders: &Folders,
    artist_id: i32,
    album_id: Option<i32>,
) -> Result<Vec<RetagPreview>, sqlx::Error> {
    let settings = tag_settings(pool).await?;
    let selection = match album_id {
        Some(album_id) => TrackFileSelection::Albums(vec![album_id]),
        None => TrackFileSelection::Artist(artist_id),
    };
    let mut previews = Vec::new();
    for file in music::track_files(pool, &selection).await? {
        let tracks = music::track_tag_facts(pool, file.id).await?;
        let [track] = tracks.as_slice() else {
            continue;
        };
        let new = track_metadata(track);
        let path = PathBuf::from(&file.path);
        let cover = settings.embed_cover.then(|| track.clone());
        let scrub = settings.scrub;
        let root = folders.covers().to_path_buf();
        let planned = tokio::task::spawn_blocking(move || {
            let cover = cover.as_ref().and_then(|track| cover_file(&root, track));
            planned(&path, new, cover, scrub, Recording::Rewrite)
        })
        .await
        .ok()
        .flatten();
        let (Some(planned), Some(artist_id)) = (planned, file.artist_id) else {
            continue;
        };
        previews.push(RetagPreview {
            artist_id,
            album_id: track.album_id,
            track_numbers: vec![track.absolute_track_number],
            track_file_id: file.id,
            path: file.path.clone(),
            changes: planned.changes,
            order: (
                track.album_title.clone(),
                track.medium_number,
                track.absolute_track_number,
            ),
        });
    }
    previews.sort_by(|left, right| left.order.cmp(&right.order));
    Ok(previews)
}

/// `RetagFilesCommand`'s arguments.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RetagFilesArguments {
    artist_id: i32,
    files: Vec<i32>,
}

/// `RetagArtistCommand`'s arguments.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RetagArtistArguments {
    artist_ids: Vec<i32>,
}

fn database(error: sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

async fn artist_name(pool: &PgPool, id: i32) -> Result<String, CommandError> {
    Ok(music::artist_views(pool, Some(id))
        .await
        .map_err(database)?
        .pop()
        .map(|artist| artist.name)
        .unwrap_or_default())
}

/// Lidarr's `RetagFilesCommand`: the files named, whatever the setting.
///
/// # Errors
/// Arguments that can't be read, or the database's.
pub async fn retag_files(pool: &PgPool, folders: &Folders, command: &Command) -> HandlerResult {
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RetagFilesArguments>(command.body.clone())
            .map_err(|error| CommandError::new(format!("Invalid RetagFiles arguments: {error}")))?;
    let name = artist_name(pool, arguments.artist_id).await?;
    let settings = tag_settings(pool).await.map_err(database)?;
    let files = music::track_files(pool, &TrackFileSelection::Ids(arguments.files))
        .await
        .map_err(database)?;
    tracing::info!(files = files.len(), artist = %name, "re-tagging files");
    for file in &files {
        write_tags(pool, folders, file, false, true, settings)
            .await
            .map_err(database)?;
    }
    Ok(Some(format!("Selected track files re-tagged for {name}")))
}

/// Lidarr's `RetagArtistCommand`: every file of each artist, whatever
/// the setting.
///
/// # Errors
/// Arguments that can't be read, or the database's.
pub async fn retag_artists(pool: &PgPool, folders: &Folders, command: &Command) -> HandlerResult {
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RetagArtistArguments>(command.body.clone())
            .map_err(|error| CommandError::new(format!("Invalid RetagArtist arguments: {error}")))?;
    let settings = tag_settings(pool).await.map_err(database)?;
    let mut message = None;
    for id in arguments.artist_ids {
        let name = artist_name(pool, id).await?;
        let files = music::track_files(pool, &TrackFileSelection::Artist(id))
            .await
            .map_err(database)?;
        for file in &files {
            write_tags(pool, folders, file, false, true, settings)
                .await
                .map_err(database)?;
        }
        message = Some(format!("All track files re-tagged for {name}"));
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music_import::audio_tag::test_files::flac;

    /// A track of a made-up album; nothing here is MusicBrainz's data.
    fn facts() -> TrackTagFacts {
        TrackTagFacts {
            track_id: 1,
            title: "One".to_owned(),
            absolute_track_number: 1,
            medium_number: 1,
            foreign_track_id: "track-1".to_owned(),
            foreign_recording_id: "recording-1".to_owned(),
            track_artist: "Made Up Band".to_owned(),
            track_artist_foreign_id: "artist-1".to_owned(),
            track_artist_genres: Vec::new(),
            medium_track_count: 9,
            foreign_release_id: "release-1".to_owned(),
            release_status: "Official".to_owned(),
            release_labels: Vec::new(),
            release_countries: Vec::new(),
            release_date: None,
            release_media: json!([{"mediumNumber": 1, "mediumFormat": "CD"}]),
            album_id: 1,
            album_title: "First".to_owned(),
            album_release_date: chrono::NaiveDate::from_ymd_opt(2001, 3, 4),
            album_type: "Album".to_owned(),
            foreign_album_id: "group-1".to_owned(),
            album_disambiguation: String::new(),
            album_images: json!([]),
            album_artist: "Made Up Band".to_owned(),
            album_artist_foreign_id: "artist-1".to_owned(),
        }
    }

    fn ids(tag: &AudioTag) -> [Option<&str>; 6] {
        [
            tag.musicbrainz_release_id.as_deref(),
            tag.musicbrainz_artist_id.as_deref(),
            tag.musicbrainz_release_artist_id.as_deref(),
            tag.musicbrainz_release_group_id.as_deref(),
            tag.musicbrainz_track_id.as_deref(),
            tag.musicbrainz_recording_id.as_deref(),
        ]
    }

    #[test]
    fn a_local_albums_tracks_get_no_musicbrainz_ids() {
        let known = track_metadata(&facts());
        assert_eq!(
            ids(&known),
            [
                Some("release-1"),
                Some("artist-1"),
                Some("artist-1"),
                Some("group-1"),
                Some("track-1"),
                Some("recording-1")
            ],
            "a MusicBrainz album's are written"
        );

        // A local album under a MusicBrainz artist: no id at all.
        let mut local = facts();
        local.foreign_album_id = "local-00000000-0000-0000-0000-000000000001".to_owned();
        local.foreign_release_id = "local-00000000-0000-0000-0000-000000000002".to_owned();
        local.foreign_track_id = "local-00000000-0000-0000-0000-000000000003".to_owned();
        local.foreign_recording_id = "local-00000000-0000-0000-0000-000000000004".to_owned();
        let tag = track_metadata(&local);
        assert_eq!(ids(&tag), [None; 6], "a local album's: {tag:?}");
        assert_eq!(
            (
                tag.title.as_deref(),
                tag.album.as_deref(),
                tag.track,
                tag.disc,
                tag.year
            ),
            (Some("One"), Some("First"), 1, 1, 2001),
            "the rest as for any album"
        );
        assert_eq!(tag.album_artists, ["Made Up Band"], "{tag:?}");

        // A local artist's id is never written, whatever the album.
        let mut artist = facts();
        artist.track_artist_foreign_id = "local-00000000-0000-0000-0000-000000000005".to_owned();
        let tag = track_metadata(&artist);
        assert_eq!(tag.musicbrainz_artist_id, None, "{tag:?}");
        assert_eq!(
            tag.musicbrainz_release_id.as_deref(),
            Some("release-1"),
            "{tag:?}"
        );
    }

    #[test]
    fn a_local_albums_file_loses_the_ids_it_had() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("01 One.flac");
        flac(&path, 10);
        // Tagged as MusicBrainz's album, as Picard would.
        let mut old = track_metadata(&facts());
        old.image_size = 0;
        assert!(
            rewrite_file(&path, old.clone(), None, false, Recording::Rewrite).is_some(),
            "the file is tagged first"
        );
        assert_eq!(
            read_audio_tag(&path).musicbrainz_release_id.as_deref(),
            Some("release-1"),
            "the ids are in the file"
        );
        let mut local = old;
        local.musicbrainz_release_id = None;
        local.musicbrainz_artist_id = None;
        local.musicbrainz_release_artist_id = None;
        local.musicbrainz_release_group_id = None;
        local.musicbrainz_track_id = None;
        local.musicbrainz_recording_id = None;
        let rewritten = rewrite_file(&path, local, None, false, Recording::Rewrite);
        assert!(
            rewritten.is_some(),
            "only the ids differ, and that is a change"
        );
        let read = read_audio_tag(&path);
        assert_eq!(ids(&read), [None; 6], "the ids are gone: {read:?}");
        assert_eq!(read.title.as_deref(), Some("One"), "the rest stays");
    }

    /// A track file that is a link isn't retagged: the link stays a link
    /// and the file it points to is untouched.
    #[test]
    fn a_retag_leaves_a_linked_track_file_alone() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("seeding.flac");
        flac(&target, 10);
        let before = std::fs::read(&target).unwrap();
        let path = folder.path().join("01 One.flac");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let mut new = read_audio_tag(&path);
        new.title = Some("One".to_owned());
        assert!(
            rewrite_file(&path, new, None, false, Recording::Rewrite).is_none(),
            "nothing written"
        );
        assert!(
            std::fs::symlink_metadata(&path).unwrap().is_symlink(),
            "still a link"
        );
        assert_eq!(
            std::fs::read(&target).unwrap(),
            before,
            "the file it points to"
        );
    }

    #[test]
    fn a_sync_leaves_a_file_tagged_as_another_recording() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("01 One.flac");
        flac(&path, 10);
        let mut old = track_metadata(&facts());
        old.image_size = 0;
        assert!(
            rewrite_file(&path, old, None, false, Recording::Rewrite).is_some(),
            "the file is tagged first"
        );
        // The refresh moved the file to the track at its position, of
        // another recording.
        let mut moved = facts();
        moved.title = "Two".to_owned();
        moved.foreign_track_id = "track-2".to_owned();
        moved.foreign_recording_id = "recording-2".to_owned();
        let mut new = track_metadata(&moved);
        new.image_size = 0;
        assert!(
            rewrite_file(&path, new.clone(), None, false, Recording::Keep).is_none(),
            "a sync doesn't make it another recording"
        );
        let read = read_audio_tag(&path);
        assert_eq!(
            (
                read.title.as_deref(),
                read.musicbrainz_recording_id.as_deref()
            ),
            (Some("One"), Some("recording-1")),
            "the file's own tags stay"
        );
        assert!(
            rewrite_file(&path, new, None, false, Recording::Rewrite).is_some(),
            "a retag or an import writes the track's"
        );
        assert_eq!(read_audio_tag(&path).title.as_deref(), Some("Two"));

        // The same recording is synced as before.
        let mut renamed = track_metadata(&moved);
        renamed.image_size = 0;
        renamed.title = Some("Two (Remastered)".to_owned());
        assert!(
            rewrite_file(&path, renamed, None, false, Recording::Keep).is_some(),
            "a sync writes what changed on the same recording"
        );
    }

    #[test]
    fn a_retag_writes_a_copy_and_leaves_a_hardlinked_one_alone() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("01 One.flac");
        flac(&path, 10);
        let seeding = folder.path().join("seeding.flac");
        std::fs::hard_link(&path, &seeding).unwrap();
        let before = std::fs::read(&seeding).unwrap();
        let mut new = read_audio_tag(&path);
        new.title = Some("One".to_owned());
        assert!(
            rewrite_file(&path, new, None, false, Recording::Rewrite).is_some(),
            "the retag writes the file anew"
        );
        assert_eq!(read_audio_tag(&path).title.as_deref(), Some("One"));
        assert_eq!(
            std::fs::read(&seeding).unwrap(),
            before,
            "the download client's file"
        );
        let left: Vec<_> = std::fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 2, "no copy left behind: {left:?}");
    }
}

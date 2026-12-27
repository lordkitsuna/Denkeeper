//! Lidarr's disk scan (`DiskScanService` with
//! `MediaFileTableCleanupService` and `FilterUnchangedFiles`; D177):
//! `RescanFolders` reads music root folders (or some of their folders),
//! forgets track files gone from disk, identifies and records the files
//! found, keeps those it can't match as unmapped files and brings the
//! size, date and quality of changed ones up to date.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, Utc};
use denkeeper_db::commands::Command;
use denkeeper_db::commands::command_names;
use denkeeper_db::music::{
    self, AlbumSelection, NewTrackFile, ScannedTrackFile, TrackFileRow, TrackFileSelection,
};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::folders::Folders;
use crate::import::file_attributes;
use crate::import::media_files::{self, LibraryListing};
use crate::import::transfer::Mode;
use crate::metadata_files::music_writer;
use crate::music_import::identification::IdentificationConfig;
use crate::music_import::music_extras::{forget_missing_extras, recycle_extras_of_deleted};
use crate::music_import::music_import_approved::{ImportOptions, import_approved_tracks};
use crate::music_import::music_import_decision::{
    MusicImportDecision, MusicImportRequest, music_import_decisions,
};
use crate::music_import::music_import_download::import_settings;
use crate::music_import::track_file_deletion::record_deleted;

/// Lidarr's `FilterFilesType`: which files already recorded are read
/// again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FilterFiles {
    /// Every file.
    #[serde(alias = "None")]
    None,
    /// Files whose size or date changed.
    #[default]
    #[serde(alias = "Known")]
    Known,
    /// Those, and files matched to no track.
    #[serde(alias = "Matched")]
    Matched,
}

/// `RescanFoldersCommand`'s arguments; its defaults are the scheduled
/// task's.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RescanFoldersArguments {
    /// When none: the folders of the artists `artist_ids` names, or every
    /// music root folder when it names none. (Lidarr scans every root
    /// folder for artist ids alone; its own services always send the
    /// folders with them.)
    #[serde(default)]
    pub folders: Option<Vec<String>>,
    #[serde(default)]
    pub filter: FilterFiles,
    /// The artists scanned, for their folders and the log.
    #[serde(default)]
    pub artist_ids: Option<Vec<i32>>,
}

/// What a scan did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanOutcome {
    pub imported: usize,
    /// Files recorded without a track.
    pub unmapped: usize,
    pub updated: usize,
    /// Records of files gone from disk.
    pub removed: usize,
}

/// Lidarr's `FilterUnchangedFiles`: the files to read again, of those
/// on disk (path, size, modified) and those recorded.
pub(crate) fn changed_files(
    on_disk: &[(PathBuf, i64, DateTime<Utc>)],
    known: &[TrackFileRow],
    filter: FilterFiles,
) -> Vec<PathBuf> {
    let known: std::collections::HashMap<&Path, &TrackFileRow> = known
        .iter()
        .map(|file| (Path::new(&file.path), file))
        .collect();
    on_disk
        .iter()
        .filter(|(path, size, modified)| {
            let Some(file) = known.get(path.as_path()) else {
                return true;
            };
            let unchanged =
                file.size == *size && (file.modified - *modified).num_seconds().abs() <= 1;
            match filter {
                FilterFiles::None => true,
                FilterFiles::Known => !unchanged,
                FilterFiles::Matched => !unchanged || file.track_ids.is_empty(),
            }
        })
        .map(|(path, _, _)| path.clone())
        .collect()
}

/// The audio files under `folder` with their size and date (Lidarr's
/// excluded folders and files left out), and the listing's links that
/// couldn't be read (its files taken out). Blocking.
fn audio_files(folder: &Path) -> (Vec<(PathBuf, i64, DateTime<Utc>)>, LibraryListing) {
    let mut listing = media_files::list_library_audio_files(folder).unwrap_or_default();
    let files = std::mem::take(&mut listing.files)
        .into_iter()
        .map(|file| (file.path, file.size, file.modified.unwrap_or_default()))
        .collect();
    (files, listing)
}

/// The longest music root folder holding `folder` (Lidarr's
/// `GetBestRootFolder`).
fn best_root<'a>(roots: &'a [music::MusicRootFolder], folder: &Path) -> Option<&'a Path> {
    roots
        .iter()
        .map(|root| Path::new(&root.path))
        .filter(|root| folder.starts_with(root))
        .max_by_key(|root| root.as_os_str().len())
}

/// The records under `folder` whose file isn't in `on_disk` go, with
/// `trackFileDeleted` history (reason `MissingFromDisk`), each in its own
/// transaction (Lidarr's `MediaFileTableCleanupService.Clean`). A file
/// behind one of `unreadable`'s links is kept: Lidarr's `GetFiles` lists
/// a broken link without reading it.
async fn clean(
    pool: &PgPool,
    folder: &Path,
    on_disk: &HashSet<PathBuf>,
    unreadable: &LibraryListing,
) -> Result<usize, sqlx::Error> {
    let known = music::track_files(pool, &TrackFileSelection::UnderPath(base_path(folder))).await?;
    let mut removed = 0;
    let mut bin = None;
    for file in known.iter().filter(|file| {
        !on_disk.contains(Path::new(&file.path)) && !unreadable.hides(Path::new(&file.path))
    }) {
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        let extras = record_deleted(&mut transaction, file, "MissingFromDisk").await?;
        transaction.commit().await?;
        if !extras.is_empty() {
            if bin.is_none() {
                bin = Some(
                    crate::media_settings::media_management(pool)
                        .await?
                        .recycle_bin,
                );
            }
            recycle_extras_of_deleted(bin.as_deref().unwrap_or_default(), extras).await;
        }
        removed += 1;
    }
    Ok(removed)
}

/// `folder` with one trailing separator, so a sibling with a longer name
/// isn't taken for it (Lidarr's `GetFilesWithBasePath`).
fn base_path(folder: &Path) -> String {
    format!(
        "{}{}",
        folder
            .to_string_lossy()
            .trim_end_matches(std::path::MAIN_SEPARATOR),
        std::path::MAIN_SEPARATOR
    )
}

/// Lidarr's `Scan`. A folder under no music root folder stops the scan
/// with an error logged; a missing root folder or an empty one stops it
/// with a warning (its files' records are kept: the disk may just not be
/// mounted); a missing folder in a root that's there forgets the folder's
/// files. The imports' tags and the metadata files take their covers
/// from `server_folders`.
///
/// # Errors
/// The database's.
pub async fn scan(
    pool: &PgPool,
    server_folders: &Folders,
    arguments: &RescanFoldersArguments,
) -> Result<ScanOutcome, sqlx::Error> {
    let roots = music::music_root_folders(pool).await?;
    let mut artists = Vec::new();
    for id in arguments.artist_ids.iter().flatten() {
        artists.extend(music::artist_judge_row(pool, *id).await?);
    }
    let artists_only = arguments
        .artist_ids
        .as_ref()
        .is_some_and(|ids| !ids.is_empty());
    let folders: Vec<PathBuf> = match &arguments.folders {
        Some(folders) => folders.iter().map(PathBuf::from).collect(),
        None if artists_only => artists
            .iter()
            .filter(|artist| !artist.path.is_empty())
            .map(|artist| PathBuf::from(&artist.path))
            .collect(),
        None => roots.iter().map(|root| PathBuf::from(&root.path)).collect(),
    };
    let mut outcome = ScanOutcome::default();
    let mut on_disk = Vec::new();
    for folder in &folders {
        let Some(root) = best_root(&roots, folder) else {
            tracing::error!(folder = %folder.display(), "not scanning, it's not a subdirectory of a defined root folder");
            return Ok(outcome);
        };
        let (folder_exists, folder_unreadable, root_state) = {
            let (folder, root) = (folder.clone(), root.to_path_buf());
            tokio::task::spawn_blocking(move || {
                let state = if !root.is_dir() {
                    Some("doesn't exist")
                } else if std::fs::read_dir(&root).is_ok_and(|mut entries| entries.next().is_none())
                {
                    Some("is empty")
                } else {
                    None
                };
                (
                    folder.is_dir(),
                    media_files::is_unreadable_link(&folder),
                    state,
                )
            })
            .await
            .unwrap_or((false, false, Some("couldn't be read")))
        };
        if !folder_exists {
            if let Some(state) = root_state {
                tracing::warn!(root = %root.display(), "artists' root folder {state}; not scanning");
                return Ok(outcome);
            }
            // A linked folder out of reach (a mount offline?) isn't gone.
            if folder_unreadable {
                tracing::warn!(folder = %folder.display(), "folder is a link that can't be read; not scanned");
                continue;
            }
            outcome.removed +=
                clean(pool, folder, &HashSet::new(), &LibraryListing::default()).await?;
            continue;
        }
        tracing::info!(folder = %folder.display(), "scanning");
        let (files, unreadable) = {
            let folder = folder.clone();
            tokio::task::spawn_blocking(move || audio_files(&folder))
                .await
                .unwrap_or_default()
        };
        if files.is_empty() {
            tracing::warn!(folder = %folder.display(), "scan folder is empty");
            continue;
        }
        let paths: HashSet<PathBuf> = files.iter().map(|(path, _, _)| path.clone()).collect();
        outcome.removed += clean(pool, folder, &paths, &unreadable).await?;
        on_disk.extend(files);
    }

    create_missing_artist_folders(pool, &artists).await?;

    let known = known_files(pool, &folders).await?;
    let to_read = changed_files(&on_disk, &known, arguments.filter);
    let request = MusicImportRequest {
        identification: IdentificationConfig {
            include_existing: true,
            ..IdentificationConfig::default()
        },
        new_download: false,
        ..MusicImportRequest::default()
    };
    let settings = import_settings(pool).await?;
    let decisions = if to_read.is_empty() {
        Vec::new()
    } else {
        music_import_decisions(
            pool,
            to_read,
            &request,
            &settings,
            chrono::Local::now().year(),
        )
        .await?
    };
    let options = ImportOptions {
        replace_existing: false,
        download: None,
        mode: Mode::Move,
        folder: None,
        cut_tracks: &[],
        always_rename: false,
        folders: server_folders,
    };
    let results = import_approved_tracks(pool, decisions.clone(), &options).await?;
    // The album's files already recorded are recorded again with the
    // release (as Lidarr's); only the others count as imported.
    outcome.imported = results
        .iter()
        .filter(|result| result.track_file_id.is_some() && !result.decision.file.additional)
        .count();

    // Anything read but not recorded by the import is kept as a file of
    // no track; the size, date and quality of changed known files are
    // brought up to date.
    let known = known_files(pool, &folders).await?;
    let known: std::collections::HashMap<&str, &TrackFileRow> = known
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    for decision in unique_by_path(&decisions) {
        let file = &decision.file;
        match known.get(file.path.as_str()).copied() {
            None => {
                unmapped_record(decision).insert(&mut transaction).await?;
                outcome.unmapped += 1;
            }
            Some(known)
                if known.size != file.size
                    || (known.modified - file.modified).num_seconds().abs() > 1 =>
            {
                ScannedTrackFile {
                    id: known.id,
                    size: file.size,
                    modified: file.modified,
                    media_info: file.media_info.to_json(),
                    quality_id: file.quality.quality.id,
                    revision_version: i16::try_from(file.quality.revision.version).unwrap_or(1),
                    revision_real: i16::try_from(file.quality.revision.real).unwrap_or(0),
                    revision_is_repack: file.quality.revision.is_repack,
                }
                .update(&mut transaction)
                .await?;
                outcome.updated += 1;
            }
            Some(_) => {}
        }
    }
    transaction.commit().await?;
    let file_date = if artists.is_empty() {
        String::new()
    } else {
        crate::media_settings::music_placing(pool).await?.file_date
    };
    for artist in &artists {
        tracing::info!(artist = %artist.name, "completed scanning disk");
        redate_artist_files(pool, artist.id, &file_date).await?;
        forget_missing_extras(pool, artist.id, Path::new(&artist.path)).await?;
        // Lidarr's `ArtistScannedEvent`: the metadata files found, then
        // the consumers' written.
        music_writer::import_existing_music_metadata(pool, artist.id, Path::new(&artist.path))
            .await?;
        music_writer::write_artist(pool, server_folders, artist.id).await?;
    }
    Ok(outcome)
}

/// Lidarr's `UpdateTrackFileService` on `ArtistScannedEvent`: with the
/// album release date as the file date (`file_date` as
/// [`crate::media_settings::music_placing`] gives it), each of the
/// artist's track files is dated by its album's release (the epoch for
/// one before it); a file of an album without a date is left. Nothing in
/// a dry run.
async fn redate_artist_files(
    pool: &PgPool,
    artist_id: i32,
    file_date: &str,
) -> Result<(), sqlx::Error> {
    if file_date.is_empty() || file_date == "none" {
        return Ok(());
    }
    let selection = AlbumSelection {
        artist_id: Some(artist_id),
        ..AlbumSelection::default()
    };
    let released: HashMap<i32, NaiveDate> = music::album_views(pool, &selection)
        .await?
        .into_iter()
        .filter_map(|album| Some((album.id, album.release_date?)))
        .collect();
    let mut dates = Vec::new();
    for file in music::track_files(pool, &TrackFileSelection::Artist(artist_id)).await? {
        let release = file
            .album_id
            .and_then(|album_id| released.get(&album_id))
            .map(|date| date.and_time(NaiveTime::MIN).and_utc());
        if let Some(when) = file_attributes::file_date(file_date, release) {
            dates.push((PathBuf::from(file.path), when));
        }
    }
    crate::blocking::run("set file dates", move || {
        for (path, when) in dates {
            file_attributes::set_file_date(&path, when);
        }
    })
    .await;
    Ok(())
}

/// The decisions once per path (an album's existing files count with
/// each release they were tried against).
fn unique_by_path(decisions: &[MusicImportDecision]) -> Vec<&MusicImportDecision> {
    let mut seen = HashSet::new();
    decisions
        .iter()
        .filter(|decision| seen.insert(decision.file.path.as_str()))
        .collect()
}

/// The records under any of `folders`.
pub(crate) async fn known_files(
    pool: &PgPool,
    folders: &[PathBuf],
) -> Result<Vec<TrackFileRow>, sqlx::Error> {
    let mut known = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for folder in folders {
        for file in
            music::track_files(pool, &TrackFileSelection::UnderPath(base_path(folder))).await?
        {
            if seen.insert(file.id) {
                known.push(file);
            }
        }
    }
    Ok(known)
}

/// A file read but matched to nothing, recorded as Lidarr's scan records
/// it: path, size, date, quality and media info.
fn unmapped_record(decision: &MusicImportDecision) -> NewTrackFile {
    let file = &decision.file;
    NewTrackFile {
        album_id: None,
        path: file.path.clone(),
        size: file.size,
        modified: file.modified,
        original_file_path: None,
        scene_name: None,
        release_group: None,
        quality_id: file.quality.quality.id,
        revision_version: i16::try_from(file.quality.revision.version).unwrap_or(1),
        revision_real: i16::try_from(file.quality.revision.real).unwrap_or(0),
        revision_is_repack: file.quality.revision.is_repack,
        indexer_flags: 0,
        media_info: file.media_info.to_json(),
        track_ids: Vec::new(),
    }
}

/// Lidarr's check for missing artist folders when artists are scanned:
/// made with "Create empty artist folders" unless "Delete empty folders"
/// would remove them again.
async fn create_missing_artist_folders(
    pool: &PgPool,
    artists: &[music::ArtistJudgeRow],
) -> Result<(), sqlx::Error> {
    if artists.is_empty() {
        return Ok(());
    }
    let media = crate::media_settings::media_management(pool).await?;
    let create = crate::media_settings::music_media_management(pool)
        .await?
        .create_empty_artist_folders
        && !media.delete_empty_folders;
    let paths: Vec<PathBuf> = artists
        .iter()
        .map(|artist| PathBuf::from(&artist.path))
        .collect();
    // Dry run (D178): missing artist folders are planned, not made.
    if crate::dry_run::active() {
        for (artist, path) in artists.iter().zip(&paths) {
            if create && !tokio::fs::try_exists(path).await.unwrap_or(true) {
                crate::dry_run::plan_paths(
                    pool,
                    denkeeper_profiles::Library::Music,
                    crate::dry_run::PlannedKind::CreateFolder,
                    &artist.name,
                    path,
                    std::path::Path::new(""),
                )
                .await;
            }
        }
        return Ok(());
    }
    crate::blocking::run("create artist folders", move || {
        for path in paths.iter().filter(|path| !path.is_dir()) {
            if create {
                if let Err(error) = std::fs::create_dir_all(path) {
                    tracing::warn!(path = %path.display(), %error, "artist folder not created");
                }
            } else {
                tracing::debug!(path = %path.display(), "artist folder doesn't exist");
            }
        }
    })
    .await;
    Ok(())
}

/// Queues `RescanFolders` (Lidarr's `RescanFoldersCommand` as its
/// services push it): `folders` (every music root folder when none), the
/// filter, whether new artists may be added and the artists scanned.
///
/// # Errors
/// The database's.
pub async fn queue_rescan(
    connection: &mut sqlx::PgConnection,
    folders: Option<&[String]>,
    filter: FilterFiles,
    add_new_artists: bool,
    artist_ids: Option<&[i32]>,
) -> Result<(), sqlx::Error> {
    let body = json!({
        "folders": folders,
        "filter": filter,
        "addNewArtists": add_new_artists,
        "artistIds": artist_ids,
    });
    let mut command = crate::command_queue::queued(command_names::RESCAN_FOLDERS, body);
    command.flags.requires_disk_access = true;
    denkeeper_db::commands::push_in(connection, &command).await?;
    Ok(())
}

/// Lidarr's `AlbumEditedService`: once an album's monitored release
/// changes (or any release becomes acceptable), its files lose their
/// tracks and the artist's folder is scanned for them again, in one
/// transaction.
///
/// # Errors
/// The database's.
pub async fn rescan_album_files(pool: &PgPool, album_id: i32) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    if let Some(path) = music::unlink_album_track_files(&mut transaction, album_id).await? {
        queue_rescan(
            &mut transaction,
            Some(&[path]),
            FilterFiles::Matched,
            false,
            None,
        )
        .await?;
    }
    transaction.commit().await
}

/// The `RescanFolders` command.
///
/// # Errors
/// Its arguments unreadable, or the database's.
pub async fn rescan_folders(
    pool: &PgPool,
    folders: &Folders,
    command: &Command,
) -> Result<Option<String>, String> {
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RescanFoldersArguments>(command.body.clone())
            .map_err(|error| format!("Invalid RescanFolders arguments: {error}"))?;
    let outcome = scan(pool, folders, &arguments)
        .await
        .map_err(|error| format!("Database error: {error}"))?;
    Ok(Some(format!(
        "{} track files imported, {} unmapped, {} updated, {} removed",
        outcome.imported, outcome.unmapped, outcome.updated, outcome.removed
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_files_are_filtered_as_lidarrs() {
        let now = Utc::now();
        let row = |path: &str, tracks: Vec<i32>| TrackFileRow {
            id: 1,
            artist_id: None,
            album_id: None,
            path: path.to_owned(),
            size: 10,
            modified: now,
            date_added: now,
            original_file_path: None,
            scene_name: None,
            release_group: None,
            quality_id: 0,
            revision_version: 1,
            revision_real: 0,
            revision_is_repack: false,
            indexer_flags: 0,
            media_info: serde_json::json!({}),
            track_ids: tracks,
        };
        let known = [
            row("/m/a.flac", vec![1]),
            row("/m/b.flac", Vec::new()),
            row("/m/c.flac", vec![2]),
        ];
        let disk = [
            (PathBuf::from("/m/a.flac"), 10, now),
            (PathBuf::from("/m/b.flac"), 10, now),
            (PathBuf::from("/m/c.flac"), 11, now),
            (PathBuf::from("/m/d.flac"), 10, now),
        ];
        let names = |filter| -> Vec<String> {
            changed_files(&disk, &known, filter)
                .iter()
                .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        assert_eq!(names(FilterFiles::Known), ["c.flac", "d.flac"]);
        assert_eq!(names(FilterFiles::Matched), ["b.flac", "c.flac", "d.flac"]);
        assert_eq!(names(FilterFiles::None).len(), 4);
    }
}

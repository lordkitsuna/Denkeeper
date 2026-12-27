//! Lidarr's manual import, listing and reprocessing (its
//! `ManualImportService.GetMediaFiles` and `UpdateItems`; D177): the
//! audio of a folder, a file or a download decided as an import would,
//! and files the user matched by hand decided again.

use std::path::{Path, PathBuf};

use chrono::Datelike;
use denkeeper_db::commands::{Command, CommandError, HandlerResult};
use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::music;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_matching::music_distance::FileTrackInfo;
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_quality_parser::MusicQualityModel;
use denkeeper_parser::music_title_parser::parse_album_title;
use denkeeper_profiles::Library;
use serde::Deserialize;
use serde_json::Value;

use crate::folders::Folders;
use crate::import::source_folder::delete_music_folder_if_done;
use crate::music_import::audio_tag::MediaInfo;
use crate::music_import::downloaded_albums_scan::{ImportMode, artist_of};
use crate::music_import::identification::{IdentificationConfig, IdentificationOverrides};
use crate::music_import::music_disk_scan::{FilterFiles, changed_files, known_files};
use crate::music_import::music_import_approved::{
    ImportOptions, ImportedDownload, MusicImportResult, MusicImportResultType,
    import_approved_tracks,
};
use crate::music_import::music_import_decision::{
    DownloadSource, MusicImportDecision, MusicImportFile, MusicImportRequest,
    music_import_decisions, read_music_file,
};
use crate::music_import::music_import_download::{
    all_tracks_imported, import_settings, mark_imported,
};

/// A file offered for import (Lidarr's `ManualImportItem`).
#[derive(Debug, Clone, PartialEq)]
pub struct MusicManualItem {
    pub path: String,
    /// Bytes.
    pub size: i64,
    pub download_id: Option<String>,
    pub artist_id: Option<i32>,
    pub album_id: Option<i32>,
    pub release_id: Option<i32>,
    pub track_ids: Vec<i32>,
    pub quality: MusicQualityModel,
    pub release_group: Option<String>,
    pub indexer_flags: i32,
    /// Empty when the file can be imported.
    pub rejections: Vec<String>,
    /// What the file's tags read (Lidarr's `Tags`), with its media info;
    /// none for a file sent back by the user.
    pub tags: Option<(FileTrackInfo, MediaInfo)>,
    /// A library file of the album, listed beside the new ones.
    pub additional_file: bool,
    pub replace_existing_files: bool,
    pub disable_release_switching: bool,
}

impl MusicManualItem {
    /// Lidarr's `MapItem`.
    fn of(
        decision: &MusicImportDecision,
        download_id: Option<&str>,
        replace_existing_files: bool,
        disable_release_switching: bool,
    ) -> Self {
        let file = &decision.file;
        Self {
            path: file.path.clone(),
            size: file.size,
            download_id: download_id.map(str::to_owned),
            artist_id: decision.artist_id,
            album_id: decision.album_id,
            release_id: decision.release_id,
            track_ids: decision.track_ids.clone(),
            quality: file.quality,
            release_group: file.release_group.clone(),
            indexer_flags: 0,
            rejections: decision.rejections.clone(),
            tags: Some((file.info.clone(), file.media_info.clone())),
            additional_file: file.additional,
            replace_existing_files,
            disable_release_switching,
        }
    }

    /// A file listed without decisions (Lidarr's `ProcessDownloadDirectory`
    /// and its "Unable to process file").
    fn bare(path: String, size: i64, download_id: Option<&str>, rejections: Vec<String>) -> Self {
        Self {
            path,
            size,
            download_id: download_id.map(str::to_owned),
            artist_id: None,
            album_id: None,
            release_id: None,
            track_ids: Vec::new(),
            quality: MusicQualityModel {
                quality: MusicQuality::UNKNOWN,
                ..MusicQualityModel::default()
            },
            release_group: None,
            indexer_flags: 0,
            rejections,
            tags: None,
            additional_file: false,
            replace_existing_files: false,
            disable_release_switching: false,
        }
    }
}

/// What `GET /api/v1/manualimport` asks for.
#[derive(Debug, Clone, Default)]
pub struct MusicManualListing {
    pub folder: Option<String>,
    pub download_id: Option<String>,
    pub artist_id: Option<i32>,
    /// Files already recorded and unchanged are left out (Lidarr's
    /// `filterExistingFiles`: `Matched`).
    pub filter_existing_files: bool,
    pub replace_existing_files: bool,
}

/// Above this many files with no artist known, files are listed
/// without being read (Lidarr's limit).
const UNREAD_ABOVE: usize = 100;

/// Lidarr's `GetMediaFiles`: a download's files (by its id), a file's,
/// or a folder's; nothing for a path that isn't there or a download
/// that isn't known.
///
/// # Errors
/// The database's.
pub async fn music_manual_items(
    pool: &PgPool,
    listing: &MusicManualListing,
) -> Result<Vec<MusicManualItem>, sqlx::Error> {
    let download_id = listing
        .download_id
        .as_deref()
        .filter(|id| !id.trim().is_empty());
    let mut tracked = None;
    let mut path = listing.folder.clone().unwrap_or_default();
    if let Some(id) = download_id {
        let Some(found) =
            downloads::tracked_download_by_download_id(pool, Library::Music, id).await?
        else {
            return Ok(Vec::new());
        };
        path.clone_from(&found.view.output_path);
        tracked = Some(found);
    }
    let (is_folder, is_file) = {
        let path = PathBuf::from(&path);
        tokio::task::spawn_blocking(move || (path.is_dir(), path.is_file()))
            .await
            .unwrap_or((false, false))
    };
    let replace = listing.replace_existing_files;
    if is_folder {
        let artist_id = listing.artist_id.filter(|id| *id > 0);
        return folder_items(
            pool,
            &path,
            download_id,
            tracked.as_ref(),
            artist_id,
            listing,
        )
        .await;
    }
    if !is_file {
        return Ok(Vec::new());
    }
    let request = MusicImportRequest {
        identification: IdentificationConfig {
            include_existing: !replace,
            ..IdentificationConfig::default()
        },
        new_download: true,
        ..MusicImportRequest::default()
    };
    let decisions = decide(pool, vec![PathBuf::from(&path)], &request).await?;
    Ok(vec![match decisions.first() {
        Some(decision) => MusicManualItem::of(decision, download_id, replace, false),
        None => {
            let size = std::fs::metadata(&path).map_or(0, |metadata| {
                i64::try_from(metadata.len()).unwrap_or(i64::MAX)
            });
            let mut item = MusicManualItem::bare(
                path,
                size,
                download_id,
                vec!["Unable to process file".to_owned()],
            );
            item.replace_existing_files = replace;
            item
        }
    }])
}

/// Lidarr's `ProcessFolder`: the folder's audio decided with the artist
/// given, named by the folder or the download's; the folder's own files
/// first, then the album's library files that were counted with them.
async fn folder_items(
    pool: &PgPool,
    folder: &str,
    download_id: Option<&str>,
    tracked: Option<&TrackedDownload>,
    artist_id: Option<i32>,
    listing: &MusicManualListing,
) -> Result<Vec<MusicManualItem>, sqlx::Error> {
    let name = Path::new(folder)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut artist_id = match artist_id {
        Some(id) => Some(id),
        None => artist_of(pool, &name).await?,
    };
    if artist_id.is_none() {
        artist_id = tracked.and_then(|tracked| tracked.artist_id);
    }
    let files = {
        let folder = PathBuf::from(folder);
        tokio::task::spawn_blocking(move || {
            crate::import::media_files::list_audio_files(&folder).unwrap_or_default()
        })
        .await
        .unwrap_or_default()
    };
    if artist_id.is_none() && files.len() > UNREAD_ABOVE {
        tracing::warn!(
            folder,
            "unable to determine artist from folder name and found more than 100 files; skipping parsing"
        );
        return Ok(files
            .into_iter()
            .map(|file| {
                MusicManualItem::bare(
                    file.path.to_string_lossy().into_owned(),
                    file.size,
                    None,
                    Vec::new(),
                )
            })
            .collect());
    }
    let filter = if listing.filter_existing_files {
        FilterFiles::Matched
    } else {
        FilterFiles::None
    };
    let on_disk: Vec<_> = files
        .iter()
        .map(|file| {
            (
                file.path.clone(),
                file.size,
                file.modified.unwrap_or_default(),
            )
        })
        .collect();
    let known = known_files(pool, &[PathBuf::from(folder)]).await?;
    let to_read = changed_files(&on_disk, &known, filter);
    let replace = listing.replace_existing_files;
    let request = MusicImportRequest {
        download: tracked.map(|tracked| DownloadSource {
            title: tracked.view.title.clone(),
            download_id: tracked.view.download_id.clone(),
        }),
        folder: parse_album_title(&name),
        overrides: IdentificationOverrides {
            artist_id,
            ..IdentificationOverrides::default()
        },
        identification: IdentificationConfig {
            include_existing: !replace,
            ..IdentificationConfig::default()
        },
        new_download: true,
        ..MusicImportRequest::default()
    };
    let decisions = if to_read.is_empty() {
        Vec::new()
    } else {
        decide(pool, to_read, &request).await?
    };
    let is_listed = |decision: &&MusicImportDecision| {
        files
            .iter()
            .any(|file| file.path == Path::new(&decision.file.path))
    };
    let mut items: Vec<MusicManualItem> = decisions
        .iter()
        .filter(is_listed)
        .map(|decision| MusicManualItem::of(decision, download_id, replace, false))
        .collect();
    items.extend(
        decisions
            .iter()
            .filter(|decision| !is_listed(decision))
            .map(|decision| MusicManualItem::of(decision, None, replace, false)),
    );
    Ok(items)
}

async fn decide(
    pool: &PgPool,
    paths: Vec<PathBuf>,
    request: &MusicImportRequest,
) -> Result<Vec<MusicImportDecision>, sqlx::Error> {
    let settings = import_settings(pool).await?;
    music_import_decisions(pool, paths, request, &settings, chrono::Local::now().year()).await
}

/// A file sent back by the user (Lidarr's `ManualImportUpdateResource`
/// as `UpdateImportItems` reads it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MusicManualUpdate {
    pub path: String,
    pub artist_id: Option<i32>,
    pub album_id: Option<i32>,
    pub release_id: Option<i32>,
    pub quality: Option<MusicQualityModel>,
    pub release_group: Option<String>,
    pub indexer_flags: i32,
    pub download_id: Option<String>,
    pub additional_file: bool,
    pub replace_existing_files: bool,
    pub disable_release_switching: bool,
}

/// Lidarr's `UpdateItems`: the files decided again album by album, as
/// one release with the artist, album and release chosen; what the user
/// set is kept where the decision finds nothing, the album's library
/// files counted with them are listed after.
///
/// # Errors
/// The database's.
pub async fn update_music_manual_items(
    pool: &PgPool,
    updates: &[MusicManualUpdate],
) -> Result<Vec<MusicManualItem>, sqlx::Error> {
    let replace = updates.iter().all(|update| update.replace_existing_files);
    // Lidarr's `GroupBy` on the album: first seen first.
    let mut groups: Vec<(Option<i32>, Vec<&MusicManualUpdate>)> = Vec::new();
    for update in updates.iter().filter(|update| !update.additional_file) {
        match groups
            .iter_mut()
            .find(|(album, _)| *album == update.album_id)
        {
            Some((_, group)) => group.push(update),
            None => groups.push((update.album_id, vec![update])),
        }
    }
    let mut result = Vec::new();
    for (_, group) in groups {
        let first = group[0];
        let request = MusicImportRequest {
            overrides: IdentificationOverrides {
                artist_id: first.artist_id,
                album_id: first.album_id,
                release_id: first.release_id,
            },
            identification: IdentificationConfig {
                single_release: true,
                include_existing: !replace,
            },
            new_download: true,
            ..MusicImportRequest::default()
        };
        let paths = group
            .iter()
            .map(|update| PathBuf::from(&update.path))
            .collect();
        let decisions = decide(pool, paths, &request).await?;
        let mut matched = Vec::new();
        for update in &group {
            let Some(index) = decisions
                .iter()
                .position(|decision| decision.file.path == update.path)
            else {
                continue;
            };
            matched.push(index);
            result.push(updated_item(update, &decisions[index]));
        }
        result.extend(
            decisions
                .iter()
                .enumerate()
                .filter(|(index, _)| !matched.contains(index))
                .map(|(_, decision)| {
                    MusicManualItem::of(decision, None, replace, first.disable_release_switching)
                }),
        );
    }
    Ok(result)
}

/// The user's item with what its new decision found.
fn updated_item(update: &MusicManualUpdate, decision: &MusicImportDecision) -> MusicManualItem {
    let file = &decision.file;
    let quality = match &update.quality {
        Some(quality) if quality.quality != MusicQuality::UNKNOWN => *quality,
        _ => file.quality,
    };
    let release_group = update
        .release_group
        .clone()
        .filter(|group| !group.trim().is_empty())
        .or_else(|| file.release_group.clone());
    MusicManualItem {
        path: update.path.clone(),
        size: file.size,
        download_id: update.download_id.clone(),
        artist_id: decision.artist_id.or(update.artist_id),
        album_id: decision.album_id.or(update.album_id),
        release_id: if decision.album_id.is_some() {
            decision.release_id
        } else {
            update.release_id
        },
        track_ids: decision.track_ids.clone(),
        quality,
        release_group,
        indexer_flags: update.indexer_flags,
        rejections: decision.rejections.clone(),
        tags: None,
        additional_file: update.additional_file,
        replace_existing_files: update.replace_existing_files,
        disable_release_switching: update.disable_release_switching,
    }
}

/// One file of Lidarr's `ManualImportCommand` (its `ManualImportFile`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CommandFile {
    path: String,
    artist_id: i32,
    album_id: i32,
    album_release_id: i32,
    track_ids: Vec<i32>,
    quality: Option<CommandQuality>,
    release_group: Option<String>,
    indexer_flags: i32,
    download_id: Option<String>,
    disable_release_switching: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CommandQuality {
    quality: CommandQualityId,
    revision: Option<CommandRevision>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CommandQualityId {
    id: i32,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CommandRevision {
    version: i32,
    real: i32,
    is_repack: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CommandBody {
    files: Vec<CommandFile>,
    /// Lidarr's `ImportMode`: `auto`, `move` or `copy`.
    import_mode: Option<String>,
    replace_existing_files: bool,
}

/// Whether a `ManualImport` body is Lidarr's: its files name an artist
/// or an album release, not a series or a movie.
#[must_use]
pub fn is_music_import(body: &Value) -> bool {
    let files = body
        .as_object()
        .and_then(|body| {
            body.iter()
                .find(|(key, _)| key.eq_ignore_ascii_case("files"))
                .map(|(_, files)| files)
        })
        .and_then(Value::as_array);
    let named = |file: &Value, field: &str| {
        file.as_object().is_some_and(|file| {
            file.iter().any(|(key, value)| {
                key.eq_ignore_ascii_case(field) && value.as_i64().is_some_and(|id| id != 0)
            })
        })
    };
    files.is_some_and(|files| {
        files.iter().any(|file| {
            (named(file, "artistId") || named(file, "albumReleaseId"))
                && !named(file, "seriesId")
                && !named(file, "movieId")
        })
    })
}

/// Lidarr's `ManualImportService.Execute`: each album's files imported
/// as the user matched them (their tags read again; one under the
/// artist's folder is an existing file), with the download they came
/// from; a download whose tracks all came in is imported, its folder
/// deleted once nothing worth keeping is left.
///
/// # Errors
/// Its arguments unreadable, or the database's.
pub async fn run_music_manual_import(
    pool: &PgPool,
    folders: &Folders,
    command: &Command,
) -> HandlerResult {
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let body = denkeeper_api::case_insensitive::from_value::<CommandBody>(command.body.clone())
        .map_err(|error| CommandError::new(format!("Invalid ManualImport arguments: {error}")))?;
    let mode = ImportMode::read(body.import_mode.as_deref());
    let media = crate::media_settings::media_management(pool)
        .await
        .map_err(database)?;
    let hardlinks_only = crate::media_settings::hardlinks_only(pool)
        .await
        .map_err(database)?;
    let roots = music::music_root_folders(pool).await.map_err(database)?;
    // Lidarr's `GroupBy` on the album: first seen first.
    let mut albums: Vec<(i32, Vec<&CommandFile>)> = Vec::new();
    for file in &body.files {
        match albums.iter_mut().find(|(album, _)| *album == file.album_id) {
            Some((_, group)) => group.push(file),
            None => albums.push((file.album_id, vec![file])),
        }
    }
    let mut imported = 0;
    let mut by_download: Vec<(TrackedDownload, Vec<MusicImportResult>)> = Vec::new();
    for (album_id, files) in albums {
        if files[0].disable_release_switching {
            music::set_album_any_release_ok(pool, album_id, false)
                .await
                .map_err(database)?;
        }
        let mut decisions = Vec::new();
        for file in &files {
            decisions.push(
                command_decision(pool, file, &roots)
                    .await
                    .map_err(database)?,
            );
        }
        let download_id = files
            .iter()
            .filter_map(|file| file.download_id.as_deref())
            .find(|id| !id.trim().is_empty());
        let tracked = match download_id {
            Some(id) => downloads::tracked_download_by_download_id(pool, Library::Music, id)
                .await
                .map_err(database)?,
            None => None,
        };
        let client = match &tracked {
            Some(tracked) => downloads::download_client(pool, tracked.download_client_id)
                .await
                .map_err(database)?
                .map(|client| (client.definition.name, client.definition.implementation)),
            None => None,
        };
        let output = tracked
            .as_ref()
            .map(|tracked| PathBuf::from(&tracked.view.output_path));
        let options = ImportOptions {
            replace_existing: body.replace_existing_files,
            download: tracked.as_ref().map(|tracked| ImportedDownload {
                download_id: &tracked.view.download_id,
                client_name: client.as_ref().map(|client| client.0.as_str()),
                client_type: client.as_ref().map(|client| client.1.as_str()),
                output_path: output.as_deref(),
            }),
            mode: mode
                .transfer(tracked.as_ref(), media.copy_using_hardlinks)
                .strict(hardlinks_only),
            folder: None,
            cut_tracks: &[],
            always_rename: false,
            folders,
        };
        let results = import_approved_tracks(pool, decisions, &options)
            .await
            .map_err(database)?;
        imported += results
            .iter()
            .filter(|result| result.result_type() == MusicImportResultType::Imported)
            .count();
        if let Some(tracked) = tracked {
            match by_download
                .iter_mut()
                .find(|(known, _)| known.id == tracked.id)
            {
                Some((_, known)) => known.extend(results),
                None => by_download.push((tracked, results)),
            }
        }
    }
    for (tracked, results) in &by_download {
        finish_download(pool, tracked, results)
            .await
            .map_err(database)?;
    }
    Ok(Some(format!("Imported {imported} track file(s)")))
}

/// The decision Lidarr builds for a file the user matched: approved,
/// unless the artist's folder is in no music root folder (or the artist,
/// album or release isn't there).
async fn command_decision(
    pool: &PgPool,
    file: &CommandFile,
    roots: &[music::MusicRootFolder],
) -> Result<MusicImportDecision, sqlx::Error> {
    let read = {
        let path = PathBuf::from(&file.path);
        tokio::task::spawn_blocking(move || read_music_file(&path))
            .await
            .ok()
            .flatten()
    };
    let artist = music::artist_judge_row(pool, file.artist_id).await?;
    let mut rejections = Vec::new();
    let mut music_file = read.unwrap_or_else(|| {
        rejections.push("Unexpected error processing file".to_owned());
        MusicImportFile {
            path: file.path.clone(),
            size: 0,
            modified: chrono::Utc::now(),
            info: FileTrackInfo::default(),
            quality: MusicQualityModel::default(),
            media_info: MediaInfo::default(),
            release_group: None,
            scene_name: None,
            existing: false,
            additional: false,
        }
    });
    match &artist {
        Some(artist) => {
            music_file.existing = Path::new(&file.path).starts_with(&artist.path);
            if !roots
                .iter()
                .any(|root| Path::new(&artist.path).starts_with(&root.path))
            {
                tracing::warn!(path = %artist.path, "destination artist folder not in a root folder, skipping import");
                rejections.push(format!(
                    "Destination artist folder {} is not in a Root Folder",
                    artist.path
                ));
            }
        }
        None => rejections.push(format!("Artist {} doesn't exist", file.artist_id)),
    }
    if let Some(quality) = &file.quality {
        music_file.quality = MusicQualityModel {
            quality: MusicQuality::find_by_id(quality.quality.id).unwrap_or(MusicQuality::UNKNOWN),
            ..MusicQualityModel::default()
        };
        if let Some(revision) = &quality.revision {
            music_file.quality.revision.version = revision.version;
            music_file.quality.revision.real = revision.real;
            music_file.quality.revision.is_repack = revision.is_repack;
        }
    }
    music_file.release_group = file
        .release_group
        .clone()
        .filter(|group| !group.trim().is_empty());
    Ok(MusicImportDecision {
        file: music_file,
        artist_id: artist.map(|artist| artist.id),
        album_id: Some(file.album_id).filter(|id| *id > 0),
        release_id: Some(file.album_release_id).filter(|id| *id > 0),
        track_ids: file.track_ids.clone(),
        distance: None,
        rejections,
    })
}

/// After a download's files came in by hand: its folder deleted when
/// nothing worth keeping is left and its client lets files go, and the
/// download imported once all its tracks came in (Lidarr's
/// `allTracksImported`; no history fallback here).
async fn finish_download(
    pool: &PgPool,
    tracked: &TrackedDownload,
    results: &[MusicImportResult],
) -> Result<(), sqlx::Error> {
    let output = PathBuf::from(&tracked.view.output_path);
    if tracked.view.can_move_files {
        delete_music_folder_if_done(pool, &output).await?;
    }
    if all_tracks_imported(pool, tracked, results).await? {
        mark_imported(pool, tracked).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_music_import_names_an_artist_or_a_release() {
        let body = |file: Value| json!({"files": [file]});
        assert!(
            is_music_import(&body(json!({"path": "/a.flac", "artistId": 3}))),
            "a file naming an artist is a music import"
        );
        assert!(
            is_music_import(&json!({"Files": [{"AlbumReleaseId": 9}]})),
            "a file naming a release is a music import, in any letter case"
        );
        assert!(
            !is_music_import(&body(json!({"seriesId": 1, "episodeIds": [2]}))),
            "a file naming a series and episodes is no music import"
        );
        assert!(
            !is_music_import(&body(json!({"movieId": 1}))),
            "a file naming a movie is no music import"
        );
        assert!(
            !is_music_import(&body(json!({"artistId": 0}))),
            "artist 0 names no artist"
        );
    }
}

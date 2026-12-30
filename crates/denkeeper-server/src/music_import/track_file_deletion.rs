//! Deleting track files (Lidarr's `MediaFileDeletionService`; D177): the
//! file to the recycle bin, its record with `trackFileDeleted` history for
//! each of its tracks, then folders left empty.

use std::fs;
use std::path::{Path, PathBuf};

use denkeeper_db::music::{
    self, ArtistView, MusicExtraFile, MusicHistoryEvent, NewMusicHistory, TrackFileRow,
};
use denkeeper_db::sqlx::{self, Connection, PgConnection, PgPool};
use serde_json::{Map, Value};

use crate::import::file_attributes::remove_empty_subfolders;
use crate::import::recycle_bin::recycle_file;
use crate::music_import::music_extras::recycle_extras_of_deleted;
use crate::music_import::music_import_approved::recycle_subfolder;
use crate::music_search::music_grab::music_flag_names;

/// Why files weren't deleted.
#[derive(Debug, thiserror::Error)]
pub enum DeleteTrackFileError {
    /// The artist's root folder is missing or empty (Lidarr's 409).
    #[error("{0}")]
    RootFolder(String),
    /// The file couldn't be removed from disk (Lidarr's 500).
    #[error("Unable to delete track file")]
    Disk,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("a blocking task failed: {0}")]
    Task(#[from] tokio::task::JoinError),
}

/// Where Lidarr recycles a file of no artist.
const UNMAPPED_FILES: &str = "Unmapped_Files";

/// Lidarr's `DeleteTrackFile(artist, trackFile)` for each file of an
/// artist, `DeleteTrackFile(trackFile, "Unmapped_Files")` for the others:
/// the folder holding the artist's folder must be there and hold folders
/// (409 otherwise, a guard against an unmounted disk); the file goes from
/// disk when it is there (500 when it can't), then its record either way
/// (with reason `Manual`). With "Delete Empty Folders" on, an artist folder
/// left without files goes, else the empty folders under the file's.
///
/// # Errors
/// As above, and the database's.
pub async fn delete_track_files(
    pool: &PgPool,
    files: &[TrackFileRow],
) -> Result<(), DeleteTrackFileError> {
    // Waits for an import, rename or move in progress, which may be
    // replacing this very file (D181; the audit's J4).
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    let media = crate::media_settings::media_management(pool).await?;
    // Only the files' artists (D182), not the library's with statistics.
    let mut ids: Vec<i32> = files.iter().filter_map(|file| file.artist_id).collect();
    ids.sort_unstable();
    ids.dedup();
    let artists = music::artist_views_of(pool, &ids).await?;
    for file in files {
        let artist = file
            .album_id
            .and(file.artist_id)
            .and_then(|id| artists.iter().find(|artist| artist.id == id));
        let subfolder = match artist {
            Some(artist) => match artist_subfolder(artist, &file.path).await? {
                Some(subfolder) => subfolder,
                None if crate::dry_run::active() => {
                    // Planned (D178): the row stays, as every deleted
                    // file's does in the mode.
                    crate::dry_run::plan_paths(
                        pool,
                        denkeeper_profiles::Library::Music,
                        crate::dry_run::PlannedKind::DeleteFile,
                        &artist.name,
                        Path::new(&file.path),
                        Path::new(&media.recycle_bin),
                    )
                    .await;
                    continue;
                }
                None => {
                    // The artist's folder is gone: only the record goes.
                    let extras = forget(pool, file, "Manual").await?;
                    recycle_extras_of_deleted(&media.recycle_bin, extras).await;
                    continue;
                }
            },
            None => UNMAPPED_FILES.to_owned(),
        };
        let path = PathBuf::from(&file.path);
        if crate::dry_run::active() {
            // Planned (D178): the file and its row stay.
            crate::dry_run::plan_paths(
                pool,
                denkeeper_profiles::Library::Music,
                crate::dry_run::PlannedKind::DeleteFile,
                artist.map_or("", |artist| artist.name.as_str()),
                &path,
                Path::new(&media.recycle_bin),
            )
            .await;
            continue;
        }
        let bin = media.recycle_bin.clone();
        let target = path.clone();
        let removed = tokio::task::spawn_blocking(move || {
            if target.is_file() {
                recycle_file(&bin, &target, &subfolder).map(|()| true)
            } else {
                Ok(false)
            }
        })
        .await?;
        match removed {
            Ok(true) => tracing::info!(path = %path.display(), "track file deleted"),
            Ok(false) => {}
            Err(error) => {
                tracing::error!(path = %path.display(), %error, "unable to delete track file");
                return Err(DeleteTrackFileError::Disk);
            }
        }
        let extras = forget(pool, file, "Manual").await?;
        recycle_extras_of_deleted(&media.recycle_bin, extras).await;
        if let Some(artist) = artist.filter(|_| media.delete_empty_folders) {
            let artist_path = PathBuf::from(&artist.path);
            let album_folder = path.parent().map(Path::to_path_buf);
            crate::blocking::run("remove empty music folders", move || {
                remove_empty_music_folders(&artist_path, album_folder.as_deref());
            })
            .await;
        }
    }
    Ok(())
}

/// The folder under the recycle bin a file of `artist` goes to: the
/// file's folder relative to the folder holding the artist's (Lidarr's
/// subfolder); `None` when the artist's folder is gone.
async fn artist_subfolder(
    artist: &ArtistView,
    file: &str,
) -> Result<Option<String>, DeleteTrackFileError> {
    let artist_path = PathBuf::from(&artist.path);
    let root = artist_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let checked = root.clone();
    let folder = artist_path.clone();
    let (problem, artist_folder) =
        tokio::task::spawn_blocking(move || (root_folder_problem(&checked), folder.is_dir()))
            .await?;
    if let Some(problem) = problem {
        let root = root.display();
        tracing::warn!(root = %root, problem, "not deleting track files");
        return Err(DeleteTrackFileError::RootFolder(format!(
            "Artist's root folder ({root}) {problem}."
        )));
    }
    if !artist_folder {
        return Ok(None);
    }
    Ok(Some(bin_subfolder(&root, file)))
}

/// `file`'s folder relative to `root`; for a file outside `root`, its
/// folder's name alone, as an import's replaced files, so it goes into
/// the bin rather than back into its own folder.
fn bin_subfolder(root: &Path, file: &str) -> String {
    recycle_subfolder(Path::new(file).parent().unwrap_or(Path::new("")), root)
}

/// Why the folder can't be trusted, in Lidarr's words.
fn root_folder_problem(root: &Path) -> Option<&'static str> {
    if !root.is_dir() {
        return Some("doesn't exist");
    }
    let has_folders = fs::read_dir(root).is_ok_and(|entries| {
        entries
            .filter_map(Result::ok)
            .any(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
    });
    (!has_folders).then_some("is empty")
}

/// The file's record goes, its tracks left without a file, with Lidarr's
/// `trackFileDeleted` history for each of them, in one transaction;
/// `reason` is its `DeleteMediaFileReason`. Its extras, to recycle.
async fn forget(
    pool: &PgPool,
    file: &TrackFileRow,
    reason: &str,
) -> Result<Vec<MusicExtraFile>, DeleteTrackFileError> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let extras = record_deleted(&mut transaction, file, reason).await?;
    transaction.commit().await?;
    Ok(extras)
}

/// The file's record goes, its tracks left without a file, with Lidarr's
/// `trackFileDeleted` history for each of them, in the caller's
/// transaction; `reason` is its `DeleteMediaFileReason`. Nothing when
/// the record is already gone. Its extras' records go with it; they are
/// returned for the caller to recycle once committed (Lidarr's
/// `ExtraFileService` on `TrackFileDeletedEvent`).
///
/// # Errors
/// The database's.
pub(crate) async fn record_deleted(
    connection: &mut PgConnection,
    file: &TrackFileRow,
    reason: &str,
) -> Result<Vec<MusicExtraFile>, sqlx::Error> {
    let extras = music::music_extra_files(&mut *connection, None, &[file.id]).await?;
    if music::delete_track_files(&mut *connection, &[file.id]).await? == 0 {
        return Ok(Vec::new());
    }
    if let Some(artist_id) = file.artist_id {
        let mut data = Map::new();
        data.insert("reason".to_owned(), Value::from(reason));
        if let Some(group) = &file.release_group {
            data.insert("releaseGroup".to_owned(), Value::from(group.as_str()));
        }
        data.insert("size".to_owned(), Value::from(file.size.to_string()));
        data.insert(
            "indexerFlags".to_owned(),
            Value::from(music_flag_names(file.indexer_flags)),
        );
        let data = Value::Object(data);
        for track_id in &file.track_ids {
            NewMusicHistory {
                artist_id,
                album_id: file.album_id,
                track_id: Some(*track_id),
                event_type: MusicHistoryEvent::TrackFileDeleted,
                quality_id: file.quality_id,
                revision_version: file.revision_version,
                revision_real: file.revision_real,
                revision_is_repack: file.revision_is_repack,
                source_title: file.path.clone(),
                download_id: None,
                data: data.clone(),
            }
            .insert(&mut *connection)
            .await?;
        }
    }
    Ok(extras)
}

/// Lidarr's "Delete Empty Folders" after files are deleted: an artist
/// folder without a file at any depth goes whole; else the empty folders
/// under the album's folder. Folders go bottom-up, each only while empty
/// (`remove_dir` refuses one that isn't), so a file an import places
/// there meanwhile stays with its folders. Blocking.
pub fn remove_empty_music_folders(artist_path: &Path, album_folder: Option<&Path>) {
    if crate::dry_run::active() {
        return;
    }
    if !artist_path.is_dir() {
        return;
    }
    if !has_files(artist_path) {
        remove_artist_folder(artist_path);
    } else if let Some(folder) = album_folder.filter(|folder| folder.is_dir() && !has_files(folder))
    {
        remove_empty_subfolders(folder);
    }
}

/// The artist folder found without files: its folders bottom-up, then
/// itself, each only while empty.
fn remove_artist_folder(artist_path: &Path) {
    remove_empty_subfolders(artist_path);
    if let Err(error) = fs::remove_dir(artist_path) {
        tracing::warn!(path = %artist_path.display(), %error, "unable to delete empty artist folder");
    }
}

/// A file anywhere under `folder`; true when a folder can't be read, so
/// nothing is deleted on doubt.
fn has_files(folder: &Path) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return true;
    };
    entries.into_iter().any(|entry| {
        let Ok(entry) = entry else {
            return true;
        };
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => has_files(&entry.path()),
            _ => true,
        }
    })
}

/// Lidarr's `AlbumDeletedEvent` with files: each file of the deleted album
/// to the recycle bin (no subfolder), then the folders left empty when the
/// settings say so. Blocking; failures are logged.
pub fn recycle_album_files(
    bin: &str,
    paths: &[String],
    artist_path: &Path,
    delete_empty_folders: bool,
) {
    for path in paths {
        let path = Path::new(path);
        if !path.is_file() {
            continue;
        }
        match recycle_file(bin, path, "") {
            Ok(()) => tracing::info!(path = %path.display(), "track file deleted"),
            Err(error) => {
                tracing::error!(path = %path.display(), %error, "unable to delete track file");
            }
        }
    }
    if delete_empty_folders {
        let album_folder = paths
            .first()
            .and_then(|path| Path::new(path).parent())
            .map(Path::to_path_buf);
        remove_empty_music_folders(artist_path, album_folder.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_artist_folder_without_files_goes_whole() {
        let dir = tempfile::tempdir().unwrap();
        let artist = dir.path().join("Artist");
        fs::create_dir_all(artist.join("Album/CD1")).unwrap();
        remove_empty_music_folders(&artist, Some(&artist.join("Album")));
        assert!(
            !artist.exists(),
            "an artist folder left with no files goes whole"
        );
    }

    #[test]
    fn a_file_outside_the_root_goes_into_the_bin() {
        let root = Path::new("/music");
        assert_eq!(
            bin_subfolder(root, "/music/Artist/Album/01.flac"),
            "Artist/Album"
        );
        assert_eq!(bin_subfolder(root, "/elsewhere/Album/01.flac"), "Album");
        assert_eq!(bin_subfolder(root, "/01.flac"), "");

        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let outside = dir.path().join("elsewhere/Album/01.flac");
        fs::create_dir_all(outside.parent().unwrap()).unwrap();
        fs::write(&outside, b"x").unwrap();
        let subfolder = bin_subfolder(Path::new("/music"), &outside.to_string_lossy());
        recycle_file(&bin.to_string_lossy(), &outside, &subfolder).unwrap();
        assert!(!outside.exists(), "the file left its folder");
        assert!(
            !dir.path().join("elsewhere/Album/01_2.flac").exists(),
            "not renamed in place"
        );
        assert!(bin.join("Album/01.flac").is_file(), "in the bin");
    }

    #[test]
    fn an_artist_folder_goes_only_folder_by_folder_while_empty() {
        let dir = tempfile::tempdir().unwrap();
        let artist = dir.path().join("Artist");
        fs::create_dir_all(artist.join("Album/CD1")).unwrap();
        fs::create_dir_all(artist.join("Album/CD2")).unwrap();
        // An import placed a file after the folder was found without any.
        fs::write(artist.join("Album/CD2/01.flac"), b"x").unwrap();
        remove_artist_folder(&artist);
        assert!(
            artist.join("Album/CD2/01.flac").is_file(),
            "the placed file stays"
        );
        assert!(!artist.join("Album/CD1").exists(), "the empty folder goes");
    }

    #[test]
    fn only_empty_folders_under_the_album_go_when_the_artist_has_files() {
        let dir = tempfile::tempdir().unwrap();
        let artist = dir.path().join("Artist");
        fs::create_dir_all(artist.join("Album/CD1")).unwrap();
        fs::create_dir_all(artist.join("Other")).unwrap();
        fs::write(artist.join("Other/01.flac"), b"x").unwrap();
        remove_empty_music_folders(&artist, Some(&artist.join("Album")));
        assert!(
            artist.join("Album").is_dir(),
            "the album folder stays while the artist has files"
        );
        assert!(
            !artist.join("Album/CD1").exists(),
            "an empty folder under the album goes"
        );
        assert!(
            artist.join("Other/01.flac").is_file(),
            "the artist's other files stay"
        );
    }
}

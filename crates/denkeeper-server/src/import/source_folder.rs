//! Deleting a download's folder once its episodes are imported (upstream's
//! `DownloadedEpisodesImportService.ShouldDeleteFolder` and the deletes
//! after `ManualImport` and `DownloadedEpisodesScan`; D89), and Lidarr's
//! after `DownloadedAlbumsScan` (D177).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_parser::title_parser::parse_title;

use crate::import::media_files::{is_audio, is_sample, is_video};

/// Upstream keeps a folder holding a `.rar` larger than this.
const LARGEST_LEFT_RAR: u64 = 10 * 1024 * 1024;

/// Blocking: every file under `folder`, with no folder left out (upstream's
/// check lists the videos without the scan's exclusions).
fn all_files(folder: &Path) -> io::Result<Vec<(PathBuf, String, u64)>> {
    let mut files = Vec::new();
    let mut folders = vec![(folder.to_path_buf(), String::new())];
    while let Some((current, prefix)) = folders.pop() {
        for entry in fs::read_dir(&current)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push((entry.path(), relative));
            } else if kind.is_file() {
                files.push((entry.path(), relative, entry.metadata()?.len()));
            }
        }
    }
    Ok(files)
}

/// Upstream's `ShouldDeleteFolder`: every video left is a sample whose
/// name parses, and no `.rar` over 10 MB is left. `false` when the folder
/// can't be read.
#[must_use]
pub fn should_delete_folder(folder: &Path) -> bool {
    let files = match all_files(folder) {
        Ok(files) => files,
        Err(error) => {
            tracing::debug!(folder = %folder.display(), %error, "unable to tell whether the folder should be removed");
            return false;
        }
    };
    for (path, relative, _) in files.iter().filter(|(path, _, _)| is_video(path)) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(parsed) = parse_title(&name) else {
            tracing::warn!(file = %path.display(), "unable to parse file on import");
            return false;
        };
        if !is_sample(relative, parsed.is_possible_special_episode()) {
            tracing::warn!(file = %path.display(), "non-sample file detected");
            return false;
        }
    }
    !has_large_rar(folder, &files)
}

/// A `.rar` over 10 MB is among `files`, which needs a manual cleanup.
fn has_large_rar(folder: &Path, files: &[(PathBuf, String, u64)]) -> bool {
    let large_rar = files.iter().any(|(path, _, size)| {
        *size > LARGEST_LEFT_RAR
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("rar"))
    });
    if large_rar {
        tracing::warn!(folder = %folder.display(), "RAR file detected, will require manual cleanup");
    }
    large_rar
}

/// Every library's root folders and series, movie and artist folders: a
/// video import's check looks only at videos and a music import's only
/// at audio, so each must also keep clear of the other libraries.
async fn library_folders(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    let mut folders = crate::import::series_folder::all_root_folders(pool).await?;
    folders.extend(crate::import::series_folder::folders_in_use(pool).await?);
    Ok(folders)
}

/// A folder that is, holds or sits inside a root or series folder is never
/// deleted, whatever the download says (a guard upstream gets from
/// refusing to import from series folders).
fn guarded(folder: &Path, library_folders: &[String]) -> bool {
    library_folders.iter().any(|kept| {
        let kept = Path::new(kept);
        folder.starts_with(kept) || kept.starts_with(folder)
    })
}

/// Deletes `folder` and everything in it when [`should_delete_folder`]
/// allows and it isn't a library folder. Whether it was deleted.
///
/// # Errors
/// The database's.
pub async fn delete_if_done(pool: &PgPool, folder: &Path) -> Result<bool, sqlx::Error> {
    // Only after an import, which dry run mode (D178) plans instead.
    if crate::dry_run::active() {
        return Ok(false);
    }
    Ok(delete_folder(folder, library_folders(pool).await?, should_delete_folder).await)
}

/// Lidarr's `ShouldDeleteFolder`: no audio file is left and no `.rar`
/// over 10 MB. `false` when the folder can't be read.
#[must_use]
pub fn should_delete_music_folder(folder: &Path) -> bool {
    let files = match all_files(folder) {
        Ok(files) => files,
        Err(error) => {
            tracing::debug!(folder = %folder.display(), %error, "unable to tell whether the folder should be removed");
            return false;
        }
    };
    if let Some((path, _, _)) = files.iter().find(|(path, _, _)| is_audio(path)) {
        tracing::warn!(file = %path.display(), "audio file detected");
        return false;
    }
    !has_large_rar(folder, &files)
}

/// [`delete_if_done`] after a music import: by
/// [`should_delete_music_folder`], never a music root or artist folder.
///
/// # Errors
/// The database's.
pub async fn delete_music_folder_if_done(
    pool: &PgPool,
    folder: &Path,
) -> Result<bool, sqlx::Error> {
    // Only after an import, which dry run mode (D178) plans instead.
    if crate::dry_run::active() {
        return Ok(false);
    }
    Ok(delete_folder(
        folder,
        library_folders(pool).await?,
        should_delete_music_folder,
    )
    .await)
}

/// Deletes `folder` and everything in it when `should` allows and it
/// isn't one of `library_folders`. Whether it was deleted.
async fn delete_folder(
    folder: &Path,
    library_folders: Vec<String>,
    should: fn(&Path) -> bool,
) -> bool {
    let folder = folder.to_path_buf();
    tokio::task::spawn_blocking(move || {
        if !folder.is_dir() || guarded(&folder, &library_folders) || !should(&folder) {
            return false;
        }
        match fs::remove_dir_all(&folder) {
            Ok(()) => {
                tracing::info!(folder = %folder.display(), "deleted folder after importing valid files");
                true
            }
            Err(error) => {
                tracing::debug!(folder = %folder.display(), %error, "unable to delete folder after importing");
                false
            }
        }
    })
    .await
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_music_folder_goes_without_audio_left() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        fs::write(root.join("cover.jpg"), "x").unwrap();
        fs::write(root.join("album.rar"), "x").unwrap();
        assert!(
            should_delete_music_folder(root),
            "only a small rar and a cover"
        );
        fs::create_dir_all(root.join("CD2")).unwrap();
        fs::write(root.join("CD2/01 Track.flac"), "x").unwrap();
        assert!(!should_delete_music_folder(root), "a track is left");
        assert!(
            !should_delete_music_folder(&root.join("gone")),
            "a folder that is gone is not deleted again"
        );
    }

    #[test]
    fn only_samples_and_small_rars_may_be_left() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        fs::create_dir_all(root.join("Sample")).unwrap();
        fs::write(root.join("Sample/show.s01e01.sample.mkv"), "x").unwrap();
        fs::write(root.join("show.s01e01.nfo"), "x").unwrap();
        fs::write(root.join("show.s01e01.rar"), "x").unwrap();
        assert!(
            should_delete_folder(root),
            "a sample, an nfo and a small rar"
        );
        fs::create_dir_all(root.join("Extras")).unwrap();
        fs::write(root.join("Extras/Show.S01E01.Featurette.mkv"), "x").unwrap();
        assert!(
            !should_delete_folder(root),
            "a video that isn't a sample stays"
        );
        assert!(!should_delete_folder(&root.join("gone")), "unreadable");
    }

    #[test]
    fn library_folders_are_never_deleted() {
        let library = ["/tv".to_owned(), "/tv/Show".to_owned()];
        assert!(
            guarded(Path::new("/tv/Show/Season 1"), &library),
            "a folder inside a series' folder is guarded"
        );
        assert!(
            guarded(Path::new("/"), &library),
            "the system's root is guarded"
        );
        assert!(
            !guarded(Path::new("/downloads/Show.S01E01"), &library),
            "a download folder outside the library is not guarded"
        );
    }
}

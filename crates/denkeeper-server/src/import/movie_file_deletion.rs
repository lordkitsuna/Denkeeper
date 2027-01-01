//! Deleting movie files (Radarr's `MediaFileDeletionService
//! .DeleteMovieFile`; D141): the root folder checked, the file to the
//! recycle bin, its record with `movieFileDeleted` history, then folders
//! left empty; an extra version's file, and the version with it (D186).

use std::path::Path;

use denkeeper_db::movies::{self, MovieFileRow, MovieHistoryEvent, MovieRow, NewMovieHistory};
use denkeeper_db::sqlx::{self, Connection, PgConnection, PgPool};
use serde_json::{Value, json};

use crate::movie_search::movie_specs::flag_names;

/// Why movie files weren't deleted.
#[derive(Debug, thiserror::Error)]
pub enum DeleteMovieFileError {
    /// The movie's root folder is missing or empty (Radarr's 409).
    #[error("{0}")]
    RootFolder(String),
    /// The file couldn't be removed from disk (Radarr's 500).
    #[error("Unable to delete movie file")]
    Disk,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("a blocking task failed: {0}")]
    Task(#[from] tokio::task::JoinError),
}

/// Radarr's `DeleteMovieFile` for each file: the folder holding the
/// movie's folder must be there and hold folders; the file goes from disk
/// when it is there (to the recycle bin when the settings name one, D54),
/// then from the database either way, with history (reason `Manual`);
/// folders left empty go when the settings say so.
///
/// # Errors
/// `RootFolder` when the root folder is missing or empty (likely an
/// unmounted share); `Disk` when a file can't be removed; the database's.
pub async fn delete_files(
    pool: &PgPool,
    files: &[MovieFileRow],
) -> Result<(), DeleteMovieFileError> {
    delete_files_of(pool, files, None).await
}

/// [`delete_files`] for the main files (`version` `None`) or an extra
/// version's file (D186), which has no extras and its own history.
///
/// # Errors
/// As [`delete_files`].
pub async fn delete_files_of(
    pool: &PgPool,
    files: &[MovieFileRow],
    version: Option<i32>,
) -> Result<(), DeleteMovieFileError> {
    // Waits for an import, rename or move in progress, which may be
    // replacing this very file (D181; the audit's J4).
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    // The main files read again under the lock (D262): an import may have
    // replaced one meanwhile, a new row at the same path.
    let fresh;
    let files = match version {
        None => {
            let ids: Vec<i32> = files.iter().map(|file| file.id).collect();
            fresh = movies::movie_files(pool, None, Some(&ids)).await?;
            fresh.as_slice()
        }
        Some(_) => files,
    };
    let media = crate::media_settings::media_management(pool).await?;
    for file in files {
        let Some(movie) = movies::movie(pool, file.movie_id).await? else {
            continue;
        };
        let movie_path = Path::new(&movie.path).to_path_buf();
        check_root(&movie_path).await?;
        let full = movie_path.join(&file.relative_path);
        if crate::dry_run::active() {
            // Planned (D178): the file and its row stay.
            crate::dry_run::plan_paths(
                pool,
                denkeeper_profiles::Library::Movies,
                crate::dry_run::PlannedKind::DeleteFile,
                &movie.title,
                &full,
                Path::new(&media.recycle_bin),
            )
            .await;
            continue;
        }
        let target = full.clone();
        let bin = media.recycle_bin.clone();
        let subfolder = crate::import::recycle_bin::subfolder(&movie_path, &file.relative_path);
        // Radarr's `MovieFileDeletedEvent`: the file's extras go to the
        // recycle bin too; their rows go with its row (D146). Only once
        // the file is gone, as there the event follows the delete: a file
        // that stays keeps its extras.
        let extras = if version.is_none() {
            crate::import::movie_extras::extras_to_recycle(pool, &[file.id]).await?
        } else {
            Vec::new()
        };
        let extras_folder = movie_path.clone();
        let removed = tokio::task::spawn_blocking(move || {
            let removed = if target.is_file() {
                crate::import::recycle_bin::recycle_file(&bin, &target, &subfolder).map(|()| true)
            } else {
                Ok(false)
            };
            if removed.is_ok() {
                crate::import::movie_extras::recycle_movie_extras(&bin, &extras_folder, &extras);
            }
            removed
        })
        .await?;
        match removed {
            Ok(true) => tracing::info!(path = %full.display(), "movie file deleted"),
            Ok(false) => {}
            Err(error) => {
                tracing::error!(path = %full.display(), %error, "unable to delete movie file");
                return Err(DeleteMovieFileError::Disk);
            }
        }
        forget_of(pool, &movie, file, "Manual", version).await?;
        // Radarr's `MediaFileDeletionService` on `MovieFileDeletedEvent`.
        if media.delete_empty_folders {
            let folder = movie_path.clone();
            crate::blocking::run("remove empty movie folder", move || {
                crate::import::file_attributes::remove_empty_series_folder(&folder);
            })
            .await;
        }
    }
    Ok(())
}

/// Radarr's guard before a movie file is deleted: the folder holding the
/// movie's folder must be there and hold folders.
///
/// # Errors
/// `RootFolder` when it doesn't (likely an unmounted share).
async fn check_root(movie_path: &Path) -> Result<(), DeleteMovieFileError> {
    let root = movie_path
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_default();
    let checked = root.clone();
    let problem = tokio::task::spawn_blocking(move || root_folder_problem(&checked)).await?;
    if let Some(problem) = problem {
        tracing::warn!(root = %root, problem, "not deleting movie files");
        return Err(DeleteMovieFileError::RootFolder(format!(
            "Movie's root folder ({root}) {problem}."
        )));
    }
    Ok(())
}

/// Deletes an extra version of `movie_id` with its file (D186) in D181's
/// order: the root folder checked, then the version's rows (its file's
/// with them) go under its lock, refused while a download of it is in
/// the queue (D192), and only once that is committed does its file go to
/// the recycle bin, with the `MovieFileDelete` notice. A grab linking a
/// download in between thus leaves the version with its file. The
/// file's history goes with the version's. Not for dry run mode, whose
/// callers plan instead.
///
/// # Errors
/// `RootFolder` when the root folder is missing or empty; `Disk` when
/// the file can't be removed (the version is gone by then); the
/// database's.
pub async fn delete_version_with_file(
    pool: &PgPool,
    movie_id: i32,
    version: i32,
) -> Result<movies::MovieVersionDeletion, DeleteMovieFileError> {
    let file = movies::movie_version_files(pool, &[movie_id])
        .await?
        .into_iter()
        .find(|found| found.version_id == version)
        .map(|found| found.file);
    let movie = movies::movie(pool, movie_id).await?;
    if let (Some(_), Some(movie)) = (&file, &movie) {
        check_root(Path::new(&movie.path)).await?;
    }
    let deleted = movies::delete_movie_version(pool, movie_id, version).await?;
    let (movies::MovieVersionDeletion::Deleted, Some(file), Some(movie)) = (deleted, file, movie)
    else {
        return Ok(deleted);
    };
    let media = crate::media_settings::media_management(pool).await?;
    let movie_path = Path::new(&movie.path).to_path_buf();
    let full = movie_path.join(&file.relative_path);
    let target = full.clone();
    let bin = media.recycle_bin.clone();
    let subfolder = crate::import::recycle_bin::subfolder(&movie_path, &file.relative_path);
    let removed = tokio::task::spawn_blocking(move || {
        if target.is_file() {
            crate::import::recycle_bin::recycle_file(&bin, &target, &subfolder).map(|()| true)
        } else {
            Ok(false)
        }
    })
    .await?;
    match removed {
        Ok(true) => tracing::info!(path = %full.display(), "movie version's file deleted"),
        Ok(false) => {}
        Err(error) => {
            tracing::error!(path = %full.display(), %error, "unable to delete movie file");
            return Err(DeleteMovieFileError::Disk);
        }
    }
    let mut connection = pool.acquire().await?;
    let mut notice = crate::notifications::notice_builder::movie_notice(
        &mut connection,
        denkeeper_notifications::Event::MovieFileDelete,
        movie_id,
    )
    .await?;
    notice.file = Some(crate::notifications::notice_builder::movie_notice_file(
        &movie.path,
        &file,
    ));
    notice.delete_reason = Some("Manual".to_owned());
    crate::notifications::notice_builder::queue(&mut connection, &notice).await?;
    drop(connection);
    if media.delete_empty_folders {
        crate::blocking::run("remove empty movie folder", move || {
            crate::import::file_attributes::remove_empty_series_folder(&movie_path);
        })
        .await;
    }
    Ok(movies::MovieVersionDeletion::Deleted)
}

/// Why the folder can't be trusted: missing, or with no folders in it
/// (unmounted), in Radarr's words.
fn root_folder_problem(root: &str) -> Option<&'static str> {
    let path = Path::new(root);
    if !path.is_dir() {
        return Some("doesn't exist");
    }
    let has_folders = std::fs::read_dir(path).is_ok_and(|entries| {
        entries
            .filter_map(Result::ok)
            .any(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
    });
    (!has_folders).then_some("is empty. Rescan will not update movies as a failsafe")
}

/// The file's record goes with Radarr's `movieFileDeleted` history, in one
/// transaction; `reason` is its `DeleteMediaFileReason`. `version` names
/// an extra version's file (D186).
async fn forget_of(
    pool: &PgPool,
    movie: &MovieRow,
    file: &MovieFileRow,
    reason: &str,
    version: Option<i32>,
) -> Result<(), DeleteMovieFileError> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let gone = match version {
        None => movies::delete_movie_files(&mut *transaction, &[file.id]).await?,
        Some(_) => movies::delete_movie_version_files(&mut *transaction, &[file.id]).await?,
    };
    if gone == 0 {
        return Ok(());
    }
    deleted_history_of(&mut transaction, &movie.path, file, reason, version).await?;
    transaction.commit().await?;
    Ok(())
}

/// Radarr's `movieFileDeleted` history row for a file whose record is
/// gone, with Radarr's `DeleteMediaFileReason` (`Manual`, `Upgrade`, ...),
/// its `MovieFileDeletedEvent` notice (D166), and but for an upgrade,
/// Radarr's `AutoUnmonitorPreviouslyDownloadedMovies` (D171).
pub async fn deleted_history(
    connection: &mut PgConnection,
    movie_path: &str,
    file: &MovieFileRow,
    reason: &str,
) -> Result<i32, sqlx::Error> {
    deleted_history_of(connection, movie_path, file, reason, None).await
}

/// [`deleted_history`] for the main file (`version` `None`) or an extra
/// version's (D186): a version's row is linked to it, and a version's
/// file going doesn't unmonitor the movie.
pub async fn deleted_history_of(
    connection: &mut PgConnection,
    movie_path: &str,
    file: &MovieFileRow,
    reason: &str,
    version: Option<i32>,
) -> Result<i32, sqlx::Error> {
    let path = Path::new(movie_path).join(&file.relative_path);
    let mut data = serde_json::Map::new();
    data.insert("reason".to_owned(), json!(reason));
    if let Some(group) = &file.release_group {
        data.insert("releaseGroup".to_owned(), json!(group));
    }
    data.insert("size".to_owned(), json!(file.size.to_string()));
    data.insert(
        "indexerFlags".to_owned(),
        json!(flag_names(file.indexer_flags)),
    );
    let history_id = NewMovieHistory {
        movie_id: file.movie_id,
        event_type: MovieHistoryEvent::MovieFileDeleted,
        quality_id: file.quality_id,
        revision_version: file.revision_version,
        revision_real: file.revision_real,
        revision_is_repack: file.revision_is_repack,
        source_title: path.to_string_lossy().into_owned(),
        download_id: None,
        languages: file.languages.clone(),
        data: Value::Object(data),
    }
    .insert(&mut *connection)
    .await?;
    if let Some(version) = version {
        movies::link_history_version(&mut *connection, history_id, version).await?;
    }
    let event = if reason == "Upgrade" {
        denkeeper_notifications::Event::MovieFileDeleteForUpgrade
    } else {
        denkeeper_notifications::Event::MovieFileDelete
    };
    let mut notice =
        crate::notifications::notice_builder::movie_notice(connection, event, file.movie_id)
            .await?;
    notice.file = Some(crate::notifications::notice_builder::movie_notice_file(
        movie_path, file,
    ));
    notice.delete_reason = Some(reason.to_owned());
    crate::notifications::notice_builder::queue(connection, &notice).await?;
    if reason != "Upgrade"
        && version.is_none()
        && crate::media_settings::movie_media_management(&mut *connection)
            .await?
            .auto_unmonitor_previously_downloaded_movies
    {
        movies::set_movie_monitored(&mut *connection, file.movie_id, false).await?;
    }
    Ok(history_id)
}

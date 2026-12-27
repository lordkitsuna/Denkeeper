//! A series version's episode files (D186, 20e): deleting them (to the
//! recycle bin, with history linked to the version) and telling a found
//! file of a version from the main version's.

use std::path::Path;

use denkeeper_db::history::{HistoryEventType, NewHistory};
use denkeeper_db::library::{self, EpisodeVersionFile, SeriesVersionDeletion, SeriesVersionRow};
use denkeeper_db::sqlx::{Connection, PgPool};
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::episode_file_routes::root_folder_problem;

/// Deletes `files` of a version of `series_id`: each from disk when it
/// is there (to the recycle bin when the settings name one), then its
/// record, with `episodeFileDeleted` history (`reason`) linked to the
/// version. Unlike the main version's, the episodes stay monitored and
/// no connection hears of it: the main file is what they track.
///
/// # Errors
/// `Conflict` when the root folder is missing or empty (likely an
/// unmounted share); a file that can't be removed; the database's.
pub async fn delete_version_files(
    pool: &PgPool,
    series_id: i32,
    files: &[EpisodeVersionFile],
    reason: &str,
) -> Result<(), ApiError> {
    if files.is_empty() {
        return Ok(());
    }
    let Some(view) = library::series_views(pool, Some(&[series_id]))
        .await?
        .into_iter()
        .next()
    else {
        return Ok(());
    };
    let root = view.root_folder_path();
    let checked = root.clone();
    let problem = tokio::task::spawn_blocking(move || root_folder_problem(&checked))
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    if let Some(problem) = problem {
        tracing::warn!(root = %root, problem, "not deleting version files");
        return Err(ApiError::Conflict(format!(
            "Series' root folder ({root}) {problem}."
        )));
    }
    let media = crate::media_settings::media_management(pool).await?;
    for file in files {
        let full = Path::new(&view.path).join(&file.relative_path);
        if crate::dry_run::active() {
            crate::dry_run::plan_paths(
                pool,
                denkeeper_profiles::Library::Series,
                crate::dry_run::PlannedKind::DeleteFile,
                &view.title,
                &full,
                Path::new(&media.recycle_bin),
            )
            .await;
            continue;
        }
        let target = full.clone();
        let bin = media.recycle_bin.clone();
        let subfolder =
            crate::import::recycle_bin::subfolder(Path::new(&view.path), &file.relative_path);
        let removed = tokio::task::spawn_blocking(move || {
            if target.is_file() {
                crate::import::recycle_bin::recycle_file(&bin, &target, &subfolder).map(|()| true)
            } else {
                Ok(false)
            }
        })
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
        match removed {
            Ok(true) => tracing::info!(path = %full.display(), "version's episode file deleted"),
            Ok(false) => {}
            Err(error) => {
                tracing::error!(path = %full.display(), %error, "unable to delete episode file");
                return Err(ApiError::Internal(format!(
                    "Unable to delete episode file: {error}"
                )));
            }
        }
        forget_version_file(pool, &full, file, reason).await?;
    }
    if media.delete_empty_folders && !crate::dry_run::active() {
        let folder = Path::new(&view.path).to_path_buf();
        crate::blocking::run("remove empty series folder", move || {
            crate::import::file_attributes::remove_empty_series_folder(&folder);
        })
        .await;
    }
    Ok(())
}

/// Deletes a version of `series_id` with its files (D186) in D181's
/// order: the root folder checked, then the version's rows (its files'
/// with them) go under its lock, refused while a download of it is in
/// the queue (D192), and only once that is committed do its files go to
/// the recycle bin. A grab linking a download in between thus leaves the
/// version with its files. Their history goes with the version's. Not
/// for dry run mode, whose callers plan instead.
///
/// # Errors
/// `Conflict` when the root folder is missing or empty; a file that
/// can't be removed (the version is gone by then); the database's.
pub async fn delete_version(
    pool: &PgPool,
    series_id: i32,
    version: i32,
) -> Result<SeriesVersionDeletion, ApiError> {
    let files = library::episode_version_files(pool, series_id, Some(version)).await?;
    let view = library::series_views(pool, Some(&[series_id]))
        .await?
        .into_iter()
        .next();
    if let Some(view) = view.as_ref().filter(|_| !files.is_empty()) {
        let root = view.root_folder_path();
        let checked = root.clone();
        let problem = tokio::task::spawn_blocking(move || root_folder_problem(&checked))
            .await
            .map_err(|error| ApiError::Internal(error.to_string()))?;
        if let Some(problem) = problem {
            tracing::warn!(root = %root, problem, "not deleting version files");
            return Err(ApiError::Conflict(format!(
                "Series' root folder ({root}) {problem}."
            )));
        }
    }
    let deleted = library::delete_series_version(pool, series_id, version).await?;
    let (SeriesVersionDeletion::Deleted, Some(view)) = (deleted, view) else {
        return Ok(deleted);
    };
    if files.is_empty() {
        return Ok(deleted);
    }
    let media = crate::media_settings::media_management(pool).await?;
    let folder = Path::new(&view.path).to_path_buf();
    let bin = media.recycle_bin.clone();
    let paths: Vec<String> = files.into_iter().map(|file| file.relative_path).collect();
    let failed = tokio::task::spawn_blocking(move || {
        let mut failed = None;
        for relative in paths {
            let full = folder.join(&relative);
            if !full.is_file() {
                continue;
            }
            let subfolder = crate::import::recycle_bin::subfolder(&folder, &relative);
            match crate::import::recycle_bin::recycle_file(&bin, &full, &subfolder) {
                Ok(()) => tracing::info!(path = %full.display(), "version's episode file deleted"),
                Err(error) => {
                    tracing::error!(path = %full.display(), %error, "unable to delete episode file");
                    if failed.is_none() {
                        failed = Some(error);
                    }
                }
            }
        }
        if media.delete_empty_folders {
            crate::import::file_attributes::remove_empty_series_folder(&folder);
        }
        failed
    })
    .await
    .map_err(|error| ApiError::Internal(error.to_string()))?;
    match failed {
        None => Ok(deleted),
        Some(error) => Err(ApiError::Internal(format!(
            "Unable to delete episode file: {error}"
        ))),
    }
}

/// A version file's record goes with its linked `episodeFileDeleted`
/// history, in one transaction.
///
/// # Errors
/// The database's.
pub async fn forget_version_file(
    pool: &PgPool,
    full: &Path,
    file: &EpisodeVersionFile,
    reason: &str,
) -> Result<(), denkeeper_db::sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    if library::delete_episode_version_files(&mut *transaction, &[file.id]).await? == 0 {
        return Ok(());
    }
    if !file.episode_ids.is_empty() {
        let mut data = Map::new();
        data.insert("reason".to_owned(), json!(reason));
        if let Some(group) = &file.release_group {
            data.insert("releaseGroup".to_owned(), json!(group));
        }
        data.insert("size".to_owned(), json!(file.size.to_string()));
        let ids = NewHistory {
            series_id: file.series_id,
            episode_ids: file.episode_ids.clone(),
            source_title: full.to_string_lossy().into_owned(),
            quality: file.quality.clone(),
            languages: file.languages.clone(),
            event_type: HistoryEventType::EpisodeFileDeleted,
            download_id: None,
            data: Value::Object(data),
        }
        .insert_ids(&mut transaction)
        .await?;
        library::link_series_history_version(&mut *transaction, &ids, file.version_id).await?;
    }
    transaction.commit().await
}

/// Renames a version's recorded files after the version was renamed
/// from `old_name` to `new_name`: each name's ` - {old_name}` ending
/// becomes ` - {new_name}`, the file moved and its record following,
/// with `episodeFileRenamed` history linked to the version. Left with
/// the old ending, no version would end the names (D192). Dry run plans
/// the moves; a file that can't be moved keeps its name and record (it
/// is still the version's by its record). Returns how many were renamed.
///
/// # Errors
/// The database's.
pub async fn rename_version_files(
    pool: &PgPool,
    series_id: i32,
    version_id: i32,
    old_name: &str,
    new_name: &str,
) -> Result<usize, denkeeper_db::sqlx::Error> {
    let Some(view) = library::series_views(pool, Some(&[series_id]))
        .await?
        .into_iter()
        .next()
    else {
        return Ok(0);
    };
    let root = Path::new(&view.path).to_path_buf();
    let mut renamed = 0;
    for file in library::episode_version_files(pool, series_id, Some(version_id)).await? {
        let Some(new_path) = denkeeper_organizer::versions::renamed_version_path(
            &file.relative_path,
            old_name,
            new_name,
        ) else {
            continue;
        };
        if new_path == file.relative_path {
            continue;
        }
        let (from, to) = (root.join(&file.relative_path), root.join(&new_path));
        if crate::dry_run::active() {
            crate::dry_run::plan_paths(
                pool,
                denkeeper_profiles::Library::Series,
                crate::dry_run::PlannedKind::Rename,
                &view.title,
                &from,
                &to,
            )
            .await;
            continue;
        }
        let moved = {
            let (from, to) = (from.clone(), to.clone());
            tokio::task::spawn_blocking(move || crate::import::rename::move_file(&from, &to))
                .await
                .unwrap_or_else(|error| Err(std::io::Error::other(error)))
        };
        if let Err(error) = moved {
            tracing::warn!(from = %from.display(), to = %to.display(), %error, "version file not renamed");
            continue;
        }
        if let Err(error) = record_renamed(pool, &root, &file, &new_path).await {
            // The record still names the old path: put the file back.
            if let Err(back) = std::fs::rename(&to, &from) {
                tracing::error!(from = %to.display(), to = %from.display(), %back, "renamed file not moved back");
            }
            return Err(error);
        }
        renamed += 1;
    }
    Ok(renamed)
}

/// A renamed version file's new path and its linked
/// `episodeFileRenamed` history, in one transaction.
async fn record_renamed(
    pool: &PgPool,
    root: &Path,
    file: &EpisodeVersionFile,
    new_path: &str,
) -> Result<(), denkeeper_db::sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    library::set_episode_version_file_path(&mut *transaction, file.id, new_path).await?;
    let source_path = root
        .join(&file.relative_path)
        .to_string_lossy()
        .into_owned();
    let mut data = Map::new();
    data.insert("sourcePath".to_owned(), json!(source_path));
    data.insert("sourceRelativePath".to_owned(), json!(file.relative_path));
    data.insert(
        "path".to_owned(),
        json!(root.join(new_path).to_string_lossy()),
    );
    data.insert("relativePath".to_owned(), json!(new_path));
    let ids = NewHistory {
        series_id: file.series_id,
        episode_ids: file.episode_ids.clone(),
        source_title: source_path,
        quality: file.quality.clone(),
        languages: file.languages.clone(),
        event_type: HistoryEventType::EpisodeFileRenamed,
        download_id: None,
        data: Value::Object(data),
    }
    .insert_ids(&mut transaction)
    .await?;
    library::link_series_history_version(&mut *transaction, &ids, file.version_id).await?;
    transaction.commit().await
}

/// The version a found file (relative to the series folder) is: the one
/// that recorded it, else the one whose name its file name ends with.
#[must_use]
pub fn version_of_found(
    relative_path: &str,
    versions: &[SeriesVersionRow],
    files: &[EpisodeVersionFile],
) -> Option<i32> {
    if let Some(known) = files
        .iter()
        .find(|known| known.relative_path == relative_path)
    {
        return Some(known.version_id);
    }
    let names: Vec<&str> = versions
        .iter()
        .map(|version| version.name.as_str())
        .collect();
    let stem = Path::new(relative_path).file_stem()?.to_str()?;
    let name = denkeeper_organizer::versions::version_in_stem(stem, &names)?;
    versions
        .iter()
        .find(|version| version.name == name)
        .map(|version| version.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(id: i32, name: &str) -> SeriesVersionRow {
        SeriesVersionRow {
            id,
            series_id: 1,
            name: name.to_owned(),
            quality_profile_id: 1,
            monitored: true,
            added: chrono::Utc::now(),
        }
    }

    #[test]
    fn a_found_file_is_a_versions_by_record_or_name() {
        let versions = [version(1, "2160p"), version(2, "Dub")];
        let recorded = EpisodeVersionFile {
            id: 9,
            version_id: 2,
            series_id: 1,
            relative_path: "Season 1/odd name.mkv".to_owned(),
            size: 1,
            release_group: None,
            scene_name: None,
            original_file_path: None,
            indexer_flags: 0,
            indexer: None,
            quality: json!({}),
            languages: json!([]),
            date_added: chrono::Utc::now(),
            episode_ids: vec![1],
        };
        let files = [recorded];
        assert_eq!(
            version_of_found("Season 1/odd name.mkv", &versions, &files),
            Some(2)
        );
        assert_eq!(
            version_of_found("Season 1/Show - S01E01 - 2160p.mkv", &versions, &files),
            Some(1)
        );
        assert_eq!(
            version_of_found("Season 1/Show - S01E01.mkv", &versions, &files),
            None
        );
    }
}

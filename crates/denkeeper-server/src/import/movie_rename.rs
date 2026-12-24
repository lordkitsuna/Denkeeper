//! Renaming movie files by the naming settings (Radarr's
//! `RenameMovieFileService`: its previews, `RenameFilesCommand` and
//! `RenameMovieCommand`; D143).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use denkeeper_db::movies::{self, MovieFileRow, NewMovieHistory};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_organizer::NamingFormat;
use denkeeper_organizer::movie_file_name_builder::{
    MovieNamingConfig, NamingMovie, NamingMovieFile, build_movie_file_name,
};
use serde_json::{Map, Value, json};

use crate::import::movie_import_download::{movie_quality_titles, naming_movie_of};
use crate::import::rename::{RenameResult, move_file, remove_empty_subfolders};
use crate::movie_search::movie_decision::file_formats;
use crate::movie_search::movie_release_search::{LoadedMovie, load_movie};
use crate::movie_search::movie_specs::flag_names;
use crate::notifications::notice_builder;

/// A file whose name would change (Radarr's `RenameMovieFilePreview`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieRenamePreview {
    pub movie_id: i32,
    pub movie_file_id: i32,
    /// Relative to the movie's folder.
    pub existing_path: String,
    pub new_path: String,
}

/// What naming a movie's files reads.
struct Naming {
    config: MovieNamingConfig,
    quality_titles: HashMap<i32, String>,
}

impl Naming {
    async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        Ok(Self {
            config: movies::movie_naming_config(pool).await?,
            quality_titles: movie_quality_titles(pool).await?,
        })
    }

    /// Radarr's `BuildFileName` and `BuildFilePath` for a stored file:
    /// its path relative to the movie folder. `None` when the format can't
    /// name it.
    fn path_of(
        &self,
        loaded: &LoadedMovie,
        movie: &NamingMovie,
        file: &MovieFileRow,
    ) -> Option<String> {
        let judge = &loaded.judge;
        let (found, _) = file_formats(&judge.profile, &judge.formats, &judge.movie, file);
        let formats: Vec<NamingFormat> = found
            .iter()
            .filter_map(|(id, _)| judge.formats.iter().find(|format| format.id == *id))
            .map(|format| NamingFormat {
                name: format.name.clone(),
                include_when_renaming: format.include_when_renaming,
            })
            .collect();
        let naming_file = NamingMovieFile {
            scene_name: file.scene_name.clone(),
            relative_path: Some(file.relative_path.clone()),
            path: None,
            release_group: file.release_group.clone(),
            edition: file.edition.clone(),
            quality_title: self
                .quality_titles
                .get(&file.quality_id)
                .cloned()
                .unwrap_or_default(),
            revision_version: i32::from(file.revision_version),
            revision_real: i32::from(file.revision_real),
        };
        let name = match build_movie_file_name(&self.config, movie, &naming_file, &formats) {
            Ok(name) => name,
            Err(error) => {
                tracing::warn!(file = %file.relative_path, %error, "movie file can't be named");
                return None;
            }
        };
        let extension = Path::new(&file.relative_path)
            .extension()
            .map(|extension| format!(".{}", extension.to_string_lossy()))
            .unwrap_or_default();
        Some(format!("{name}{extension}"))
    }
}

/// The movies' files whose names would change, by movie id (Radarr's
/// `GetRenamePreviews`); movies that don't exist are left out.
///
/// # Errors
/// The database's.
pub async fn movie_rename_previews(
    pool: &PgPool,
    movie_ids: &[i32],
) -> Result<Vec<MovieRenamePreview>, sqlx::Error> {
    let naming = Naming::load(pool).await?;
    let mut ids = movie_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let mut previews = Vec::new();
    for id in ids {
        let Some(loaded) = load_movie(pool, id).await? else {
            continue;
        };
        let movie = naming_movie_of(pool, &loaded.row).await?;
        for file in movies::movie_files(pool, Some(&[id]), None).await? {
            if let Some(new_path) = naming.path_of(&loaded, &movie, &file)
                && new_path != file.relative_path
            {
                previews.push(MovieRenamePreview {
                    movie_id: id,
                    movie_file_id: file.id,
                    existing_path: file.relative_path,
                    new_path,
                });
            }
        }
    }
    Ok(previews)
}

/// Renames a movie's files (those in `only`, or all), as Radarr's
/// `RenameFiles`: a file already where it belongs is left, one whose
/// destination is taken is skipped with a warning; each move is recorded
/// with `movieFileRenamed` history. `None` when there is no such movie.
///
/// # Errors
/// The database's.
pub async fn rename_movie_files(
    pool: &PgPool,
    movie_id: i32,
    only: Option<&[i32]>,
) -> Result<Option<RenameResult>, sqlx::Error> {
    let Some(loaded) = load_movie(pool, movie_id).await? else {
        return Ok(None);
    };
    let naming = Naming::load(pool).await?;
    let movie = naming_movie_of(pool, &loaded.row).await?;
    let media = crate::media_settings::media_management(pool).await?;
    let root = PathBuf::from(&loaded.row.path);
    let mut renamed = 0;
    let mut renamed_files = Vec::new();
    // The main file, then each extra version's (D186) named as the main
    // one would be with the version's ending; versions only in a rename
    // of every file, since `only` names main files.
    let mut targets: Vec<(MovieFileRow, Option<i32>, Option<String>)> = Vec::new();
    for file in movies::movie_files(pool, Some(&[movie_id]), None).await? {
        if only.is_some_and(|ids| !ids.contains(&file.id)) {
            continue;
        }
        let new_path = naming.path_of(&loaded, &movie, &file);
        targets.push((file, None, new_path));
    }
    if only.is_none() {
        let versions = movies::movie_versions(pool, Some(&[movie_id])).await?;
        for found in movies::movie_version_files(pool, &[movie_id]).await? {
            let Some(version) = versions
                .iter()
                .find(|version| version.id == found.version_id)
            else {
                continue;
            };
            let new_path = naming
                .path_of(&loaded, &movie, &found.file)
                .map(|path| versioned_path(&path, &version.name));
            targets.push((found.file, Some(version.id), new_path));
        }
    }
    for (file, version, new_path) in targets {
        let Some(new_path) = new_path else {
            continue;
        };
        if new_path == file.relative_path {
            tracing::debug!(file = %file.relative_path, "file not renamed, source and destination are the same");
            continue;
        }
        let (from, to) = (root.join(&file.relative_path), root.join(&new_path));
        if crate::dry_run::active() {
            crate::dry_run::plan_paths(
                pool,
                denkeeper_profiles::Library::Movies,
                crate::dry_run::PlannedKind::Rename,
                &loaded.row.title,
                &from,
                &to,
            )
            .await;
            continue;
        }
        let moved = {
            let (from, to, root) = (from.clone(), to.clone(), root.clone());
            tokio::task::spawn_blocking(move || {
                let made = crate::import::file_attributes::missing_folders(&root, &to);
                move_file(&from, &to).map(|()| made)
            })
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error)))
        };
        let made_folders = match moved {
            Ok(made) => made,
            Err(error) => {
                tracing::warn!(from = %from.display(), to = %to.display(), %error, "movie file not renamed");
                continue;
            }
        };
        if let Err(error) = record(pool, &root, &file, &new_path, version).await {
            // The row still names the old path: put the file back.
            if let Err(back) = std::fs::rename(&to, &from) {
                tracing::error!(from = %to.display(), to = %from.display(), %back, "renamed file not moved back");
            }
            return Err(error);
        }
        // Permissions after the move (D93); movie file dates aren't set
        // yet (D142).
        let settings = media.clone();
        let _ = tokio::task::spawn_blocking(move || {
            crate::import::file_attributes::after_placing(&settings, &to, None, &made_folders);
        })
        .await;
        // Radarr's `MoveFilesAfterRename`: the extras follow (D146); a
        // version's file has none.
        if version.is_none() {
            crate::import::movie_extras::move_movie_extras_after_rename(
                pool, &root, file.id, &new_path,
            )
            .await?;
            crate::metadata_files::move_movie_metadata_after_rename(
                pool, &root, movie_id, file.id, &new_path,
            )
            .await?;
        }
        renamed += 1;
        let mut notice_file = notice_builder::movie_notice_file(
            &loaded.row.path,
            &MovieFileRow {
                // A version's file id is no Radarr movie file's (D192).
                id: if version.is_none() { file.id } else { 0 },
                relative_path: new_path.clone(),
                ..file.clone()
            },
        );
        notice_file.previous_path = Some(from.to_string_lossy().into_owned());
        notice_file.previous_relative_path = Some(file.relative_path.clone());
        renamed_files.push(notice_file);
    }
    if renamed > 0 {
        let folder = root.clone();
        let _ = tokio::task::spawn_blocking(move || remove_empty_subfolders(&folder)).await;
        // Radarr's `MovieRenamedEvent` (D166).
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        let mut notice = notice_builder::movie_notice(
            &mut transaction,
            denkeeper_notifications::Event::Rename,
            movie_id,
        )
        .await?;
        notice.files = renamed_files;
        notice_builder::queue(&mut transaction, &notice).await?;
        transaction.commit().await?;
    }
    Ok(Some(RenameResult {
        title: loaded.row.title.clone(),
        renamed,
    }))
}

/// The new path and Radarr's `movieFileRenamed` history, one transaction.
async fn record(
    pool: &PgPool,
    root: &Path,
    file: &MovieFileRow,
    new_path: &str,
    version: Option<i32>,
) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    match version {
        None => {
            movies::set_movie_file_path(&mut *transaction, file.id, new_path).await?;
        }
        Some(_) => {
            movies::set_movie_version_file_path(&mut *transaction, file.id, new_path).await?;
        }
    }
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
        event_type: "movieFileRenamed",
        quality_id: file.quality_id,
        revision_version: file.revision_version,
        revision_real: file.revision_real,
        revision_is_repack: file.revision_is_repack,
        source_title: source_path,
        download_id: None,
        languages: file.languages.clone(),
        data: Value::Object(data),
    }
    .insert(&mut transaction)
    .await?;
    if let Some(version) = version {
        movies::link_history_version(&mut *transaction, history_id, version).await?;
    }
    transaction.commit().await
}

/// A version's file renamed for the version's new name (D192): the
/// ` - {old}` ending of its name, before the extension, becomes
/// ` - {new}`, with `movieFileRenamed` history linked to the version.
/// Left with the old ending, the file would read as a version of that
/// name: one added later would take it, or its import would find the
/// name taken. Nothing to do when the version has no file or its name
/// doesn't end with the old one; planned in dry run mode (D178).
/// `Ok(Err(reason))` when the file couldn't be renamed.
///
/// # Errors
/// The database's.
pub(crate) async fn rename_version_file(
    pool: &PgPool,
    movie_id: i32,
    version_id: i32,
    old_name: &str,
    new_name: &str,
) -> Result<Result<(), String>, sqlx::Error> {
    // Not beside a move, rename or import of the same files (D181).
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    let Some(movie) = movies::movie(pool, movie_id).await? else {
        return Ok(Ok(()));
    };
    let Some(found) = movies::movie_version_files(pool, &[movie_id])
        .await?
        .into_iter()
        .find(|found| found.version_id == version_id)
    else {
        return Ok(Ok(()));
    };
    let file = found.file;
    let Some(new_path) = renamed_version_path(&file.relative_path, old_name, new_name)
        .filter(|path| *path != file.relative_path)
    else {
        return Ok(Ok(()));
    };
    let root = PathBuf::from(&movie.path);
    let (from, to) = (root.join(&file.relative_path), root.join(&new_path));
    if crate::dry_run::active() {
        crate::dry_run::plan_paths(
            pool,
            denkeeper_profiles::Library::Movies,
            crate::dry_run::PlannedKind::Rename,
            &movie.title,
            &from,
            &to,
        )
        .await;
        return Ok(Ok(()));
    }
    let moved = {
        let (from, to) = (from.clone(), to.clone());
        tokio::task::spawn_blocking(move || move_file(&from, &to))
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error)))
    };
    if let Err(error) = moved {
        tracing::warn!(from = %from.display(), to = %to.display(), %error, "version file not renamed");
        return Ok(Err(format!("{} not renamed: {error}", file.relative_path)));
    }
    if let Err(error) = record(pool, &root, &file, &new_path, Some(version_id)).await {
        // The row still names the old path: put the file back.
        if let Err(back) = std::fs::rename(&to, &from) {
            tracing::error!(from = %to.display(), to = %from.display(), %back, "renamed file not moved back");
        }
        return Err(error);
    }
    tracing::info!(movie_id, from = %file.relative_path, to = %new_path, "version file renamed");
    Ok(Ok(()))
}

/// `path` (a version file's, in the movie folder) with the ` - {old}`
/// ending of its name, before the extension, made ` - {new}`, ignoring
/// case; `None` when its name doesn't end so.
fn renamed_version_path(path: &str, old: &str, new: &str) -> Option<String> {
    let name_start = path.rfind('/').map_or(0, |slash| slash + 1);
    let stem_end = path[name_start..]
        .rfind('.')
        .map_or(path.len(), |dot| name_start + dot);
    let ending = format!(" - {old}");
    let cut = stem_end.checked_sub(ending.len())?;
    let ends_so = cut >= name_start
        && path.is_char_boundary(cut)
        && path[cut..stem_end].eq_ignore_ascii_case(&ending);
    ends_so.then(|| format!("{} - {new}{}", &path[..cut], &path[stem_end..]))
}

/// `path` (a file's path in the movie folder) with ` - {version}` before
/// its extension.
pub(crate) fn versioned_path(path: &str, version: &str) -> String {
    let name_start = path.rfind('/').map_or(0, |slash| slash + 1);
    match path[name_start..].rfind('.') {
        Some(dot) => {
            let (stem, extension) = path.split_at(name_start + dot);
            format!(
                "{}{extension}",
                denkeeper_organizer::versions::versioned_stem(stem, version)
            )
        }
        None => denkeeper_organizer::versions::versioned_stem(path, version),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_versions_ending_goes_before_the_extension() {
        assert_eq!(
            versioned_path("Possible Heist (2021) Bluray-2160p.mkv", "4K"),
            "Possible Heist (2021) Bluray-2160p - 4K.mkv"
        );
        assert_eq!(
            versioned_path("Extras.v2/Possible Heist", "Cut"),
            "Extras.v2/Possible Heist - Cut"
        );
    }

    #[test]
    fn a_renamed_versions_file_takes_its_new_ending() {
        assert_eq!(
            renamed_version_path("Possible Heist (2021) - 4k.mkv", "4K", "2160p HDR").as_deref(),
            Some("Possible Heist (2021) - 2160p HDR.mkv"),
            "the old ending in any case"
        );
        assert_eq!(
            renamed_version_path("Sub.dir/Possible Heist - x265.10bit.mkv", "x265.10bit", "Cut")
                .as_deref(),
            Some("Sub.dir/Possible Heist - Cut.mkv")
        );
        assert_eq!(
            renamed_version_path("Possible Heist - Remux.mkv", "4K", "Cut"),
            None,
            "not the old name's"
        );
        assert_eq!(
            renamed_version_path(" - 4K.mkv", "4K", "Cut").as_deref(),
            Some(" - Cut.mkv")
        );
        assert_eq!(renamed_version_path("Dir - 4K/movie.mkv", "4K", "Cut"), None);
    }
}

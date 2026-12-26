//! Renaming episode files to the naming settings (upstream's
//! `RenameEpisodeFileService` and the rename half of
//! `EpisodeFileMovingService`; D44): the preview, and the `RenameFiles` and
//! `RenameSeries` work.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use denkeeper_db::history::NewHistory;
use denkeeper_db::library::{self, EpisodeFilter, EpisodeView, FileQuality, SeriesSearchInfo};
use denkeeper_db::profiles;
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_notifications::Event;
use denkeeper_organizer::file_name_builder::{self, NameInput};
use denkeeper_organizer::{NamingConfig, NamingEpisode, NamingFile, NamingFormat};
use denkeeper_parser::quality::QualityModel;
use denkeeper_profiles::QualityProfile;
use denkeeper_profiles::custom_format::CustomFormat;
use serde_json::{Map, Value, json};

use crate::naming_inputs;
use crate::notifications::notice_builder;
use crate::search::languages::original_language;
use crate::search::profile_specs;
use crate::search::series_judge;

/// One file whose name would change (upstream's
/// `RenameEpisodeFilePreview`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePreview {
    pub series_id: i32,
    pub season_number: i32,
    pub episode_numbers: Vec<i32>,
    pub episode_file_id: i32,
    /// Relative to the series folder.
    pub existing_path: String,
    pub new_path: String,
}

/// What a series' names are built from.
struct SeriesFiles {
    info: SeriesSearchInfo,
    path: String,
    season_folders: bool,
    episodes: HashMap<i32, EpisodeView>,
    files: Vec<FileQuality>,
    coverage: HashMap<i32, Vec<i32>>,
    profile: QualityProfile,
    formats: Vec<CustomFormat>,
    /// Extra versions' files (D186): the version's id and name, the file
    /// and the episodes it holds.
    version_files: Vec<(i32, String, FileQuality, Vec<i32>)>,
}

impl SeriesFiles {
    async fn load(pool: &PgPool, series_id: i32) -> Result<Option<Self>, sqlx::Error> {
        let Some(info) = library::series_search_info(pool, series_id).await? else {
            return Ok(None);
        };
        let Some((path, season_folders)) = library::series_location(pool, series_id).await? else {
            return Ok(None);
        };
        let Some(profile) = profiles::quality_profile(pool, info.quality_profile_id).await? else {
            return Err(sqlx::Error::RowNotFound);
        };
        let episodes = library::episode_views(
            pool,
            &EpisodeFilter {
                series_ids: Some(vec![series_id]),
                ..EpisodeFilter::default()
            },
        )
        .await?
        .into_iter()
        .map(|episode| (episode.id, episode))
        .collect();
        let stored = library::series_files(pool, series_id).await?;
        let coverage = stored
            .iter()
            .map(|file| (file.id, file.episode_ids.clone()))
            .collect();
        let versions = library::series_versions(pool, Some(&[series_id])).await?;
        let version_files = library::episode_version_files(pool, series_id, None)
            .await?
            .into_iter()
            .filter_map(|file| {
                let name = versions
                    .iter()
                    .find(|version| version.id == file.version_id)?
                    .name
                    .clone();
                Some((
                    file.version_id,
                    name,
                    FileQuality {
                        id: file.id,
                        quality: file.quality,
                        release_group: file.release_group,
                        scene_name: file.scene_name,
                        original_file_path: file.original_file_path,
                        relative_path: file.relative_path,
                        size: file.size,
                        languages: file.languages,
                        indexer_flags: file.indexer_flags,
                        indexer: file.indexer,
                    },
                    file.episode_ids,
                ))
            })
            .collect();
        Ok(Some(Self {
            version_files,
            info,
            path,
            season_folders,
            episodes,
            files: library::episode_file_qualities(pool, series_id).await?,
            coverage,
            profile,
            formats: profiles::custom_formats(pool).await?,
        }))
    }

    /// The file's episodes in the display numbering, by season and number.
    fn episodes_of(&self, file_id: i32) -> Vec<&EpisodeView> {
        let mut episodes: Vec<&EpisodeView> = self
            .coverage
            .get(&file_id)
            .into_iter()
            .flatten()
            .filter_map(|id| self.episodes.get(id))
            .collect();
        episodes.sort_by_key(|episode| (episode.season_number, episode.episode_number));
        episodes.dedup_by_key(|episode| episode.id);
        episodes
    }

    /// Upstream's `BuildFilePath` for a stored file, relative to the series
    /// folder; `None` when its type's format is empty.
    fn new_path(
        &self,
        config: &NamingConfig,
        titles: &HashMap<i32, String>,
        file: &FileQuality,
        episodes: &[&EpisodeView],
    ) -> Option<String> {
        let quality: Option<QualityModel> = profile_specs::file_quality(&file.quality);
        let (matched, _) = series_judge::file_formats(
            &self.profile,
            &self.formats,
            file,
            quality.as_ref(),
            original_language(self.info.original_language.as_deref()),
        );
        let formats: Vec<NamingFormat> = matched
            .into_iter()
            .map(|(id, name)| NamingFormat {
                include_when_renaming: self
                    .formats
                    .iter()
                    .any(|format| format.id == id && format.include_when_renaming),
                name,
            })
            .collect();
        let naming_file = NamingFile {
            id: file.id,
            scene_name: file.scene_name.clone(),
            relative_path: Some(file.relative_path.clone()),
            path: None,
            release_group: file.release_group.clone(),
            release_hash: None,
            quality_title: quality.as_ref().map_or_else(String::new, |quality| {
                titles
                    .get(&quality.quality.id)
                    .cloned()
                    .unwrap_or_else(|| quality.quality.name.to_owned())
            }),
            revision_version: quality
                .as_ref()
                .map_or(1, |quality| quality.revision.version),
            revision_real: quality.as_ref().map_or(0, |quality| quality.revision.real),
        };
        let series = naming_inputs::naming_series(&self.info);
        let naming_episodes: Vec<NamingEpisode> = episodes
            .iter()
            .map(|episode| naming_inputs::naming_episode(episode))
            .collect();
        let input = NameInput {
            config,
            series: &series,
            episodes: &naming_episodes,
            file: &naming_file,
            formats: &formats,
        };
        let extension = Path::new(&file.relative_path)
            .extension()
            .map(|extension| format!(".{}", extension.to_string_lossy()))
            .unwrap_or_default();
        let root = self.path.trim_end_matches('/');
        let path =
            file_name_builder::build_file_path(&input, root, self.season_folders, &extension)
                .ok()?;
        Some(
            path.strip_prefix(root)
                .unwrap_or(&path)
                .trim_start_matches('/')
                .to_owned(),
        )
    }

    /// Upstream's `GetPreviews`: each file whose path would change.
    fn previews(
        &self,
        config: &NamingConfig,
        titles: &HashMap<i32, String>,
        season: Option<i32>,
    ) -> Vec<RenamePreview> {
        let mut previews = Vec::new();
        for file in &self.files {
            let episodes = self.episodes_of(file.id);
            let Some(first) = episodes.first() else {
                tracing::warn!(file = %file.relative_path, "file is not linked to any episodes");
                continue;
            };
            if season.is_some_and(|season| first.season_number != season) {
                continue;
            }
            let Some(new_path) = self.new_path(config, titles, file, &episodes) else {
                continue;
            };
            if new_path != file.relative_path {
                previews.push(RenamePreview {
                    series_id: self.info.id,
                    season_number: first.season_number,
                    episode_numbers: episodes
                        .iter()
                        .map(|episode| episode.episode_number)
                        .collect(),
                    episode_file_id: file.id,
                    existing_path: file.relative_path.clone(),
                    new_path,
                });
            }
        }
        previews.sort_by(|a, b| {
            (b.season_number, b.episode_numbers.first())
                .cmp(&(a.season_number, a.episode_numbers.first()))
        });
        previews
    }
}

/// The previews for one series (one season of it), latest first; empty
/// when there is no such series.
///
/// # Errors
/// The database's.
pub async fn previews(
    pool: &PgPool,
    series_id: i32,
    season: Option<i32>,
) -> Result<Vec<RenamePreview>, sqlx::Error> {
    let config = denkeeper_db::naming_settings::naming_config(pool).await?;
    let titles = naming_inputs::quality_titles(pool).await?;
    Ok(SeriesFiles::load(pool, series_id)
        .await?
        .map(|series| series.previews(&config, &titles, season))
        .unwrap_or_default())
}

/// Several series' previews: by series id, then season and episode, each
/// latest first (upstream's bulk order).
///
/// # Errors
/// The database's.
pub async fn bulk_previews(
    pool: &PgPool,
    series_ids: &[i32],
) -> Result<Vec<RenamePreview>, sqlx::Error> {
    let config = denkeeper_db::naming_settings::naming_config(pool).await?;
    let titles = naming_inputs::quality_titles(pool).await?;
    let mut ids = series_ids.to_vec();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids.dedup();
    let mut previews = Vec::new();
    for id in ids {
        if let Some(series) = SeriesFiles::load(pool, id).await? {
            previews.extend(series.previews(&config, &titles, None));
        }
    }
    Ok(previews)
}

/// What a rename run did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenameResult {
    pub title: String,
    pub renamed: usize,
}

/// One file moved: its row, and where it was.
struct Renamed {
    file_id: i32,
    previous_relative_path: String,
}

/// Renames a series' files (those in `only`, or all), as upstream's
/// `RenameFiles`: a file already where it belongs is left, one whose
/// destination is taken is skipped with a warning; each move is recorded
/// with `episodeFileRenamed` history. `None` when there is no such series.
///
/// # Errors
/// The database's.
pub async fn rename_series_files(
    pool: &PgPool,
    series_id: i32,
    only: Option<&[i32]>,
) -> Result<Option<RenameResult>, sqlx::Error> {
    let Some(series) = SeriesFiles::load(pool, series_id).await? else {
        return Ok(None);
    };
    let config = denkeeper_db::naming_settings::naming_config(pool).await?;
    let titles = naming_inputs::quality_titles(pool).await?;
    let media = crate::media_settings::media_management(pool).await?;
    let root = PathBuf::from(&series.path);
    let mut renamed = Vec::new();
    for file in &series.files {
        if only.is_some_and(|ids| !ids.contains(&file.id)) {
            continue;
        }
        let episodes = series.episodes_of(file.id);
        if episodes.is_empty() {
            continue;
        }
        let Some(new_path) = series.new_path(&config, &titles, file, &episodes) else {
            tracing::warn!(file = %file.relative_path, "no name: the naming format is empty");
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
                denkeeper_profiles::Library::Series,
                crate::dry_run::PlannedKind::Rename,
                &series.info.title,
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
                tracing::warn!(from = %from.display(), to = %to.display(), %error, "file not renamed");
                continue;
            }
        };
        if let Err(error) = record(pool, &series, file, &episodes, &new_path).await {
            // The row still names the old path: put the file back.
            if let Err(back) = std::fs::rename(&to, &from) {
                tracing::error!(from = %to.display(), to = %from.display(), %back, "renamed file not moved back");
            }
            return Err(error);
        }
        // Upstream's file date and permissions after the move (D93).
        let air_date_utc = episodes.first().and_then(|episode| episode.air_date_utc);
        let settings = media.clone();
        let placed = to.clone();
        let _ = tokio::task::spawn_blocking(move || {
            crate::import::file_attributes::after_placing(
                &settings,
                &placed,
                air_date_utc,
                &made_folders,
            );
        })
        .await;
        // Its extras follow its new name (D69).
        crate::import::extra_files::move_extras_after_rename(pool, &root, file.id, &new_path)
            .await?;
        crate::metadata_files::move_after_rename(pool, &root, file.id, &new_path).await?;
        renamed.push(Renamed {
            file_id: file.id,
            previous_relative_path: file.relative_path.clone(),
        });
    }
    // Extra versions' files, when the whole series is renamed: named as
    // the main file would be, with the version's ending (D186).
    let mut versions_renamed = 0;
    for (version, name, file, ids) in series.version_files.iter().filter(|_| only.is_none()) {
        let mut episodes: Vec<&EpisodeView> = ids
            .iter()
            .filter_map(|id| series.episodes.get(id))
            .collect();
        episodes.sort_by_key(|episode| (episode.season_number, episode.episode_number));
        if episodes.is_empty() {
            continue;
        }
        let Some(main_path) = series.new_path(&config, &titles, file, &episodes) else {
            continue;
        };
        let new_path = crate::import::movie_rename::versioned_path(&main_path, name);
        if new_path == file.relative_path {
            continue;
        }
        let (from, to) = (root.join(&file.relative_path), root.join(&new_path));
        if crate::dry_run::active() {
            crate::dry_run::plan_paths(
                pool,
                denkeeper_profiles::Library::Series,
                crate::dry_run::PlannedKind::Rename,
                &series.info.title,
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
                tracing::warn!(from = %from.display(), to = %to.display(), %error, "version file not renamed");
                continue;
            }
        };
        if let Err(error) =
            record_version(pool, &series, *version, file, &episodes, &new_path).await
        {
            if let Err(back) = std::fs::rename(&to, &from) {
                tracing::error!(from = %to.display(), to = %from.display(), %back, "renamed file not moved back");
            }
            return Err(error);
        }
        // The file date and permissions, as the main file's (D93) and a
        // movie version's.
        let air_date_utc = episodes.first().and_then(|episode| episode.air_date_utc);
        let settings = media.clone();
        let placed = to.clone();
        let _ = tokio::task::spawn_blocking(move || {
            crate::import::file_attributes::after_placing(
                &settings,
                &placed,
                air_date_utc,
                &made_folders,
            );
        })
        .await;
        versions_renamed += 1;
    }
    if !renamed.is_empty() || versions_renamed > 0 {
        let folder = root.clone();
        let _ = tokio::task::spawn_blocking(move || remove_empty_subfolders(&folder)).await;
    }
    if !renamed.is_empty() {
        notify(pool, &series, &renamed).await?;
    }
    Ok(Some(RenameResult {
        title: series.info.title.clone(),
        renamed: renamed.len() + versions_renamed,
    }))
}

/// Moves a file within the series folder, its folders made as needed;
/// refuses to replace another file. A destination that is the same file
/// (a change of letter case on a case-insensitive filesystem) is renamed
/// to; that is told by the file itself, not by the names, which on a
/// case-sensitive filesystem may be two files (D181). The new name is
/// taken by a hard link, which fails rather than replace a file that
/// appears in the meantime, where the filesystem has them.
pub(crate) fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    crate::dry_run::writes_allowed()?;
    let already = || {
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "there is already a file at the destination",
        )
    };
    let same_file = match (std::fs::metadata(from), std::fs::metadata(to)) {
        (Ok(from), Ok(to)) => from.dev() == to.dev() && from.ino() == to.ino(),
        _ => false,
    };
    if same_file {
        return std::fs::rename(from, to);
    }
    if to.symlink_metadata().is_ok() {
        return Err(already());
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from).inspect_err(|_| {
            let _ = std::fs::remove_file(to);
        }),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(already()),
        // No hard links here (another filesystem, some network shares).
        Err(_) => std::fs::rename(from, to),
    }
}

/// Upstream's `RemoveEmptySubfolders`: folders under `root` left empty.
pub(crate) fn remove_empty_subfolders(root: &Path) {
    if crate::dry_run::active() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_empty_subfolders(&path);
            if std::fs::read_dir(&path).is_ok_and(|mut inside| inside.next().is_none()) {
                let _ = std::fs::remove_dir(&path);
            }
        }
    }
}

/// A version file's new path and its `EpisodeFileRenamed` history,
/// linked to the version (D186).
async fn record_version(
    pool: &PgPool,
    series: &SeriesFiles,
    version: i32,
    file: &FileQuality,
    episodes: &[&EpisodeView],
    new_path: &str,
) -> Result<(), sqlx::Error> {
    let root = Path::new(&series.path);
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
        series_id: series.info.id,
        episode_ids: episodes.iter().map(|episode| episode.id).collect(),
        source_title: source_path,
        quality: file.quality.clone(),
        languages: file.languages.clone(),
        event_type: "episodeFileRenamed",
        download_id: None,
        data: Value::Object(data),
    }
    .insert_ids(&mut transaction)
    .await?;
    library::link_series_history_version(&mut *transaction, &ids, version).await?;
    transaction.commit().await
}

/// The new path and upstream's `EpisodeFileRenamed` history, one row per
/// episode.
async fn record(
    pool: &PgPool,
    series: &SeriesFiles,
    file: &FileQuality,
    episodes: &[&EpisodeView],
    new_path: &str,
) -> Result<(), sqlx::Error> {
    let root = Path::new(&series.path);
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    library::set_episode_file_path(&mut transaction, file.id, new_path).await?;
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
        json!(file.indexer_flags.to_string()),
    );
    NewHistory {
        series_id: series.info.id,
        episode_ids: episodes.iter().map(|episode| episode.id).collect(),
        source_title: source_path,
        quality: file.quality.clone(),
        languages: file.languages.clone(),
        event_type: "episodeFileRenamed",
        download_id: None,
        data: Value::Object(data),
    }
    .insert(&mut transaction)
    .await?;
    transaction.commit().await
}

/// Upstream's `SeriesRenamedEvent` notice: the files with their old paths.
async fn notify(
    pool: &PgPool,
    series: &SeriesFiles,
    renamed: &[Renamed],
) -> Result<(), sqlx::Error> {
    let stored = library::series_files(pool, series.info.id).await?;
    let root = Path::new(&series.path);
    let mut episode_ids: Vec<i32> = Vec::new();
    let mut files = Vec::new();
    for moved in renamed {
        let Some(file) = stored.iter().find(|file| file.id == moved.file_id) else {
            continue;
        };
        episode_ids.extend(&file.episode_ids);
        let mut notice_file = notice_builder::stored_notice_file(root, file);
        notice_file.previous_path = Some(
            root.join(&moved.previous_relative_path)
                .to_string_lossy()
                .into_owned(),
        );
        notice_file.previous_relative_path = Some(moved.previous_relative_path.clone());
        files.push(notice_file);
    }
    episode_ids.sort_unstable();
    episode_ids.dedup();
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let mut notice = notice_builder::series_notice(
        &mut transaction,
        Event::Rename,
        series.info.id,
        &episode_ids,
    )
    .await?;
    notice.files = files;
    notice_builder::queue(&mut transaction, &notice).await?;
    transaction.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rename_never_replaces_another_file() {
        let folder = tempfile::tempdir().unwrap();
        let from = folder.path().join("show.s01e01.mkv");
        let other = folder.path().join("Show.S01E01.mkv");
        std::fs::write(&from, b"renamed").unwrap();
        std::fs::write(&other, b"another file").unwrap();
        let refused = move_file(&from, &other).unwrap_err();
        assert_eq!(
            refused.kind(),
            std::io::ErrorKind::AlreadyExists,
            "names differing only in case are two files here"
        );
        assert_eq!(std::fs::read(&other).unwrap(), b"another file");

        let to = folder.path().join("Season 1/Show - S01E01.mkv");
        move_file(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"renamed");
        assert!(!from.exists());
    }
}

//! `RescanSeries` (upstream's `DiskScanService`; D28): files in a series
//! folder without a row are matched and added when their episodes have no
//! file; rows whose file is gone are removed.

use std::path::Path;

use denkeeper_db::history::{HistoryEventType, NewHistory};
use denkeeper_db::library::{self, Coverage, EpisodeFileRow, ImportedFile, StoredFile};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_matching::file_match::match_file;
use denkeeper_matching::library::SeriesLibrary;
use denkeeper_parser::language::Language;
use denkeeper_parser::title_parser::parse_path;
use serde_json::{Map, Value, json};

use std::collections::HashMap;

use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::library::EpisodeFilter;

use crate::import::file_attributes;
use crate::import::media_files::{self, LibraryListing};
use crate::notifications::notice_builder;
use crate::search::languages::{file_languages, original_language};
use denkeeper_notifications::Event;

/// What a scan changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScanResult {
    pub added: usize,
    pub removed: usize,
    /// Video files that matched nothing, or episodes that already have one.
    pub unmatched: usize,
    /// Stored files moved to the episodes the chosen numbering reads
    /// their names as (D243).
    pub relinked: usize,
}

/// Scans one series' folder.
///
/// # Errors
/// A database error.
pub async fn scan_series(pool: &PgPool, series_id: i32) -> Result<ScanResult, sqlx::Error> {
    let mut result = ScanResult::default();
    let Some((path, _)) = library::series_location(pool, series_id).await? else {
        return Ok(result);
    };
    let folder = Path::new(&path).to_path_buf();
    let mut media = crate::media_settings::media_management(pool).await?;
    // Dry run (D178): a missing series folder is planned, not made.
    let plan_folder = crate::dry_run::active()
        && media.create_empty_series_folders
        && !media.delete_empty_folders;
    if plan_folder {
        media.create_empty_series_folders = false;
    }
    let listed = {
        let folder = folder.clone();
        let settings = media.clone();
        tokio::task::spawn_blocking(move || {
            if folder.is_dir() {
                media_files::list_library_video_files(&folder).map(Some)
            } else if media_files::is_unreadable_link(&folder) {
                // A linked series folder out of reach (a mount offline?)
                // isn't gone: change nothing.
                tracing::warn!(folder = %folder.display(), "series folder is a link that can't be read; not scanned");
                Ok(None)
            } else if let Some(root) = folder.parent().filter(|root| root.is_dir()) {
                if file_attributes::is_empty(root) {
                    // Upstream: an empty root folder is likely an unmounted
                    // share; change nothing (D93).
                    tracing::warn!(root = %root.display(), "series' root folder is empty; not scanned");
                    return Ok(None);
                }
                // Upstream's "Create Empty Series Folders", unless empty
                // folders are being deleted (D93).
                if settings.create_empty_series_folders && !settings.delete_empty_folders {
                    match std::fs::create_dir(&folder) {
                        Ok(()) => {
                            if let Some(permissions) =
                                file_attributes::Permissions::from_settings(&settings)
                            {
                                permissions.apply(&folder);
                            }
                        }
                        Err(error) => {
                            tracing::warn!(folder = %folder.display(), %error, "series folder not created");
                        }
                    }
                }
                // Upstream: the series folder is gone, so are its files.
                Ok(Some(LibraryListing::default()))
            } else {
                // The root folder itself is missing (an unmounted disk?):
                // change nothing.
                Ok(None)
            }
        })
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)))
    };
    let listing = match listed {
        Ok(Some(listing)) => listing,
        Ok(None) => {
            tracing::warn!(%path, "root folder missing; series not scanned");
            return Ok(result);
        }
        Err(error) => {
            tracing::warn!(%path, %error, "series folder unreadable; not scanned");
            return Ok(result);
        }
    };
    if plan_folder && !tokio::fs::try_exists(&folder).await.unwrap_or(true) {
        crate::dry_run::plan_paths(
            pool,
            denkeeper_profiles::Library::Series,
            crate::dry_run::PlannedKind::CreateFolder,
            &path,
            &folder,
            Path::new(""),
        )
        .await;
    }

    let mut stored = library::series_files(pool, series_id).await?;
    let versions = library::series_versions(pool, Some(&[series_id])).await?;
    let mut version_files = library::episode_version_files(pool, series_id, None).await?;
    // A recorded file behind a link that can't be read is kept as found.
    let found = listing.into_files_keeping(
        &folder,
        stored
            .iter()
            .map(|file| (file.relative_path.as_str(), file.size))
            .chain(
                version_files
                    .iter()
                    .map(|file| (file.relative_path.as_str(), file.size)),
            ),
    );
    let gone: Vec<i32> = stored
        .iter()
        .filter(|file| {
            !found
                .iter()
                .any(|found| found.relative_path == file.relative_path)
        })
        .map(|file| file.id)
        .collect();
    if !gone.is_empty() {
        // Upstream's `MediaFileTableCleanupService`: each file goes with
        // reason `MissingFromDisk`, with `episodeFileDeleted` history
        // (`HistoryService`'s `EpisodeFileDeletedEvent` handler), and
        // connections hear of it.
        let extras = library::episode_files_extras(pool, &gone).await?;
        let rows = library::episode_file_rows(pool, Some(series_id), Some(&gone)).await?;
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        result.removed =
            usize::try_from(library::delete_episode_files(&mut *transaction, &gone).await?)
                .unwrap_or(0);
        for row in rows.iter().filter(|row| !row.episode_ids.is_empty()) {
            missing_file_history(&folder, row)
                .insert(&mut transaction)
                .await?;
        }
        for file in stored
            .iter()
            .filter(|file| gone.contains(&file.id) && !file.episode_ids.is_empty())
        {
            let mut notice = notice_builder::series_notice(
                &mut transaction,
                Event::EpisodeFileDelete,
                series_id,
                &file.episode_ids,
            )
            .await?;
            notice.file = Some(notice_builder::stored_notice_file(Path::new(&path), file));
            notice.delete_reason = Some("MissingFromDisk".to_owned());
            notice_builder::queue(&mut transaction, &notice).await?;
        }
        transaction.commit().await?;
        // Upstream's `ExtraFileService` on `EpisodeFileDeletedEvent`: the
        // gone files' extras go to the recycle bin (D88); their rows went
        // with the files'.
        if !extras.is_empty() {
            let (bin, series_folder) = (media.recycle_bin.clone(), folder.clone());
            crate::blocking::run("recycle episode extras", move || {
                crate::import::extra_files::recycle_extras(&bin, &series_folder, &extras);
            })
            .await;
        }
        // Upstream's `AutoUnmonitorPreviouslyDownloadedEpisodes` (D54).
        if media.auto_unmonitor_previously_downloaded_episodes {
            let episodes: Vec<i32> = stored
                .iter()
                .filter(|file| gone.contains(&file.id))
                .flat_map(|file| file.episode_ids.iter().copied())
                .collect();
            library::set_episodes_monitored(pool, &episodes, false).await?;
        }
    }

    // Extra versions' files (D186): one gone from disk is forgotten; the
    // others, and files named for a version, aren't the main version's.
    for file in version_files.iter().filter(|file| {
        !found
            .iter()
            .any(|found| found.relative_path == file.relative_path)
    }) {
        crate::import::episode_version_files::forget_version_file(
            pool,
            &folder.join(&file.relative_path),
            file,
            "MissingFromDisk",
        )
        .await?;
        result.removed += 1;
    }
    version_files.retain(|file| {
        found
            .iter()
            .any(|found| found.relative_path == file.relative_path)
    });

    let Some(series_library) = library::series_library(pool, series_id).await? else {
        return Ok(result);
    };
    // Upstream's `AggregateLanguage`: the series' language unless the
    // file name says otherwise.
    let original = library::series_search_info(pool, series_id)
        .await?
        .map_or(Language::UNKNOWN, |info| {
            original_language(info.original_language.as_deref())
        });
    // Files an earlier numbering linked to other episodes than the one
    // chosen now reads their names as (D243); not those the user placed
    // in Manual Import (D265).
    let by_hand = library::placed_by_hand(pool, series_id).await?;
    let kept: Vec<&StoredFile> = stored
        .iter()
        .filter(|file| !gone.contains(&file.id) && !by_hand.contains(&file.id))
        .collect();
    let moves = relinks(&series_library, &folder, &kept);
    if !moves.is_empty() {
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        library::relink_episode_files(&mut transaction, series_id, &moves).await?;
        transaction.commit().await?;
        tracing::info!(
            series_id,
            files = moves.len(),
            "disk scan: files moved to the episodes the chosen numbering reads their names as"
        );
        result.relinked = moves.len();
        for (id, coverage) in &moves {
            if let Some(file) = stored.iter_mut().find(|file| file.id == *id) {
                file.episode_ids = coverage.iter().map(|held| held.episode_id).collect();
            }
        }
    }
    let mut held: Vec<i32> = stored
        .iter()
        .filter(|file| !gone.contains(&file.id))
        .flat_map(|file| file.episode_ids.iter().copied())
        .collect();
    // What each version's files hold: a file named for a version is
    // added as the version's when its episodes are free there (D186).
    let mut version_held: Vec<(i32, i32)> = version_files
        .iter()
        .flat_map(|file| {
            file.episode_ids
                .iter()
                .map(move |episode| (file.version_id, *episode))
        })
        .collect();
    for file in found {
        if stored
            .iter()
            .any(|known| known.relative_path == file.relative_path)
            || version_files
                .iter()
                .any(|known| known.relative_path == file.relative_path)
        {
            continue;
        }
        let for_version = crate::import::episode_version_files::version_of_found(
            &file.relative_path,
            &versions,
            &[],
        );
        let Some(parsed) = parse_path(&file.path.to_string_lossy()) else {
            result.unmatched += 1;
            continue;
        };
        let matched = match_file(&series_library, &parsed, &file_name_of(&file.relative_path));
        let ids = matched.episode_ids();
        let taken = match for_version {
            None => ids.iter().any(|id| held.contains(id)),
            Some(version) => ids.iter().any(|id| version_held.contains(&(version, *id))),
        };
        if ids.is_empty() || matched.is_ambiguous() || taken {
            result.unmatched += 1;
            continue;
        }
        // Sonarr's scan reads a library file with Analyse video files on
        // (D241).
        let media_info = if media.enable_media_info {
            crate::media_info::probe::read(&file.path).await
        } else {
            None
        };
        let quality = media_info.as_ref().map_or(parsed.quality, |read| {
            crate::import::import_decision::with_media_info(parsed.quality, read)
        });
        let languages = crate::import::import_decision::with_audio_languages(
            file_languages(original, &[&parsed.languages], &[]),
            media_info.as_ref(),
        );
        let new = ImportedFile {
            series_id,
            relative_path: file.relative_path.clone(),
            size: file.size,
            scene_name: None,
            release_group: parsed.release_group.clone(),
            original_file_path: None,
            release_type: "unknown".to_owned(),
            indexer_flags: 0,
            indexer: None,
            quality: json!(quality),
            languages: json!(languages),
            media_info: media_info.and_then(|read| serde_json::to_value(read).ok()),
            coverage: matched
                .episodes
                .iter()
                .map(|episode| Coverage {
                    episode_id: episode.episode_id,
                    part: episode.part,
                })
                .collect(),
        };
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        match for_version {
            None => {
                library::replace_episode_files(&mut transaction, &[], &new).await?;
                held.extend(ids);
            }
            Some(version) => {
                library::replace_episode_version_files(&mut transaction, version, &[], &new)
                    .await?;
                version_held.extend(ids.into_iter().map(|id| (version, id)));
            }
        }
        transaction.commit().await?;
        result.added += 1;
    }
    if folder.is_dir() {
        // Upstream's `RemoveEmptySeriesFolder` and `UpdateEpisodeFileService`
        // after a scan (D93).
        apply_settings_after_scan(pool, series_id, &folder, &media).await?;
    }
    // Upstream's `SeriesScannedEvent`: extras already in the folder (D87).
    if folder.is_dir() {
        crate::import::existing_extras::import_existing_extras(pool, series_id, &folder).await?;
    }
    tracing::info!(
        series_id,
        added = result.added,
        removed = result.removed,
        "series scanned"
    );
    Ok(result)
}

/// After a scan: empty folders deleted when the settings say so, and each
/// file's date set from its first episode's air time.
/// Whether a scan would read the file at `relative_path` as other
/// episodes than `episode_ids`, without doubt (D265): Manual Import then
/// marks it placed by hand, so the scan's relink leaves it.
pub(crate) fn reads_otherwise(
    library: &SeriesLibrary,
    folder: &Path,
    relative_path: &str,
    episode_ids: &[i32],
) -> bool {
    let Some(parsed) = parse_path(&folder.join(relative_path).to_string_lossy()) else {
        return false;
    };
    let matched = match_file(library, &parsed, &file_name_of(relative_path));
    let mut target = matched.episode_ids();
    target.sort_unstable();
    target.dedup();
    let mut current = episode_ids.to_vec();
    current.sort_unstable();
    current.dedup();
    !target.is_empty() && !matched.is_ambiguous() && target != current
}

/// The stored files to move, with their new coverage (D243): a file is
/// moved when its name now matches other episodes without doubt, and
/// the episodes it holds are another ordering's reading of the same name,
/// so an earlier numbering linked it, not the user. A move that would
/// leave an episode with two files isn't made; Manual Import settles it.
fn relinks(
    library: &SeriesLibrary,
    folder: &Path,
    stored: &[&StoredFile],
) -> Vec<(i32, Vec<Coverage>)> {
    let sorted = |mut ids: Vec<i32>| {
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    let mut moving: Vec<(i32, Vec<Coverage>)> = Vec::new();
    for file in stored {
        let Some(parsed) = parse_path(&folder.join(&file.relative_path).to_string_lossy()) else {
            continue;
        };
        let matched = match_file(library, &parsed, &file_name_of(&file.relative_path));
        let target = sorted(matched.episode_ids());
        let current = sorted(file.episode_ids.clone());
        if target.is_empty() || matched.is_ambiguous() || target == current {
            continue;
        }
        let linked_by_another = matched.alternatives.iter().any(|reading| {
            sorted(
                reading
                    .episodes
                    .iter()
                    .map(|held| held.episode_id)
                    .collect(),
            ) == current
        });
        if !linked_by_another {
            continue;
        }
        let coverage = matched
            .episodes
            .iter()
            .map(|episode| Coverage {
                episode_id: episode.episode_id,
                part: episode.part,
            })
            .collect();
        moving.push((file.id, coverage));
    }
    // Drop the moves that leave an episode with two files, until none do:
    // dropping one keeps its file where it is, which may clash with
    // another move.
    loop {
        let mut holders: HashMap<i32, Vec<i32>> = HashMap::new();
        for file in stored {
            let episodes: Vec<i32> = match moving.iter().find(|(id, _)| *id == file.id) {
                Some((_, coverage)) => coverage.iter().map(|held| held.episode_id).collect(),
                None => file.episode_ids.clone(),
            };
            for episode in sorted(episodes) {
                holders.entry(episode).or_default().push(file.id);
            }
        }
        let before = moving.len();
        moving.retain(|(id, coverage)| {
            coverage.iter().all(|held| {
                holders
                    .get(&held.episode_id)
                    .is_none_or(|files| files == &[*id])
            })
        });
        if moving.len() == before {
            return moving;
        }
    }
}

async fn apply_settings_after_scan(
    pool: &PgPool,
    series_id: i32,
    folder: &Path,
    media: &MediaManagementSettingsResource,
) -> Result<(), sqlx::Error> {
    let mut dates = Vec::new();
    if media.file_date != "none" {
        let filter = EpisodeFilter {
            series_ids: Some(vec![series_id]),
            ..EpisodeFilter::default()
        };
        let episodes: HashMap<i32, _> = library::episode_views(pool, &filter)
            .await?
            .into_iter()
            .map(|episode| (episode.id, episode))
            .collect();
        for file in library::series_files(pool, series_id).await? {
            let first = file
                .episode_ids
                .iter()
                .filter_map(|id| episodes.get(id))
                .min_by_key(|episode| (episode.season_number, episode.episode_number));
            if let Some(when) = first.and_then(|episode| {
                file_attributes::file_date(&media.file_date, episode.air_date_utc)
            }) {
                dates.push((folder.join(&file.relative_path), when));
            }
        }
    }
    let delete_empty = media.delete_empty_folders;
    let folder = folder.to_path_buf();
    crate::blocking::run("set file dates", move || {
        for (path, when) in dates {
            file_attributes::set_file_date(&path, when);
        }
        if delete_empty {
            file_attributes::remove_empty_series_folder(&folder);
        }
    })
    .await;
    Ok(())
}

/// Sonarr's `episodeFileDeleted` history for a file gone from disk
/// (`HistoryService.Handle(EpisodeFileDeletedEvent)`, reason
/// `MissingFromDisk`): a row per episode, the full path as its source.
fn missing_file_history(folder: &Path, row: &EpisodeFileRow) -> NewHistory {
    let mut data = Map::new();
    data.insert("reason".to_owned(), json!("MissingFromDisk"));
    if let Some(group) = &row.release_group {
        data.insert("releaseGroup".to_owned(), json!(group));
    }
    data.insert("size".to_owned(), json!(row.size.to_string()));
    data.insert(
        "indexerFlags".to_owned(),
        json!(row.indexer_flags.to_string()),
    );
    data.insert("releaseType".to_owned(), json!(row.release_type));
    NewHistory {
        series_id: row.series_id,
        episode_ids: row.episode_ids.clone(),
        source_title: folder
            .join(&row.relative_path)
            .to_string_lossy()
            .into_owned(),
        quality: row.quality.clone(),
        languages: row.languages.clone(),
        event_type: HistoryEventType::EpisodeFileDeleted,
        download_id: None,
        data: Value::Object(data),
    }
}

/// A file's own name, for matching its episode title (D254).
fn file_name_of(relative_path: &str) -> String {
    Path::new(relative_path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

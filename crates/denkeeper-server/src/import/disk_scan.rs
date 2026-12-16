//! `RescanSeries` (upstream's `DiskScanService`; D28): files in a series
//! folder without a row are matched and added when their episodes have no
//! file; rows whose file is gone are removed.

use std::path::Path;

use denkeeper_db::library::{self, Coverage, ImportedFile};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_matching::episode_match::match_episodes;
use denkeeper_parser::language::Language;
use denkeeper_parser::title_parser::parse_path;
use serde_json::json;

use crate::import::media_files::list_video_files;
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
    let listed = {
        let folder = folder.clone();
        tokio::task::spawn_blocking(move || {
            if folder.is_dir() {
                list_video_files(&folder).map(Some)
            } else if folder.parent().is_some_and(Path::is_dir) {
                // Upstream: the series folder is gone, so are its files.
                Ok(Some(Vec::new()))
            } else {
                // The root folder itself is missing (an unmounted disk?):
                // change nothing.
                Ok(None)
            }
        })
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)))
    };
    let found = match listed {
        Ok(Some(found)) => found,
        Ok(None) => {
            tracing::warn!(%path, "root folder missing; series not scanned");
            return Ok(result);
        }
        Err(error) => {
            tracing::warn!(%path, %error, "series folder unreadable; not scanned");
            return Ok(result);
        }
    };

    let stored = library::series_files(pool, series_id).await?;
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
        // reason `MissingFromDisk`, and connections hear of it.
        let extras = library::episode_files_extras(pool, &gone).await?;
        let media = crate::media_settings::media_management(pool).await?;
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        result.removed =
            usize::try_from(library::delete_episode_files(&mut *transaction, &gone).await?)
                .unwrap_or(0);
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
            let _ = tokio::task::spawn_blocking(move || {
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
    let mut held: Vec<i32> = stored
        .iter()
        .filter(|file| !gone.contains(&file.id))
        .flat_map(|file| file.episode_ids.iter().copied())
        .collect();
    for file in found {
        if stored
            .iter()
            .any(|known| known.relative_path == file.relative_path)
        {
            continue;
        }
        let Some(parsed) = parse_path(&file.path.to_string_lossy()) else {
            result.unmatched += 1;
            continue;
        };
        let matched = match_episodes(&series_library, &parsed);
        let ids = matched.episode_ids();
        if ids.is_empty() || matched.is_ambiguous() || ids.iter().any(|id| held.contains(id)) {
            result.unmatched += 1;
            continue;
        }
        let new = ImportedFile {
            series_id,
            relative_path: file.relative_path.clone(),
            size: file.size,
            scene_name: None,
            release_group: parsed.release_group.clone(),
            original_file_path: None,
            release_type: "unknown".to_owned(),
            indexer_flags: 0,
            quality: json!(parsed.quality),
            languages: json!(file_languages(original, &[&parsed.languages], &[])),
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
        library::replace_episode_files(&mut transaction, &[], &new).await?;
        transaction.commit().await?;
        held.extend(ids);
        result.added += 1;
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

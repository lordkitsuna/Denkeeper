//! Marking a download failed (upstream's `FailedDownloadService` with the
//! `DownloadFailedEvent` handlers of `BlocklistService`, `HistoryService`,
//! `RedownloadFailedDownloadService` and `DownloadEventHub`; D26): one
//! transaction for the blocklist row, the history, the tracked state and the
//! searches that replace it, then the client removes the download.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use denkeeper_db::blocklist::NewBlocklist;
use denkeeper_db::commands;
use denkeeper_db::commands::command_names;
use denkeeper_db::downloads::{self, TrackedDownload, TrackedState};
use denkeeper_db::history::{HistoryEntry, HistoryEventType, NewHistory};
use denkeeper_db::library::{self, EpisodeFilter};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_profiles::DownloadProtocol;
use denkeeper_profiles::Library;
use serde_json::{Map, Value, json};

use crate::downloads::failed_common::{
    failure_message, from_interactive_search, redownload_allowed, remove_failed_from_client,
    search_command, text, warn_no_grab_history,
};

/// One failed download: its `grabbed` history (newest first, at least one
/// row) and, when it is in a client, its tracked row.
pub struct FailedDownload<'a> {
    pub grabbed: &'a [HistoryEntry],
    pub tracked: Option<&'a TrackedDownload>,
    pub message: String,
    /// Who failed it: an API client, or the failed download handling.
    pub source: Option<String>,
    /// Upstream's `blocklistOnly`: no search for a replacement.
    pub skip_redownload: bool,
    /// Remove it from the client after (the failed download handling);
    /// the queue's removal method decides that itself.
    pub remove_from_client: bool,
}

/// What `source` says when the monitor fails a download.
pub const FAILED_DOWNLOAD_HANDLING: &str = "Denkeeper Failed Download Handling";

/// Upstream's protocol numbers in grab data: 1 usenet, 2 torrent.
fn protocol(data: &Map<String, Value>) -> &'static str {
    if text(data, "protocol") == Some("1") {
        "usenet"
    } else {
        "torrent"
    }
}

/// The blocklist row for the download (upstream's
/// `BlocklistService.Handle(DownloadFailedEvent)`).
#[must_use]
pub fn blocklist_row(failed: &FailedDownload<'_>, episode_ids: &[i32]) -> Option<NewBlocklist> {
    let first = failed.grabbed.first()?;
    let empty = Map::new();
    let data = first.data.as_object().unwrap_or(&empty);
    let protocol = protocol(data);
    let torrent_info_hash = match failed.tracked {
        Some(tracked) if tracked.protocol == DownloadProtocol::Torrent => {
            Some(tracked.view.download_id.clone())
        }
        _ => text(data, "torrentInfoHash").map(str::to_owned),
    };
    Some(NewBlocklist {
        series_id: first.series_id,
        episode_ids: episode_ids.to_vec(),
        source_title: first.source_title.clone(),
        quality: first.quality.clone(),
        languages: first.languages.clone(),
        published_date: text(data, "publishedDate")
            .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
            .map(|date| date.with_timezone(&Utc)),
        size: Some(
            text(data, "size")
                .and_then(|size| size.parse().ok())
                .unwrap_or(0),
        ),
        protocol: protocol.to_owned(),
        indexer: text(data, "indexer").map(str::to_owned),
        indexer_flags: text(data, "indexerFlags")
            .and_then(|flags| flags.parse().ok())
            .unwrap_or(0),
        release_type: text(data, "releaseType").map(str::to_owned),
        message: Some(failed.message.clone()),
        source: failed.source.clone(),
        torrent_info_hash,
    })
}

/// The `downloadFailed` history rows (upstream's `HistoryService`).
fn history_rows(failed: &FailedDownload<'_>, episode_ids: &[i32]) -> Option<NewHistory> {
    let first = failed.grabbed.first()?;
    let empty = Map::new();
    let data = first.data.as_object().unwrap_or(&empty);
    let mut out = Map::new();
    let mut put = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            out.insert(key.to_owned(), Value::String(value));
        }
    };
    put(
        "downloadClient",
        text(data, "downloadClient").map(str::to_owned),
    );
    put(
        "downloadClientName",
        failed
            .tracked
            .map(|tracked| tracked.download_client_name.clone())
            .or_else(|| text(data, "downloadClientName").map(str::to_owned)),
    );
    put("message", Some(failed.message.clone()));
    put("source", failed.source.clone());
    put(
        "releaseGroup",
        text(data, "releaseGroup").map(str::to_owned),
    );
    put(
        "size",
        failed
            .tracked
            .map(|tracked| tracked.view.total_size.to_string())
            .or_else(|| text(data, "size").map(str::to_owned)),
    );
    put(
        "indexer",
        failed
            .tracked
            .and_then(|tracked| tracked.indexer.clone())
            .or_else(|| text(data, "indexer").map(str::to_owned)),
    );
    Some(NewHistory {
        series_id: first.series_id,
        episode_ids: episode_ids.to_vec(),
        source_title: first.source_title.clone(),
        quality: first.quality.clone(),
        languages: first.languages.clone(),
        event_type: HistoryEventType::DownloadFailed,
        download_id: first.download_id.clone(),
        data: Value::Object(out),
    })
}

/// Upstream's `RedownloadFailedDownloadService`: one episode searched on its
/// own, a whole season by season search, the rest by episode search.
#[must_use]
pub fn redownload_commands(
    series_id: i32,
    failed: &[(i32, i32)],
    season_sizes: &BTreeMap<i32, usize>,
) -> Vec<(&'static str, Value)> {
    if let [(episode_id, _)] = failed {
        return vec![(
            command_names::EPISODE_SEARCH,
            json!({ "episodeIds": [episode_id] }),
        )];
    }
    let mut by_season: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
    for (episode_id, season) in failed {
        by_season.entry(*season).or_default().push(*episode_id);
    }
    let mut commands = Vec::new();
    let mut remaining = Vec::new();
    for (season, mut ids) in by_season {
        if season_sizes.get(&season) == Some(&ids.len()) {
            commands.push((
                command_names::SEASON_SEARCH,
                json!({ "seriesId": series_id, "seasonNumber": season }),
            ));
        } else {
            remaining.append(&mut ids);
        }
    }
    if !remaining.is_empty() {
        remaining.sort_unstable();
        commands.push((
            command_names::EPISODE_SEARCH,
            json!({ "episodeIds": remaining }),
        ));
    }
    commands
}

/// Fails the download as one transaction, then asks the client to remove
/// it when the client's settings say so (best effort: D26).
///
/// # Errors
/// A database error; nothing was written then.
pub async fn mark_failed(pool: &PgPool, failed: &FailedDownload<'_>) -> Result<(), sqlx::Error> {
    let Some(first) = failed.grabbed.first() else {
        return Ok(());
    };
    let mut episode_ids: Vec<i32> = Vec::new();
    for row in failed.grabbed {
        if !episode_ids.contains(&row.episode_id) {
            episode_ids.push(row.episode_id);
        }
    }
    let series_episodes = library::episode_views(
        pool,
        &EpisodeFilter {
            series_ids: Some(vec![first.series_id]),
            ..EpisodeFilter::default()
        },
    )
    .await?;
    let mut season_sizes: BTreeMap<i32, usize> = BTreeMap::new();
    for episode in &series_episodes {
        *season_sizes.entry(episode.season_number).or_default() += 1;
    }
    let with_seasons: Vec<(i32, i32)> = episode_ids
        .iter()
        .filter_map(|id| {
            series_episodes
                .iter()
                .find(|episode| episode.id == *id)
                .map(|episode| (*id, episode.season_number))
        })
        .collect();

    // A version's grab fails as the version's (D186): its history linked,
    // the blocklist shared.
    let grab_ids: Vec<i32> = failed.grabbed.iter().map(|row| row.id).collect();
    let version = library::series_history_versions(pool, &grab_ids)
        .await?
        .first()
        .map(|(_, version)| *version);
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    if let Some(row) = blocklist_row(failed, &episode_ids) {
        row.insert(&mut transaction).await?;
    }
    if let Some(history) = history_rows(failed, &episode_ids) {
        let ids = history.insert_ids(&mut transaction).await?;
        if let Some(version) = version {
            library::link_series_history_version(&mut *transaction, &ids, version).await?;
        }
    }
    if let Some(tracked) = failed.tracked {
        downloads::set_tracked_state(&mut *transaction, tracked.id, TrackedState::Failed).await?;
    }
    // Upstream's `RedownloadFailedDownloadService`: as the download client
    // settings say (D53; on by default, also after interactive grabs).
    let interactive = failed
        .grabbed
        .iter()
        .any(|grab| from_interactive_search(&grab.data));
    let redownload = redownload_allowed(pool, interactive).await?;
    if !failed.skip_redownload && redownload {
        // A version's redownload searches for the version, never the
        // main one.
        let commands = match version {
            None => redownload_commands(first.series_id, &with_seasons, &season_sizes),
            Some(version) => vec![(
                command_names::SERIES_VERSIONS_SEARCH,
                json!({ "versionIds": [version], "episodeIds": episode_ids }),
            )],
        };
        for (name, body) in commands {
            commands::push_in(&mut transaction, &search_command(name, body)).await?;
        }
    }
    transaction.commit().await?;
    tracing::info!(title = %first.source_title, message = %failed.message, "download marked failed");

    if let Some(tracked) = failed.tracked.filter(|_| failed.remove_from_client) {
        remove_failed_from_client(pool, tracked, Library::Series).await;
    }
    Ok(())
}

/// Upstream's `ProcessFailed`: each of the client's `failedPending`
/// downloads that Denkeeper grabbed is failed, blocklisted and replaced.
///
/// # Errors
/// A database error.
pub async fn process_failed(pool: &PgPool, client_id: i32) -> Result<usize, sqlx::Error> {
    let mut failed = 0;
    for tracked in
        downloads::tracked_downloads_in_state(pool, client_id, TrackedState::FailedPending).await?
    {
        let grabbed =
            denkeeper_db::history::grabbed_history(pool, &tracked.view.download_id).await?;
        if grabbed.is_empty() {
            warn_no_grab_history(pool, &tracked).await?;
            continue;
        }
        let message = failure_message(&tracked);
        mark_failed(
            pool,
            &FailedDownload {
                grabbed: &grabbed,
                tracked: Some(&tracked),
                message,
                source: Some(FAILED_DOWNLOAD_HANDLING.to_owned()),
                skip_redownload: false,
                remove_from_client: true,
            },
        )
        .await?;
        failed += 1;
    }
    Ok(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redownload_searches_whole_seasons_and_single_episodes() {
        let sizes = BTreeMap::from([(1, 3), (2, 10)]);
        let one = redownload_commands(7, &[(11, 1)], &sizes);
        assert_eq!(one, [("EpisodeSearch", json!({"episodeIds": [11]}))]);
        let pack = redownload_commands(7, &[(11, 1), (12, 1), (13, 1), (21, 2), (20, 2)], &sizes);
        assert_eq!(
            pack,
            [
                ("SeasonSearch", json!({"seriesId": 7, "seasonNumber": 1})),
                ("EpisodeSearch", json!({"episodeIds": [20, 21]})),
            ]
        );
    }
}

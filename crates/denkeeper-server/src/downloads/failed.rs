//! Marking a download failed (upstream's `FailedDownloadService` with the
//! `DownloadFailedEvent` handlers of `BlocklistService`, `HistoryService`,
//! `RedownloadFailedDownloadService` and `DownloadEventHub`; D26): one
//! transaction for the blocklist row, the history, the tracked state and the
//! searches that replace it, then the client removes the download.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use denkeeper_db::blocklist::NewBlocklist;
use denkeeper_db::commands::{self, CommandFlags, NewCommand, Priority, Trigger};
use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::history::{HistoryEntry, NewHistory};
use denkeeper_db::library::{self, EpisodeFilter};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_download::RemoveData;
use serde_json::{Map, Value, json};

use crate::client_cache;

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

fn text<'a>(data: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    data.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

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
        Some(tracked) if tracked.protocol == "torrent" => Some(tracked.view.download_id.clone()),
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
        event_type: "downloadFailed",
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
        return vec![("EpisodeSearch", json!({ "episodeIds": [episode_id] }))];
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
                "SeasonSearch",
                json!({ "seriesId": series_id, "seasonNumber": season }),
            ));
        } else {
            remaining.append(&mut ids);
        }
    }
    if !remaining.is_empty() {
        remaining.sort_unstable();
        commands.push(("EpisodeSearch", json!({ "episodeIds": remaining })));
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
        downloads::set_tracked_state(&mut *transaction, tracked.id, "failed").await?;
    }
    // Upstream's `RedownloadFailedDownloadService`: as the download client
    // settings say (D53; on by default, also after interactive grabs).
    let settings = denkeeper_db::client_settings::download_client_settings(pool).await?;
    let interactive = failed.grabbed.iter().any(|grab| {
        grab.data
            .get("releaseSource")
            .and_then(serde_json::Value::as_str)
            == Some("InteractiveSearch")
    });
    let redownload = settings.auto_redownload_failed
        && (!interactive || settings.auto_redownload_failed_from_interactive_search);
    if !failed.skip_redownload && redownload {
        // A version's redownload searches for the version, never the
        // main one.
        let commands = match version {
            None => redownload_commands(first.series_id, &with_seasons, &season_sizes),
            Some(version) => vec![(
                "SeriesVersionsSearch",
                json!({ "versionIds": [version], "episodeIds": episode_ids }),
            )],
        };
        for (name, body) in commands {
            let command = NewCommand {
                name: name.to_owned(),
                body,
                priority: Priority::Normal,
                trigger: Trigger::Unspecified,
                flags: CommandFlags::default(),
                send_updates_to_client: true,
                update_scheduled_task: false,
                client_user_agent: None,
                max_attempts: 2,
                suppress_messages: false,
            };
            commands::push_in(&mut transaction, &command).await?;
        }
    }
    transaction.commit().await?;
    tracing::info!(title = %first.source_title, message = %failed.message, "download marked failed");

    if let Some(tracked) = failed.tracked.filter(|_| failed.remove_from_client) {
        remove_from_client(pool, tracked).await;
    }
    Ok(())
}

/// Upstream's `DownloadEventHub`: only when the client removes failed
/// downloads and the item can be removed. Failures are logged.
async fn remove_from_client(pool: &PgPool, tracked: &TrackedDownload) {
    if !tracked.view.can_be_removed {
        return;
    }
    let client = match downloads::download_client(pool, tracked.download_client_id).await {
        // A disabled client is left alone (D192).
        Ok(Some(client))
            if client.definition.enable && client.definition.remove_failed_downloads =>
        {
            client
        }
        Ok(_) => return,
        Err(error) => {
            tracing::warn!(%error, "can't read the download's client");
            return;
        }
    };
    let definition = &client.definition;
    let planned = crate::dry_run::Planned {
        library: Some(denkeeper_profiles::Library::Series),
        kind: crate::dry_run::PlannedKind::RemoveDownload,
        subject: &tracked.view.title,
        source: &definition.name,
        target: "",
    };
    if crate::dry_run::instead(pool, &planned).await {
        return;
    }
    let removed = match client_cache::download_client(
        client.id,
        &definition.implementation,
        &definition.settings,
        definition.remove_completed_downloads,
    ) {
        Ok(connection) => connection
            .remove(&tracked.view.download_id, RemoveData::Delete)
            .await
            .map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    if let Err(error) = removed {
        tracing::warn!(client = %definition.name, %error, "failed download not removed from the client");
    }
}

/// Upstream's `ProcessFailed`: each of the client's `failedPending`
/// downloads that Denkeeper grabbed is failed, blocklisted and replaced.
///
/// # Errors
/// A database error.
pub async fn process_failed(pool: &PgPool, client_id: i32) -> Result<usize, sqlx::Error> {
    let mut failed = 0;
    for tracked in downloads::tracked_downloads_in_state(pool, client_id, "failedPending").await? {
        let grabbed =
            denkeeper_db::history::grabbed_history(pool, &tracked.view.download_id).await?;
        if grabbed.is_empty() {
            continue;
        }
        let message = crate::downloads::failed::failure_message(&tracked);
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

/// The failed history's message for a download that reached
/// `failedPending`: the client's message, else upstream's "Failed download
/// detected". Whatever the client's status: a stalled download (D187) is
/// failed with its own message while the client still says downloading.
pub(crate) fn failure_message(tracked: &TrackedDownload) -> String {
    message_or_default(tracked.view.client_message.as_deref())
}

fn message_or_default(message: Option<&str>) -> String {
    message
        .filter(|message| !message.trim().is_empty())
        .map_or_else(|| "Failed download detected".to_owned(), str::to_owned)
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

    #[test]
    fn a_failure_keeps_the_clients_or_the_stalls_message() {
        assert_eq!(
            message_or_default(Some("Download stalled: no progress for 60 minutes")),
            "Download stalled: no progress for 60 minutes"
        );
        assert_eq!(message_or_default(Some("  ")), "Failed download detected");
        assert_eq!(message_or_default(None), "Failed download detected");
    }
}

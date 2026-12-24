//! Failing a movie download (Radarr's `FailedDownloadService` with the
//! `DownloadFailedEvent` handlers of `BlocklistService`, `HistoryService`,
//! `RedownloadFailedDownloadService` and `DownloadEventHub`; D139): one
//! transaction for the blocklist row, the history row, the tracked state
//! and the search that replaces it, then the client removes the download.

use chrono::{DateTime, Utc};
use denkeeper_db::commands::{self, CommandFlags, NewCommand, Priority, Trigger};
use denkeeper_db::downloads::{self, DownloadClientRow, TrackedDownload};
use denkeeper_db::movies::{self, MovieHistoryRow, NewMovieBlocklist, NewMovieHistory};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_download::RemoveData;
use denkeeper_parser::movie_title_parser::parse_movie_title;
use denkeeper_profiles::Library;
use serde_json::{Map, Value, json};

use crate::movie_search::movie_specs::flag_bits;
use crate::search::grab::connect;

/// One failed movie download: the grab (or the history row a user marked
/// failed) and, when it is in a client, its tracked row.
pub struct FailedMovieDownload<'a> {
    pub event: &'a MovieHistoryRow,
    /// The tracked download the failure came with (Radarr's
    /// `TrackedDownload` on the event): its hash, client and size.
    pub tracked: Option<&'a TrackedDownload>,
    /// A tracked row to leave the queue as failed, with or without the
    /// event's download (Radarr's next poll reads the failure back).
    pub failed_row: Option<i32>,
    pub message: String,
    /// Radarr's `SkipRedownload`.
    pub skip_redownload: bool,
    /// Radarr's `DownloadEventHub`: the client removes it, when its
    /// settings say so.
    pub remove_from_client: bool,
}

fn text<'a>(data: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    data.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

/// Radarr's `BlocklistService.Handle(DownloadFailedEvent)`.
#[must_use]
pub fn movie_blocklist_row(failed: &FailedMovieDownload<'_>) -> NewMovieBlocklist {
    let event = failed.event;
    let empty = Map::new();
    let data = event.data.as_object().unwrap_or(&empty);
    NewMovieBlocklist {
        movie_id: event.movie_id,
        source_title: event.source_title.clone(),
        quality_id: event.quality_id,
        revision_version: event.revision_version,
        revision_real: event.revision_real,
        revision_is_repack: event.revision_is_repack,
        languages: event.languages.clone(),
        published_date: text(data, "publishedDate")
            .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
            .map(|date| date.with_timezone(&Utc)),
        size: Some(
            text(data, "size")
                .and_then(|size| size.parse().ok())
                .unwrap_or(0),
        ),
        protocol: if text(data, "protocol") == Some("1") {
            "usenet"
        } else {
            "torrent"
        }
        .to_owned(),
        indexer: text(data, "indexer").map(str::to_owned),
        indexer_flags: text(data, "indexerFlags").map_or(0, flag_bits),
        message: Some(failed.message.clone()),
        torrent_info_hash: match failed.tracked {
            Some(tracked) if tracked.protocol == "torrent" => {
                Some(tracked.view.download_id.clone())
            }
            _ => text(data, "torrentInfoHash").map(str::to_owned),
        },
    }
}

/// Radarr's `HistoryService.Handle(DownloadFailedEvent)`.
fn failed_history(failed: &FailedMovieDownload<'_>) -> NewMovieHistory {
    let event = failed.event;
    let empty = Map::new();
    let data = event.data.as_object().unwrap_or(&empty);
    let tracked = failed.tracked;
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
        tracked.map(|tracked| tracked.download_client_name.clone()),
    );
    put("message", Some(failed.message.clone()));
    put(
        "releaseGroup",
        tracked
            .and_then(|tracked| parse_movie_title(&tracked.view.title, false))
            .and_then(|parsed| parsed.release_group)
            .or_else(|| text(data, "releaseGroup").map(str::to_owned)),
    );
    put(
        "size",
        tracked
            .map(|tracked| tracked.view.total_size.to_string())
            .or_else(|| text(data, "size").map(str::to_owned)),
    );
    put(
        "indexer",
        tracked
            .and_then(|tracked| tracked.indexer.clone())
            .or_else(|| text(data, "indexer").map(str::to_owned)),
    );
    NewMovieHistory {
        movie_id: event.movie_id,
        event_type: "downloadFailed",
        quality_id: event.quality_id,
        revision_version: event.revision_version,
        revision_real: event.revision_real,
        revision_is_repack: event.revision_is_repack,
        source_title: event.source_title.clone(),
        download_id: event.download_id.clone(),
        languages: event.languages.clone(),
        data: Value::Object(out),
    }
}

/// Fails the download as one transaction, then asks the client to remove
/// it when its settings say so (best effort, as the shows': D26).
///
/// # Errors
/// A database error; nothing was written then.
pub async fn mark_movie_failed(
    pool: &PgPool,
    failed: &FailedMovieDownload<'_>,
) -> Result<(), sqlx::Error> {
    let settings = denkeeper_db::client_settings::download_client_settings(pool).await?;
    let interactive = failed.event.data["releaseSource"] == "InteractiveSearch";
    // A version's grab fails as the version's (D186).
    let version = movies::history_versions(pool, &[failed.event.id])
        .await?
        .first()
        .map(|(_, version)| *version);
    // Radarr's `RedownloadFailedDownloadService`; a version's search is
    // its own (D186), never the main one's.
    let redownload = !failed.skip_redownload
        && settings.auto_redownload_failed
        && (!interactive || settings.auto_redownload_failed_from_interactive_search)
        && failed.event.movie_id != 0;
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    movie_blocklist_row(failed).insert(&mut transaction).await?;
    let history_id = failed_history(failed).insert(&mut transaction).await?;
    if let Some(version) = version {
        movies::link_history_version(&mut *transaction, history_id, version).await?;
    }
    if let Some(id) = failed.failed_row {
        downloads::set_tracked_state(&mut *transaction, id, "failed").await?;
    }
    if redownload {
        let (name, body) = match version {
            None => (
                "MoviesSearch",
                json!({ "movieIds": [failed.event.movie_id] }),
            ),
            Some(version) => ("MovieVersionsSearch", json!({ "versionIds": [version] })),
        };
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
    transaction.commit().await?;
    tracing::info!(title = %failed.event.source_title, message = %failed.message, "movie download marked failed");
    if let Some(tracked) = failed.tracked.filter(|_| failed.remove_from_client) {
        remove_failed(pool, tracked).await;
    }
    Ok(())
}

/// Radarr's `DownloadEventHub`: only when the client removes failed
/// downloads and the item can be removed. Failures are logged.
async fn remove_failed(pool: &PgPool, tracked: &TrackedDownload) {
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
    let planned = crate::dry_run::Planned {
        library: Some(Library::Movies),
        kind: crate::dry_run::PlannedKind::RemoveDownload,
        subject: &tracked.view.title,
        source: &client.definition.name,
        target: "",
    };
    if crate::dry_run::instead(pool, &planned).await {
        return;
    }
    if let Err(error) = remove_from(&client, &tracked.view.download_id).await {
        tracing::warn!(client = %client.definition.name, %error, "failed download not removed from the client");
    }
}

/// Removes a download and its data from a movie client.
///
/// # Errors
/// The client's, as text.
pub async fn remove_from(client: &DownloadClientRow, download_id: &str) -> Result<(), String> {
    connect(client, Library::Movies)
        .map_err(|error| error.to_string())?
        .remove(download_id, RemoveData::Delete)
        .await
        .map_err(|error| error.to_string())
}

/// Radarr's `ProcessFailed`: each of the client's `failedPending`
/// downloads Denkeeper grabbed is failed, blocklisted and replaced.
///
/// # Errors
/// A database error.
pub async fn process_failed_movies(pool: &PgPool, client_id: i32) -> Result<usize, sqlx::Error> {
    let mut failed = 0;
    for tracked in downloads::tracked_downloads_in_state(pool, client_id, "failedPending").await? {
        let Some(grab) = movies::movie_grab_of_download(pool, &tracked.view.download_id).await?
        else {
            continue;
        };
        let message = tracked
            .view
            .client_message
            .clone()
            .filter(|message| tracked.view.client_status == "failed" && !message.trim().is_empty())
            .unwrap_or_else(|| "Failed download detected".to_owned());
        mark_movie_failed(
            pool,
            &FailedMovieDownload {
                event: &grab,
                tracked: Some(&tracked),
                failed_row: Some(tracked.id),
                message,
                skip_redownload: false,
                remove_from_client: true,
            },
        )
        .await?;
        failed += 1;
    }
    Ok(failed)
}

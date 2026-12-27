//! The `RefreshMonitoredDownloads` command (upstream's
//! `DownloadMonitoringService.Refresh`): poll every enabled client, the
//! shows', the movies' (D138) then the music's (D177), and write what it
//! holds to `tracked_downloads`, one transaction per client.

use std::collections::HashMap;

use denkeeper_db::commands::{CommandError, HandlerResult};
use denkeeper_db::downloads::{
    self, ClientView, DownloadClientRow, GrabbedFrom, GrabbedVersion, MatchUpdate, TrackedDownload,
    TrackedState, TrackedUpdate,
};
use denkeeper_db::history::{self, HistoryEntry};
use denkeeper_db::library;
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::{
    DownloadClient, DownloadClientError, DownloadClientItem, DownloadItemStatus,
};
use denkeeper_matching::library::SeriesIdentity;
use denkeeper_profiles::Library;

use crate::client_cache;
use crate::downloads::release_match::{ReleaseMatch, SeriesFound, match_release};
use crate::downloads::tracked_state::{HistoryEvent, Known, evaluate, history_state};

/// Polls every enabled client. A client that can't be reached keeps its
/// rows (upstream: "TODO: Stop tracking items for the offline client") and
/// records the error; the command still succeeds, as upstream's.
pub async fn refresh_monitored_downloads(pool: &PgPool) -> HandlerResult {
    // One poll at a time: `RefreshMonitoredDownloads` and the deprecated
    // `CheckForFinishedDownload` are separate commands, and two polls
    // importing the same finished download would place it twice.
    static POLLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _polling = POLLING.lock().await;
    let clients = downloads::download_clients(pool, denkeeper_profiles::Library::Series)
        .await
        .map_err(database)?;
    let movie_clients = downloads::download_clients(pool, denkeeper_profiles::Library::Movies)
        .await
        .map_err(database)?;
    let music_clients = downloads::download_clients(pool, denkeeper_profiles::Library::Music)
        .await
        .map_err(database)?;
    let mut identities = None;
    let mut movie_identities = None;
    let mut music_library = crate::downloads::music_poll::MusicLibrary::default();
    let mut unreachable = Vec::new();
    let mut failed_on_database = None;
    // The clients read this time, the only ones the stall check reads
    // (D192).
    let mut polled_clients = Vec::new();
    let unwatched_gap = crate::downloads::stalled::unwatched_gap(pool)
        .await
        .map_err(database)?;
    let polls = clients
        .iter()
        .map(|client| (client, Library::Series))
        .chain(movie_clients.iter().map(|client| (client, Library::Movies)))
        .chain(music_clients.iter().map(|client| (client, Library::Music)));
    for (client, library) in polls.filter(|(client, _)| client.definition.enable) {
        let polled = match library {
            Library::Series => poll_client(pool, client, &mut identities).await,
            Library::Movies => {
                crate::downloads::movie_poll::poll_movie_client(pool, client, &mut movie_identities)
                    .await
            }
            Library::Music => {
                crate::downloads::music_poll::poll_music_client(pool, client, &mut music_library)
                    .await
            }
        };
        match polled {
            Ok(()) => {
                // Time nobody watched the client isn't standing still.
                if !crate::downloads::stalled::watched_since_last_poll(
                    client,
                    chrono::Utc::now(),
                    unwatched_gap,
                ) {
                    downloads::restart_stall_clocks(pool, client.id)
                        .await
                        .map_err(database)?;
                }
                downloads::record_poll(pool, client.id, None)
                    .await
                    .map_err(database)?;
                polled_clients.push(client.id);
            }
            Err(PollError::Client(error)) => {
                tracing::warn!(client = %client.definition.name, %error, "download client poll failed");
                let message = error.to_string();
                downloads::record_poll(pool, client.id, Some(&message))
                    .await
                    .map_err(database)?;
                unreachable.push(client.definition.name.clone());
            }
            // The other clients are still polled; the command fails at
            // the end.
            Err(PollError::Database(error)) => {
                tracing::error!(client = %client.definition.name, %error, "download client poll failed on the database");
                failed_on_database.get_or_insert(error);
            }
        }
    }
    if let Some(error) = failed_on_database {
        return Err(database(error));
    }
    // Downloads that stopped moving, failed as failed ones (D187); only
    // of the clients just read, enabled and answering (D192).
    crate::downloads::stalled::fail_stalled(pool, &polled_clients)
        .await
        .map_err(database)?;
    if unreachable.is_empty() {
        Ok(Some("Completed".to_owned()))
    } else {
        Ok(Some(format!("Unable to reach: {}", unreachable.join(", "))))
    }
}

pub(crate) enum PollError {
    Client(DownloadClientError),
    Database(denkeeper_db::sqlx::Error),
}

impl From<denkeeper_db::sqlx::Error> for PollError {
    fn from(error: denkeeper_db::sqlx::Error) -> Self {
        Self::Database(error)
    }
}

fn database(error: denkeeper_db::sqlx::Error) -> CommandError {
    CommandError::new(format!(
        "Database error while refreshing downloads: {error}"
    ))
}

/// One client's poll. `identities` is loaded once per command, on the first
/// title that needs matching.
async fn poll_client(
    pool: &PgPool,
    client: &DownloadClientRow,
    identities: &mut Option<Vec<SeriesIdentity>>,
) -> Result<(), PollError> {
    let definition = &client.definition;
    let connection = client_cache::download_client(
        client.id,
        &definition.implementation,
        &definition.settings,
        definition.remove_completed_downloads,
    )
    .map_err(PollError::Client)?
    .with_path_mappings(crate::downloads::path_mappings::path_mappings(pool).await?);
    let items = connection.items().await.map_err(PollError::Client)?;
    let present: Vec<String> = items.iter().map(|item| item.download_id.clone()).collect();
    let existing = downloads::tracked_downloads_for_poll(pool, client.id, &present).await?;
    let existing: HashMap<&str, &downloads::TrackedDownload> = existing
        .iter()
        .map(|row| (row.view.download_id.as_str(), row))
        .collect();

    // A download without a grab time may still be one Denkeeper grabbed,
    // its row gone with a deleted client: its grab is in the history
    // (upstream's `TrackDownload` reads it), read for all at once (D181).
    let ungrabbed: Vec<String> = items
        .iter()
        .filter(|item| {
            existing
                .get(item.download_id.as_str())
                .is_none_or(|row| row.added.is_none())
        })
        .map(|item| item.download_id.clone())
        .collect();
    let mut all_grabs: HashMap<String, Vec<HistoryEntry>> = HashMap::new();
    for grab in history::grabbed_history_of_downloads(pool, &ungrabbed).await? {
        if let Some(download_id) = grab.download_id.clone() {
            all_grabs.entry(download_id).or_default().push(grab);
        }
    }
    // And what became of those since: one imported, failed or ignored
    // comes back so (upstream's `GetStateFromHistory`).
    let regrabbed: Vec<String> = all_grabs.keys().cloned().collect();
    let mut all_outcomes: HashMap<String, Vec<HistoryEntry>> = HashMap::new();
    for event in history::download_outcomes_of_downloads(pool, &regrabbed).await? {
        if let Some(download_id) = event.download_id.clone() {
            all_outcomes.entry(download_id).or_default().push(event);
        }
    }

    let mut updates = Vec::with_capacity(items.len());
    for item in &items {
        let known = existing.get(item.download_id.as_str()).copied();
        let grab_rows = all_grabs.remove(&item.download_id).unwrap_or_default();
        let grab = series_grab(pool, &grab_rows).await?;
        let from_grab = grab.is_some();
        // Only a row starting over takes the history's state; one the
        // user or an import moved on keeps its own.
        let finished = match (&grab, grab_rows.first()) {
            (Some(grab), Some(newest))
                if known.is_none_or(|row| row.state == TrackedState::Downloading) =>
            {
                let outcomes = all_outcomes.remove(&item.download_id).unwrap_or_default();
                let events: Vec<HistoryEvent<'_>> = outcomes.iter().map(series_event).collect();
                history_state(
                    Library::Series,
                    &series_event(newest),
                    &grab.episode_ids,
                    &events,
                )
            }
            _ => None,
        };
        let stored = known.filter(|row| !from_grab && !needs_match(row, &item.title));
        let (matched, new_match) = match stored {
            Some(row) => (stored_match(row), None),
            None => {
                if identities.is_none() {
                    *identities = Some(library::series_identities(pool).await?);
                }
                let loaded = identities.as_deref().unwrap_or_default();
                let by_title = match_release(pool, loaded, &item.title).await?;
                let matched = match &grab {
                    Some(grab) => grab.release_match(&by_title),
                    None => by_title,
                };
                let update = MatchUpdate {
                    title: item.title.clone(),
                    series_id: matched.series_id(),
                    episode_ids: matched.episode_ids.clone(),
                    movie_id: None,
                    artist_id: None,
                    album_ids: Vec::new(),
                    ambiguous: matched.episodes_ambiguous,
                    grabbed: grab.map(|grab| grab.grabbed),
                };
                (matched, Some(update))
            }
        };
        // The same match again writes nothing.
        let new_match = new_match.filter(|update| !known.is_some_and(|row| update.same_as(row)));
        let state = Known {
            state: known.map_or(TrackedState::Downloading, |row| row.state),
            grabbed: known.is_some_and(|row| row.added.is_some()) || from_grab,
        };
        let update = match finished.or_else(|| evaluate(state, item, &matched)) {
            Some(evaluation) => TrackedUpdate {
                view: client_view(item),
                state: evaluation.state,
                status: evaluation.status.to_owned(),
                status_messages: evaluation.messages,
                matched: new_match,
                on_hold: item.on_hold,
                read_state: known.map(|row| row.state),
            },
            None => {
                // Past the checks: keep what was decided.
                let row = known.expect("evaluate keeps the state only of stored rows");
                TrackedUpdate {
                    view: client_view(item),
                    state: row.state,
                    status: row.status.clone(),
                    status_messages: row.status_messages.clone(),
                    matched: new_match,
                    on_hold: item.on_hold,
                    read_state: Some(row.state),
                }
            }
        };
        updates.push(update);
    }
    downloads::apply_poll(pool, client.id, &definition.protocol, &updates).await?;
    crate::downloads::failed::process_failed(pool, client.id).await?;
    // Upstream's completed download handling: off leaves finished downloads
    // for a manual import (D53).
    if denkeeper_db::client_settings::download_client_settings(pool)
        .await?
        .enable_completed_download_handling
    {
        crate::import::import_download::process_imports(pool, client.id).await?;
    }
    crate::notifications::manual_interaction::announce_blocked(
        pool,
        client.id,
        &definition.implementation,
    )
    .await?;
    mark_imported(pool, Library::Series, client.id, &connection).await?;
    if definition.remove_completed_downloads {
        remove_imported(
            pool,
            denkeeper_profiles::Library::Series,
            client.id,
            &connection,
        )
        .await?;
    }
    record_folders(pool, client.id, &connection).await?;
    Ok(())
}

/// Upstream's `DownloadEventHub.Handle(DownloadCompletedEvent)` first
/// step, `MarkItemAsImported`: each download whose import completed since
/// the last poll (here or by a manual import) is moved to the client's
/// post-import category, once, whether or not completed downloads are
/// removed. `connection` is the library's copy of the client, so the
/// library's own category is used. The client decides what marking means
/// (nothing without a post-import category); a failure is only logged.
pub(crate) async fn mark_imported(
    pool: &PgPool,
    library: denkeeper_profiles::Library,
    client_id: i32,
    connection: &DownloadClient,
) -> Result<(), PollError> {
    for mark in downloads::claim_imported_marks(pool, client_id).await? {
        tracing::debug!(title = %mark.title, client_id, "marking download as imported");
        let planned = crate::dry_run::Planned {
            library: Some(library),
            kind: crate::dry_run::PlannedKind::MarkImported,
            subject: &mark.title,
            source: "",
            target: "",
        };
        if crate::dry_run::instead(pool, &planned).await {
            continue;
        }
        if let Err(error) = connection.mark_imported(&mark.download_id).await {
            tracing::warn!(title = %mark.title, %error, "couldn't mark the download as imported");
        }
    }
    Ok(())
}

/// Upstream's `RemoveCompletedDownloads`: an imported download goes from
/// the client once the client allows it (seed goal reached) and holds it
/// whole ([`finished_in_client`]); the next poll finds it gone.
pub(crate) async fn remove_imported(
    pool: &PgPool,
    library: denkeeper_profiles::Library,
    client_id: i32,
    connection: &DownloadClient,
) -> Result<(), PollError> {
    for row in
        downloads::tracked_downloads_in_state(pool, client_id, TrackedState::Imported).await?
    {
        if row.view.can_be_removed
            && finished_in_client(&row.view)
            && !crate::dry_run::instead(
                pool,
                &crate::dry_run::Planned {
                    library: Some(library),
                    kind: crate::dry_run::PlannedKind::RemoveDownload,
                    subject: &row.view.title,
                    source: "",
                    target: "",
                },
            )
            .await
            && let Err(error) = connection
                .remove(
                    &row.view.download_id,
                    denkeeper_download::RemoveData::Delete,
                )
                .await
        {
            tracing::warn!(title = %row.view.title, %error, "imported download not removed");
        }
    }
    Ok(())
}

/// Whether the client has the whole download: upstream's guard (not
/// `Downloading`) widened to queued and paused items and to any with bytes
/// left. A manual import can make a download `imported` before the client
/// finished it, and a client may call such a download removable (a
/// stopped torrent under Transmission's global idle limit, a paused
/// SABnzbd job): removing it would delete its data half downloaded. A
/// stored status no [`DownloadItemStatus`] spells counts as finished.
fn finished_in_client(view: &ClientView) -> bool {
    let status = view.client_status.parse::<DownloadItemStatus>();
    view.remaining_size <= 0
        && !matches!(
            status,
            Ok(DownloadItemStatus::Downloading
                | DownloadItemStatus::Queued
                | DownloadItemStatus::Paused)
        )
}

/// How often the poll re-reads a client's folders for the health checks.
const FOLDERS_EVERY_MINUTES: i32 = 15;

/// Stores the client's folders (D15, D36) when they're due. A client that
/// can't say is left as last read: health shouldn't flap on one bad call.
pub(crate) async fn record_folders(
    pool: &PgPool,
    client_id: i32,
    connection: &DownloadClient,
) -> Result<(), PollError> {
    if !downloads::folders_due(pool, client_id, FOLDERS_EVERY_MINUTES).await? {
        return Ok(());
    }
    match connection.folders().await {
        Ok(folders) => {
            let stored = serde_json::json!({
                "completed": folders.completed,
                "incomplete": folders.incomplete,
                "foreign": folders.foreign_in_completed,
            });
            downloads::record_folders(pool, client_id, &stored).await?;
        }
        Err(error) => tracing::debug!(client_id, %error, "client folders not read"),
    }
    Ok(())
}

/// A row is matched again when its title changed or nothing matched yet
/// (the series may have been added since). A grabbed download keeps what
/// the grab recorded: the release's match or the user's declared episodes
/// (D14), as upstream trusts its grab history. (A row without a grab
/// time whose grab is in the history takes the grab's match first:
/// [`series_grab`].)
fn needs_match(row: &TrackedDownload, title: &str) -> bool {
    if row.added.is_some() {
        return false;
    }
    row.matched_title.as_deref() != Some(title) || row.series_id.is_none()
}

/// A download's grab read back from the history: what the grab wrote on
/// its tracked download.
struct SeriesGrab {
    series_id: i32,
    /// In release order.
    episode_ids: Vec<i32>,
    /// The user said what the release holds (D14).
    declared: bool,
    grabbed: GrabbedFrom,
}

impl SeriesGrab {
    /// The grab's match, as [`record_grab`](downloads::record_grab) wrote
    /// it. The grab's ambiguity isn't in the history: it was the title's,
    /// so a title naming the same series gives it again; declared
    /// episodes are never ambiguous.
    fn release_match(&self, by_title: &ReleaseMatch) -> ReleaseMatch {
        ReleaseMatch {
            series: SeriesFound::Found(self.series_id),
            episode_ids: self.episode_ids.clone(),
            episodes_ambiguous: !self.declared
                && by_title.series_id() == Some(self.series_id)
                && by_title.episodes_ambiguous,
        }
    }
}

/// The newest grab's series with every episode grabbed for it under the
/// download id, as upstream's `TrackDownload` reads them, with the grab's
/// time, indexer and version (D186). `rows` are the download's `grabbed`
/// rows, the newest grab's first.
async fn series_grab(
    pool: &PgPool,
    rows: &[HistoryEntry],
) -> Result<Option<SeriesGrab>, denkeeper_db::sqlx::Error> {
    let Some(newest) = rows.first() else {
        return Ok(None);
    };
    let mut episode_ids: Vec<i32> = Vec::new();
    for row in rows.iter().filter(|row| row.series_id == newest.series_id) {
        if !episode_ids.contains(&row.episode_id) {
            episode_ids.push(row.episode_id);
        }
    }
    let version = library::series_history_versions(pool, &[newest.id])
        .await?
        .first()
        .map(|(_, version)| GrabbedVersion::Series(*version));
    Ok(Some(SeriesGrab {
        series_id: newest.series_id,
        episode_ids,
        declared: newest.data["declared"] == "true",
        grabbed: GrabbedFrom {
            added: newest.date,
            indexer: newest.data["indexer"].as_str().map(str::to_owned),
            version,
        },
    }))
}

/// A history row as [`history_state`] reads it.
fn series_event(row: &HistoryEntry) -> HistoryEvent<'_> {
    HistoryEvent {
        event_type: row.event_type.into(),
        date: row.date,
        id: row.id,
        episode_id: Some(row.episode_id),
        data: &row.data,
    }
}

/// The stored match, as the state rules read it.
fn stored_match(row: &TrackedDownload) -> ReleaseMatch {
    ReleaseMatch {
        series: row
            .series_id
            .map_or(SeriesFound::NotFound, SeriesFound::Found),
        episode_ids: row.episode_ids.clone(),
        episodes_ambiguous: row.match_ambiguous,
    }
}

pub(crate) fn client_view(item: &DownloadClientItem) -> ClientView {
    ClientView {
        download_id: item.download_id.clone(),
        title: item.title.clone(),
        category: item.category.clone(),
        output_path: item.output_path.clone(),
        total_size: item.total_size,
        remaining_size: item.remaining_size,
        remaining_ms: item
            .remaining_time
            .and_then(|time| i64::try_from(time.as_millis()).ok()),
        seed_ratio: item.seed_ratio,
        client_status: item.status.as_str().to_owned(),
        client_message: item.message.clone(),
        can_be_removed: item.can_be_removed,
        can_move_files: item.can_move_files,
        has_post_import_category: item.has_post_import_category,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(client_status: &str, remaining_size: i64) -> ClientView {
        ClientView {
            download_id: "HASH".to_owned(),
            title: "Droned.S01E01.1080p".to_owned(),
            category: None,
            output_path: "/downloads/Droned.S01E01.1080p".to_owned(),
            total_size: 1000,
            remaining_size,
            remaining_ms: None,
            seed_ratio: None,
            client_status: client_status.to_owned(),
            client_message: None,
            can_be_removed: true,
            can_move_files: true,
            has_post_import_category: false,
        }
    }

    #[test]
    fn only_a_whole_download_the_client_is_done_with_is_finished() {
        let cases = [
            ("completed", 0, true),
            ("warning", 0, true),
            ("failed", 0, true),
            ("downloading", 0, false),
            ("queued", 0, false),
            ("paused", 0, false),
            ("completed", 1, false),
        ];
        for (status, remaining, finished) in cases {
            assert_eq!(
                finished_in_client(&view(status, remaining)),
                finished,
                "{status} with {remaining} bytes left"
            );
        }
    }
}

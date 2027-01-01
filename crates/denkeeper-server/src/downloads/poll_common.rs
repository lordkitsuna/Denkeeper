//! What the three libraries' client polls share (D200): history rows
//! grouped by download, the state a lost download comes back in (D205,
//! D206), the row written for each download, and the steps after the
//! poll. Matching and the checks stay each library's.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use chrono::DateTime;
use chrono::Utc;
use denkeeper_db::downloads::{
    self, DownloadClientRow, MatchUpdate, TrackedDownload, TrackedState, TrackedUpdate,
};
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::{DownloadClient, DownloadClientItem};
use denkeeper_profiles::Library;

use crate::downloads::monitor::{self, PollError};
use crate::downloads::tracked_state::{self, Evaluation, HistoryEvent, Known};
use crate::folders::Folders;

/// Rows grouped by their download id, each group in the order read; a
/// row without a download id is left out.
pub(crate) fn by_download<R>(
    rows: Vec<R>,
    download_id: impl Fn(&R) -> Option<&str>,
) -> HashMap<String, Vec<R>> {
    let mut grouped: HashMap<String, Vec<R>> = HashMap::new();
    for row in rows {
        let Some(id) = download_id(&row).map(str::to_owned) else {
            continue;
        };
        grouped.entry(id).or_default().push(row);
    }
    grouped
}

/// The state a lost download (D205) comes back in, from what its grab's
/// later history left (upstream's `GetStateFromHistory`; D206). Only a
/// row starting over (none, or still `downloading`) takes it; one the
/// user or an import moved on keeps its own (`None`). `grab` is the
/// newest grab, `grabbed` the episodes grabbed under the download id
/// (empty outside the shows). `outcomes` holds the polled downloads'
/// history since their grabs, by download id: `download_id`'s are taken
/// out when they are read.
pub(crate) fn state_from_history<R>(
    library: Library,
    known: Option<&TrackedDownload>,
    grab: &R,
    grabbed: &[i32],
    outcomes: &mut HashMap<String, Vec<R>>,
    download_id: &str,
    event: impl Fn(&R) -> HistoryEvent<'_>,
) -> Option<Evaluation> {
    if !known.is_none_or(|row| row.state == TrackedState::Downloading) {
        return None;
    }
    let rows = outcomes.remove(download_id).unwrap_or_default();
    let events: Vec<HistoryEvent<'_>> = rows.iter().map(&event).collect();
    tracked_state::history_state(library, &event(grab), grabbed, &events)
}

/// What the checks know of a download: the stored state (`downloading`
/// for a new one) and whether Denkeeper grabbed it, by the row's grab
/// time or, with `grab_in_history`, a grab the history holds for it.
pub(crate) fn known_state(known: Option<&TrackedDownload>, grab_in_history: bool) -> Known {
    Known {
        state: known.map_or(TrackedState::Downloading, |row| row.state),
        grabbed: known.is_some_and(|row| row.added.is_some()) || grab_in_history,
    }
}

/// The row a poll writes for `item`: the client's view with the state the
/// checks decided (`evaluation`), or, past the checks (`None`), the state,
/// status and messages `known` holds. `matched` is written only when it
/// differs from the stored match. The state read goes with it, so a queue
/// action since stands (D206).
///
/// # Panics
/// With no `evaluation` for a download without a stored row: the checks
/// keep only a stored state.
pub(crate) fn tracked_update(
    known: Option<&TrackedDownload>,
    item: &DownloadClientItem,
    evaluation: Option<Evaluation>,
    matched: Option<MatchUpdate>,
) -> TrackedUpdate {
    // The same match again writes nothing.
    let matched = matched.filter(|update| !known.is_some_and(|row| update.same_as(row)));
    match evaluation {
        Some(evaluation) => TrackedUpdate {
            view: monitor::client_view(item),
            state: evaluation.state,
            status: evaluation.status.to_owned(),
            status_messages: evaluation.messages,
            matched,
            on_hold: item.on_hold,
            read_state: known.map(|row| row.state),
        },
        None => {
            // Past the checks: keep what was decided.
            let row = known.expect("evaluate keeps the state only of stored rows");
            TrackedUpdate {
                view: monitor::client_view(item),
                state: row.state,
                status: row.status.clone(),
                status_messages: row.status_messages.clone(),
                matched,
                on_hold: item.on_hold,
                read_state: Some(row.state),
            }
        }
    }
}

/// A library's step after its poll, running over the client's rows.
pub(crate) type StepFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, denkeeper_db::sqlx::Error>> + Send + 'a>>;

/// A library's step over one client's downloads: the pool and the
/// client's id.
pub(crate) type ClientStep = for<'a> fn(&'a PgPool, i32) -> StepFuture<'a, usize>;

/// A library's import of one client's finished downloads: the pool, the
/// folders the metadata files take covers from, and the client's id.
pub(crate) type ImportStep = for<'a> fn(&'a PgPool, &'a Folders, i32) -> StepFuture<'a, usize>;

/// A library's announcement of newly blocked imports: the pool, the
/// client's id and its implementation.
pub(crate) type AnnounceStep = for<'a> fn(&'a PgPool, i32, &'a str) -> StepFuture<'a, ()>;

/// The library's own steps in [`after_poll`], as plain functions (D200).
pub(crate) struct PollHooks {
    /// Fails the client's `failedPending` downloads.
    pub(crate) fail: ClientStep,
    /// Imports its `importPending` ones (completed download handling).
    pub(crate) import: ImportStep,
    /// Announces imports newly blocked (upstream's
    /// `ManualInteractionRequiredEvent`); `None` for music, which has no
    /// such notice here.
    pub(crate) announce_blocked: Option<AnnounceStep>,
}

/// One client's poll, ready to write: when the poll began listing the
/// client (the database's clock), and the row for each download listed.
pub(crate) struct Polled {
    /// Read before the client was asked: rows tracked since (a grab made
    /// while the poll ran) aren't marked gone for missing from the
    /// listing.
    pub(crate) listed_at: DateTime<Utc>,
    pub(crate) updates: Vec<TrackedUpdate>,
}

/// The steps after a client's poll, in this order: write `polled`, fail
/// the failed, import the finished (off with completed download handling,
/// D53, leaving them for a manual import), announce the blocked, mark the
/// imported in the client, remove those it is done with when the client
/// removes completed downloads, remove the downloads waiting for removal
/// whose later removal is due, remove the singles a season pack replaced
/// once they have seeded (D257), and record its folders. `connection` is
/// the library's copy of the client, so its own categories are used; the
/// imports take covers from `folders`.
pub(crate) async fn after_poll(
    pool: &PgPool,
    folders: &Folders,
    library: Library,
    client: &DownloadClientRow,
    connection: &DownloadClient,
    polled: &Polled,
    hooks: &PollHooks,
) -> Result<(), PollError> {
    let definition = &client.definition;
    downloads::apply_poll(
        pool,
        client.id,
        &definition.protocol,
        polled.listed_at,
        &polled.updates,
    )
    .await?;
    (hooks.fail)(pool, client.id).await?;
    if denkeeper_db::client_settings::download_client_settings(pool)
        .await?
        .enable_completed_download_handling
    {
        (hooks.import)(pool, folders, client.id).await?;
    }
    if let Some(announce) = hooks.announce_blocked {
        announce(pool, client.id, definition.implementation.as_str()).await?;
    }
    monitor::mark_imported(pool, library, client.id, connection).await?;
    if definition.remove_completed_downloads {
        monitor::remove_imported(pool, library, client.id, connection).await?;
    }
    // Chosen for each download, so whatever Remove Completed says.
    crate::downloads::awaiting_removal::remove_due(pool, library, client.id, connection).await?;
    // The singles a season pack replaced, once seeded (D257).
    crate::season_packs::replacement::remove_seeded_singles(pool, library, client.id, connection)
        .await?;
    monitor::record_folders(pool, client.id, connection).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use chrono::Utc;
    use denkeeper_db::downloads::{ClientView, StatusMessage};
    use denkeeper_download::DownloadItemStatus;
    use denkeeper_profiles::DownloadProtocol;

    use super::*;

    fn item(on_hold: bool) -> DownloadClientItem {
        DownloadClientItem {
            download_id: "HASH".to_owned(),
            title: "Droned.S01E01.1080p".to_owned(),
            category: None,
            output_path: "/downloads/Droned.S01E01.1080p".to_owned(),
            total_size: 1000,
            remaining_size: 0,
            remaining_time: None,
            seed_ratio: None,
            added: None,
            seeding_time: None,
            status: DownloadItemStatus::Completed,
            message: None,
            can_be_removed: false,
            can_move_files: false,
            has_post_import_category: false,
            on_hold,
        }
    }

    fn row(state: TrackedState) -> TrackedDownload {
        let date: DateTime<Utc> = DateTime::from_timestamp(1_700_000_000, 0).expect("a date");
        TrackedDownload {
            id: 1,
            download_client_id: 1,
            download_client_name: "Client".to_owned(),
            protocol: DownloadProtocol::Torrent,
            view: ClientView {
                download_id: "HASH".to_owned(),
                title: "Droned.S01E01.1080p".to_owned(),
                category: None,
                output_path: "/downloads/Droned.S01E01.1080p".to_owned(),
                total_size: 1000,
                remaining_size: 500,
                remaining_ms: None,
                seed_ratio: None,
                client_status: "downloading".to_owned(),
                client_message: None,
                can_be_removed: false,
                can_move_files: false,
                has_post_import_category: false,
            },
            state,
            status: "warning".to_owned(),
            status_messages: vec![StatusMessage {
                title: "Droned.S01E01.1080p".to_owned(),
                messages: vec!["stored".to_owned()],
            }],
            series_id: Some(7),
            episode_ids: vec![70],
            movie_id: None,
            artist_id: None,
            album_ids: Vec::new(),
            matched_title: Some("Droned.S01E01.1080p".to_owned()),
            match_ambiguous: false,
            added: None,
            indexer: None,
            first_seen: date,
            last_seen: date,
            gone_at: None,
        }
    }

    fn series_match(series_id: i32) -> MatchUpdate {
        MatchUpdate {
            title: "Droned.S01E01.1080p".to_owned(),
            series_id: Some(series_id),
            episode_ids: vec![70],
            movie_id: None,
            artist_id: None,
            album_ids: Vec::new(),
            ambiguous: false,
            grabbed: None,
        }
    }

    fn evaluation(state: TrackedState) -> Evaluation {
        Evaluation {
            state,
            status: "ok",
            messages: Vec::new(),
        }
    }

    #[test]
    fn a_new_download_takes_what_the_checks_decided() {
        let update = tracked_update(
            None,
            &item(true),
            Some(evaluation(TrackedState::ImportPending)),
            Some(series_match(7)),
        );
        assert_eq!(
            update.view,
            monitor::client_view(&item(true)),
            "the client's view"
        );
        assert_eq!(
            update.state,
            TrackedState::ImportPending,
            "the checks' state"
        );
        assert_eq!(update.status, "ok", "the checks' status");
        assert!(
            update.status_messages.is_empty(),
            "the checks' messages: {:?}",
            update.status_messages
        );
        assert_eq!(update.matched, Some(series_match(7)), "a new row's match");
        assert!(update.on_hold, "the client's hold");
        assert_eq!(update.read_state, None, "not tracked when read");
    }

    #[test]
    fn a_stored_download_records_the_state_it_was_read_in() {
        let stored = row(TrackedState::Downloading);
        let update = tracked_update(
            Some(&stored),
            &item(false),
            Some(evaluation(TrackedState::ImportPending)),
            None,
        );
        assert_eq!(
            update.state,
            TrackedState::ImportPending,
            "the checks' state"
        );
        assert_eq!(
            update.read_state,
            Some(TrackedState::Downloading),
            "the state read"
        );
        assert_eq!(
            update.view,
            monitor::client_view(&item(false)),
            "the client's view"
        );
    }

    #[test]
    fn past_the_checks_a_download_keeps_what_was_decided() {
        let stored = row(TrackedState::Importing);
        let update = tracked_update(Some(&stored), &item(false), None, None);
        assert_eq!(update.state, TrackedState::Importing, "the stored state");
        assert_eq!(update.status, "warning", "the stored status");
        assert_eq!(
            update.status_messages, stored.status_messages,
            "the stored messages"
        );
        assert_eq!(
            update.read_state,
            Some(TrackedState::Importing),
            "the state read"
        );
        assert_eq!(
            update.view,
            monitor::client_view(&item(false)),
            "the client's new view"
        );
    }

    #[test]
    fn the_same_match_again_writes_nothing() {
        let stored = row(TrackedState::Downloading);
        let same = tracked_update(
            Some(&stored),
            &item(false),
            Some(evaluation(TrackedState::Downloading)),
            Some(series_match(7)),
        );
        assert_eq!(same.matched, None, "the stored match again");
        let other = tracked_update(
            Some(&stored),
            &item(false),
            Some(evaluation(TrackedState::Downloading)),
            Some(series_match(8)),
        );
        assert_eq!(other.matched, Some(series_match(8)), "another series");
    }

    #[test]
    #[should_panic(expected = "evaluate keeps the state only of stored rows")]
    fn no_state_for_a_new_download_is_a_bug() {
        let _update = tracked_update(None, &item(false), None, None);
    }

    #[test]
    fn rows_are_grouped_by_download_in_order() {
        let rows = vec![(Some("A"), 1), (None, 2), (Some("B"), 3), (Some("A"), 4)];
        let grouped = by_download(rows, |row| row.0);
        assert_eq!(grouped.len(), 2, "two downloads: {grouped:?}");
        assert_eq!(
            grouped["A"],
            vec![(Some("A"), 1), (Some("A"), 4)],
            "in the order read"
        );
        assert_eq!(grouped["B"], vec![(Some("B"), 3)], "the other download");
    }

    #[test]
    fn a_grab_time_or_a_grab_in_the_history_counts_as_grabbed() {
        assert_eq!(
            known_state(None, false),
            Known {
                state: TrackedState::Downloading,
                grabbed: false
            },
            "a new download"
        );
        assert!(known_state(None, true).grabbed, "a grab in the history");
        let mut stored = row(TrackedState::ImportBlocked);
        assert_eq!(
            known_state(Some(&stored), false),
            Known {
                state: TrackedState::ImportBlocked,
                grabbed: false
            },
            "the stored state"
        );
        stored.added = Some(stored.first_seen);
        assert!(known_state(Some(&stored), false).grabbed, "a grab time");
    }
}

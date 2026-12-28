//! Downloads waiting for removal (`awaitingRemoval`; Denkeeper's own).
//! Upstream marks a download whose files are all "not an upgrade" as
//! imported, and the client's Remove Completed then deletes it with its
//! data: a user's interactive grab gone, a private tracker's torrent
//! removed before its seed time. Here a download that imported nothing,
//! and whose files were skipped as no upgrade, waits in the client. It is
//! never removed on its own unless a later removal was chosen for it (on
//! Activity > Queue, or for every new one by the setting); the user can
//! also import it anyway or remove it now. A pack that imported some
//! files is done as before (D8).

use chrono::{DateTime, Utc};
use denkeeper_db::downloads::{
    self, AwaitingRemoval, DownloadFile, RemoveLater, StatusMessage, TrackedDownload, TrackedState,
};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_download::{DownloadClient, RemoveData};
use denkeeper_profiles::Library;

use crate::folders::Folders;
use crate::import::import_decision::{UpgradeCheck, not_an_upgrade};
use crate::import::import_download::display_name;
use crate::import::media_files::FoundFile;
use crate::search::grab::connect;

/// The first status message of a download waiting for removal; the files'
/// reasons follow it.
pub const WAITING: &str = "Not imported: no file is an upgrade of the library's. Waiting for removal: import it anyway, or remove it now or later, on Activity > Queue";

/// How long a download may wait before the health check names it.
pub const WAITING_TOO_LONG: chrono::Duration = chrono::Duration::days(7);

/// The messages a download waits for removal with, once its import is
/// over and nothing needs the user: `None` when a file of it was imported
/// (now or earlier, D8: a pack that gave something is done) or none of
/// `found` was skipped as no upgrade (only samples, say: done as before).
/// `rows` are the download's file outcomes, `found` its videos now.
#[must_use]
pub fn waiting_messages(rows: &[DownloadFile], found: &[FoundFile]) -> Option<Vec<StatusMessage>> {
    if rows.iter().any(|row| row.state == "imported") {
        return None;
    }
    let mut messages = vec![StatusMessage {
        title: WAITING.to_owned(),
        messages: Vec::new(),
    }];
    for file in found {
        if let Some(row) = rows
            .iter()
            .find(|row| row.relative_path == file.relative_path)
            && row.state == "skipped"
            && not_an_upgrade(&row.reasons)
        {
            messages.push(StatusMessage {
                title: display_name(file),
                messages: row.reasons.clone(),
            });
        }
    }
    (messages.len() > 1).then_some(messages)
}

/// Makes `tracked` wait for removal with `messages` ([`waiting_messages`]).
///
/// # Errors
/// The database's.
pub(crate) async fn wait_for_removal(
    pool: &PgPool,
    tracked: &TrackedDownload,
    messages: &[StatusMessage],
) -> Result<(), sqlx::Error> {
    if downloads::set_awaiting_removal(pool, tracked, messages).await? {
        tracing::info!(
            title = %tracked.view.title,
            "nothing imported, no file is an upgrade: the download waits for removal"
        );
    }
    Ok(())
}

/// Whether `waiting`'s later removal is due at `now`: one was chosen, its
/// time has come (the client's seed goal met, or the date passed), and the
/// client holds the download whole, as an imported download's removal
/// asks (`monitor::finished`).
#[must_use]
pub fn removal_due(waiting: &AwaitingRemoval, now: DateTime<Utc>) -> bool {
    let time_has_come = match waiting.remove_later {
        None => false,
        Some(RemoveLater::SeedGoal) => waiting.can_be_removed,
        Some(RemoveLater::After(at)) => at <= now,
    };
    time_has_come
        && crate::downloads::monitor::finished(waiting.remaining_size, &waiting.client_status)
}

/// The poll's step for `client_id` (its `library`'s copy, `connection`):
/// each download waiting for removal whose later removal is due is
/// removed from the client with its data; the next poll finds it gone. In
/// dry run mode (D178) the removal is planned instead. A client's refusal
/// is logged and tried again at the next poll. Whatever the client's
/// Remove Completed setting: the removal was chosen for this download.
///
/// # Errors
/// The database's.
pub(crate) async fn remove_due(
    pool: &PgPool,
    library: Library,
    client_id: i32,
    connection: &DownloadClient,
) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    for waiting in downloads::awaiting_removals_of_client(pool, client_id).await? {
        if !removal_due(&waiting, now) {
            continue;
        }
        let planned = crate::dry_run::Planned {
            library: Some(library),
            kind: crate::dry_run::PlannedKind::RemoveDownload,
            subject: &waiting.title,
            source: "",
            target: "",
        };
        if crate::dry_run::instead(pool, &planned).await {
            continue;
        }
        match connection
            .remove(&waiting.download_id, RemoveData::Delete)
            .await
        {
            Ok(()) => tracing::info!(
                title = %waiting.title,
                "download waiting for removal removed from its client"
            ),
            Err(error) => tracing::warn!(
                title = %waiting.title,
                %error,
                "download waiting for removal not removed"
            ),
        }
    }
    Ok(())
}

/// Why an action on a download waiting for removal wasn't done.
#[derive(Debug, thiserror::Error)]
pub enum WaitingActionError {
    /// It no longer waits (imported, removed or gone from its client since
    /// the page was read).
    #[error("The download no longer waits for removal")]
    NotWaiting,
    #[error("The download's client no longer exists")]
    ClientGone,
    /// The client couldn't be reached or refused, with its name.
    #[error("{0}")]
    Client(String),
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),
}

/// What an action on a download waiting for removal came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitingActionOutcome {
    Done,
    /// Dry run mode (D178) planned it instead: nothing changed.
    Planned,
}

/// Import anyway: the download's files are imported again, the not-an-
/// upgrade checks passed over (every other check applies), each replacing
/// the library's file as an upgrade would (the recycle bin, history and
/// notices as usual). Returns the download's state after: `imported`, or
/// `importBlocked` with the reasons when a file is refused; still waiting
/// in dry run mode, the imports planned.
///
/// # Errors
/// [`WaitingActionError::NotWaiting`], or the database's.
pub async fn import_anyway(
    pool: &PgPool,
    folders: &Folders,
    id: i32,
) -> Result<TrackedState, WaitingActionError> {
    // Not beside the poll's import, a move, a rename or a manual import of
    // the same files (D181).
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    let Some(waiting) = downloads::awaiting_removal(pool, id).await? else {
        return Err(WaitingActionError::NotWaiting);
    };
    let Some(tracked) = downloads::tracked_download(pool, id).await? else {
        return Err(WaitingActionError::NotWaiting);
    };
    match waiting.library {
        Library::Series => {
            crate::import::import_download::import_download_with(
                pool,
                folders,
                &tracked,
                UpgradeCheck::Overridden,
            )
            .await?;
        }
        Library::Movies => {
            crate::import::movie_import_download::import_movie_download_with(
                pool,
                folders,
                &tracked,
                UpgradeCheck::Overridden,
            )
            .await?;
        }
        // Music never waits: it skips only files already imported.
        Library::Music => return Err(WaitingActionError::NotWaiting),
    }
    let state = downloads::tracked_download(pool, id)
        .await?
        .map_or(TrackedState::AwaitingRemoval, |row| row.state);
    tracing::info!(title = %waiting.title, state = state.as_str(), "download imported anyway");
    Ok(state)
}

/// Remove now: the client removes the download, with its data or
/// without, and it stops being tracked, as the queue's removal does. In
/// dry run mode the removal is planned and the download stays.
///
/// # Errors
/// [`WaitingActionError`]: no longer waiting, its client gone or failing,
/// or the database's.
pub async fn remove_now(
    pool: &PgPool,
    id: i32,
    data: RemoveData,
) -> Result<WaitingActionOutcome, WaitingActionError> {
    let Some(waiting) = downloads::awaiting_removal(pool, id).await? else {
        return Err(WaitingActionError::NotWaiting);
    };
    let Some(client) = downloads::download_client(pool, waiting.client_id).await? else {
        return Err(WaitingActionError::ClientGone);
    };
    let planned = crate::dry_run::Planned {
        library: Some(waiting.library),
        kind: crate::dry_run::PlannedKind::RemoveDownload,
        subject: &waiting.title,
        source: &client.definition.name,
        target: "",
    };
    if crate::dry_run::instead(pool, &planned).await {
        return Ok(WaitingActionOutcome::Planned);
    }
    let failed = |error: &dyn std::fmt::Display| {
        WaitingActionError::Client(format!("{}: {error}", client.definition.name))
    };
    connect(&client, client.library)
        .map_err(|error| failed(&error))?
        .remove(&waiting.download_id, data)
        .await
        .map_err(|error| failed(&error))?;
    downloads::stop_tracking(pool, id).await?;
    let data_kept = data == RemoveData::Keep;
    tracing::info!(
        title = %waiting.title,
        data_kept,
        "download waiting for removal removed"
    );
    Ok(WaitingActionOutcome::Done)
}

/// Remove later: when the download leaves its client, by the poll
/// (`remove_due`); `None` keeps it waiting until the user acts.
///
/// # Errors
/// [`WaitingActionError::NotWaiting`], or the database's.
pub async fn remove_later(
    pool: &PgPool,
    id: i32,
    later: Option<RemoveLater>,
) -> Result<(), WaitingActionError> {
    if downloads::set_remove_later(pool, id, later).await? {
        Ok(())
    } else {
        Err(WaitingActionError::NotWaiting)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn row(path: &str, state: &str, reasons: &[&str]) -> DownloadFile {
        DownloadFile {
            tracked_download_id: 1,
            relative_path: path.to_owned(),
            size: 10,
            modified: None,
            state: state.to_owned(),
            episode_file_id: None,
            movie_file_id: None,
            track_file_id: None,
            episode_version_file_id: None,
            movie_version_file_id: None,
            reasons: reasons.iter().map(|reason| (*reason).to_owned()).collect(),
        }
    }

    fn found(path: &str) -> FoundFile {
        FoundFile {
            path: PathBuf::from("/downloads/Show").join(path),
            relative_path: path.to_owned(),
            size: 10,
            modified: None,
        }
    }

    const WORSE: &str = "Not an upgrade for existing episode file(s). Existing quality: Bluray-1080p. New Quality HDTV-720p.";

    #[test]
    fn a_download_that_imported_nothing_as_no_upgrade_waits() {
        let files = [found("e01.mkv"), found("e02.mkv")];
        let rows = [
            row("e01.mkv", "skipped", &[WORSE]),
            row("e02.mkv", "skipped", &["Sample"]),
        ];
        let messages = waiting_messages(&rows, &files).expect("it waits");
        assert_eq!(messages[0].title, WAITING, "the explanation first");
        assert_eq!(messages.len(), 2, "only the no-upgrade file: {messages:?}");
        assert_eq!(messages[1].title, "e01.mkv");
        assert_eq!(messages[1].messages, [WORSE]);
    }

    /// D8: a pack that gave something is done, even with the rest no
    /// upgrade; files imported earlier (moved away since) count too.
    #[test]
    fn a_download_that_imported_something_is_done() {
        let files = [found("e02.mkv")];
        let rows = [
            row("e01.mkv", "imported", &[]),
            row("e02.mkv", "skipped", &[WORSE]),
        ];
        assert_eq!(waiting_messages(&rows, &files), None);
    }

    #[test]
    fn a_download_of_samples_only_is_done() {
        let files = [found("sample.mkv")];
        let rows = [row("sample.mkv", "skipped", &["Sample"])];
        assert_eq!(waiting_messages(&rows, &files), None);
    }

    fn waiting(later: Option<RemoveLater>, can_be_removed: bool, status: &str) -> AwaitingRemoval {
        let since: DateTime<Utc> = DateTime::from_timestamp(1_800_000_000, 0).expect("a date");
        AwaitingRemoval {
            id: 1,
            client_id: 1,
            client_name: "Transmission".to_owned(),
            library: Library::Series,
            download_id: "HASH".to_owned(),
            title: "Show.S01E01.720p.HDTV".to_owned(),
            series_id: Some(1),
            movie_id: None,
            item_title: Some("Show".to_owned()),
            since,
            remove_later: later,
            status_messages: Vec::new(),
            can_be_removed,
            remaining_size: 0,
            client_status: status.to_owned(),
        }
    }

    #[test]
    fn a_later_removal_is_due_only_when_its_time_has_come() {
        let now: DateTime<Utc> = DateTime::from_timestamp(1_800_100_000, 0).expect("a date");
        let past = Some(RemoveLater::After(now - chrono::Duration::days(1)));
        let future = Some(RemoveLater::After(now + chrono::Duration::days(1)));
        let cases = [
            (waiting(None, true, "completed"), false, "never chosen"),
            (
                waiting(Some(RemoveLater::SeedGoal), false, "completed"),
                false,
                "still seeding",
            ),
            (
                waiting(Some(RemoveLater::SeedGoal), true, "completed"),
                true,
                "seed goal met",
            ),
            (waiting(past, false, "completed"), true, "the date passed"),
            (
                waiting(future, true, "completed"),
                false,
                "the date to come",
            ),
            (
                waiting(Some(RemoveLater::SeedGoal), true, "paused"),
                false,
                "paused in the client",
            ),
        ];
        for (waiting, due, case) in cases {
            assert_eq!(removal_due(&waiting, now), due, "{case}");
        }
    }
}

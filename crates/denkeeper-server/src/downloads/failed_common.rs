//! What failing a download does the same way for shows, movies and music
//! (D26, D139, D177): the failure's message, the redownload setting, the
//! replacement search's command and the client removing the download.
//! The blocklist rows, the history data and the choice of search stay
//! with each library: upstream's differ there.

use denkeeper_db::commands::{CommandFlags, NewCommand, Priority, Trigger};
use denkeeper_db::downloads::{
    self, DownloadClientRow, StatusMessage, TrackedDownload, TrackedState,
};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_download::RemoveData;
use denkeeper_profiles::Library;
use serde_json::{Map, Value};

use crate::search::grab::connect;

/// The grab data's `key` as text; `None` when missing, not text or empty.
pub(crate) fn text<'a>(data: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    data.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

/// Whether a grab's data says an interactive search picked the release.
pub(crate) fn from_interactive_search(data: &Value) -> bool {
    data.get("releaseSource").and_then(Value::as_str) == Some("InteractiveSearch")
}

/// Upstream's `RedownloadFailedDownloadService` gate: as the download
/// client settings say (D53; on by default, also after interactive grabs
/// unless turned off). The caller adds its own `SkipRedownload`.
///
/// # Errors
/// The database's, reading the settings.
pub(crate) async fn redownload_allowed(
    pool: &PgPool,
    interactive: bool,
) -> Result<bool, sqlx::Error> {
    let settings = denkeeper_db::client_settings::download_client_settings(pool).await?;
    let allowed = settings.auto_redownload_failed
        && (!interactive || settings.auto_redownload_failed_from_interactive_search);
    Ok(allowed)
}

/// The replacement search's command: normal priority, two attempts.
pub(crate) fn search_command(name: &str, body: Value) -> NewCommand {
    NewCommand {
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
    }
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

/// Upstream's words where a download can't be failed for want of its
/// grab (`FailedDownloadService.MarkAsFailed`).
pub(crate) const NO_GRAB_HISTORY: &str =
    "Unable to mark download as failed, no grabbed history available";

/// A `failedPending` download whose grab history is gone (cleared since
/// the grab), so its failure can't be handled: logged once and shown in
/// the queue as a warning ([`NO_GRAB_HISTORY`]) instead of waiting
/// silently. It stays `failedPending` for a manual removal.
///
/// # Errors
/// The database's.
pub(crate) async fn warn_no_grab_history(
    pool: &PgPool,
    tracked: &TrackedDownload,
) -> Result<(), sqlx::Error> {
    let said = tracked
        .status_messages
        .iter()
        .any(|message| message.messages.iter().any(|text| text == NO_GRAB_HISTORY));
    if said {
        return Ok(());
    }
    tracing::warn!(
        title = %tracked.view.title,
        download_id = %tracked.view.download_id,
        "failed download has no grab history; not handled"
    );
    let messages = [StatusMessage {
        title: tracked.view.title.clone(),
        messages: vec![NO_GRAB_HISTORY.to_owned()],
    }];
    downloads::set_import_outcome(
        pool,
        tracked,
        TrackedState::FailedPending,
        "warning",
        &messages,
    )
    .await?;
    Ok(())
}

/// Upstream's `DownloadEventHub`: only when the client removes failed
/// downloads and the item can be removed. A disabled client, a dry run or
/// a failure leaves the download; failures are logged.
pub(crate) async fn remove_failed_from_client(
    pool: &PgPool,
    tracked: &TrackedDownload,
    library: Library,
) {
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
        library: Some(library),
        kind: crate::dry_run::PlannedKind::RemoveDownload,
        subject: &tracked.view.title,
        source: &client.definition.name,
        target: "",
    };
    if crate::dry_run::instead(pool, &planned).await {
        return;
    }
    if let Err(error) = remove_download(&client, &tracked.view.download_id, library).await {
        tracing::warn!(client = %client.definition.name, %error, "failed download not removed from the client");
    }
}

/// Removes a download and its data from a client, connected as `library`
/// reads its settings.
///
/// # Errors
/// The client's, as text.
pub(crate) async fn remove_download(
    client: &DownloadClientRow,
    download_id: &str,
    library: Library,
) -> Result<(), String> {
    connect(client, library)
        .map_err(|error| error.to_string())?
        .remove(download_id, RemoveData::Delete)
        .await
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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

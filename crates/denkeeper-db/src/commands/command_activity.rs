//! [`CommandActivity`]: what the sidebar shows of the queue (D219), as
//! Sonarr's sidebar shows the running commands' progress messages.

use sqlx::PgExecutor;

use crate::commands::command_names;

/// Housekeeping that runs every few minutes and that nobody watches:
/// never shown. Upstream's sidebar only shows commands that send
/// updates to the client (`SendUpdatesToClient`), which none of these do.
const HIDDEN: &[&str] = &[
    command_names::REFRESH_MONITORED_DOWNLOADS,
    command_names::CHECK_FOR_FINISHED_DOWNLOAD,
    command_names::REMOVE_DELETED_DOWNLOADS,
    command_names::MESSAGING_CLEANUP,
    command_names::PROCESS_PENDING_RELEASES,
    command_names::CHECK_HEALTH,
    command_names::ARCHIVE_LOG_FILES,
    command_names::ARCHIVE_HISTORY,
    command_names::CLEAN_UP_RECYCLE_BIN,
];

/// Shown when someone asked for them, hidden when the scheduler ran
/// them: `ImportListSync` runs every five minutes and mostly fetches
/// nothing (D47). Upstream shows it, but only once it posts a message.
const HIDDEN_WHEN_SCHEDULED: &[&str] = &[command_names::IMPORT_LIST_SYNC];

/// A command that is running now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningCommand {
    pub name: String,
    /// The command's last message, if it has one (a retried command keeps
    /// the one its last attempt ended with).
    pub message: Option<String>,
}

/// The running commands (oldest first, at most the limit asked for) and
/// how many wait in the queue, housekeeping left out of both.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandActivity {
    pub running: Vec<RunningCommand>,
    pub queued: i64,
}

/// [`CommandActivity`] in one statement, cheap enough for every page:
/// only queued and started rows are read, the queued count is a window
/// over them, and at most `limit` rows come back (started ones first).
pub async fn command_activity(
    executor: impl PgExecutor<'_>,
    limit: i64,
) -> Result<CommandActivity, sqlx::Error> {
    let hidden: Vec<String> = HIDDEN.iter().map(|name| (*name).to_owned()).collect();
    let hidden_when_scheduled: Vec<String> = HIDDEN_WHEN_SCHEDULED
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    let rows = sqlx::query!(
        r#"
        SELECT name, message, status = 'started' AS "started!",
               count(*) FILTER (WHERE status = 'queued') OVER () AS "queued!"
        FROM commands
        WHERE status IN ('queued', 'started')
          AND NOT name = ANY($1::text[])
          AND NOT (trigger = 'scheduled' AND name = ANY($2::text[]))
        ORDER BY status = 'started' DESC, started_at, id
        LIMIT $3
        "#,
        &hidden,
        &hidden_when_scheduled,
        limit,
    )
    .fetch_all(executor)
    .await?;
    let mut activity = CommandActivity::default();
    for row in rows {
        activity.queued = row.queued;
        if row.started {
            activity.running.push(RunningCommand {
                name: row.name,
                message: row.message,
            });
        }
    }
    Ok(activity)
}

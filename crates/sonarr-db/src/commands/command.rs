//! [`Command`] rows and the values that describe them.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Sonarr's `CommandStatus`, spelled as API v5 spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Status {
    /// Waiting to be claimed.
    Queued,
    /// Claimed by a worker, which holds its lease.
    Started,
    /// Ran to the end.
    Completed,
    /// The handler reported an error or panicked.
    Failed,
    /// Stopped while running (kept for API v5; not produced yet).
    Aborted,
    /// Cancelled before it started.
    Cancelled,
    /// Its worker stopped responding and no attempts were left.
    Orphaned,
}

/// Sonarr's `CommandPriority`; stored as -1, 0, 1 so it sorts.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, sqlx::Type,
)]
#[serde(rename_all = "camelCase")]
#[repr(i16)]
pub enum Priority {
    /// Runs after everything else.
    Low = -1,
    /// The default.
    Normal = 0,
    /// Runs before everything else.
    High = 1,
}

/// Sonarr's `CommandTrigger`: what queued the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Trigger {
    /// Not recorded.
    Unspecified,
    /// A user, through the UI or the API.
    Manual,
    /// The scheduler.
    Scheduled,
}

/// Sonarr's `CommandResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum CommandResult {
    /// Not finished, or finished without a verdict.
    Unknown,
    /// Completed.
    Successful,
    /// Failed.
    Unsuccessful,
    /// Finished, but whether it worked can't be told (kept for API v5).
    Indeterminate,
}

impl Status {
    /// The API v5 spelling, as stored in the database.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Queued => "queued",
            Status::Started => "started",
            Status::Completed => "completed",
            Status::Failed => "failed",
            Status::Aborted => "aborted",
            Status::Cancelled => "cancelled",
            Status::Orphaned => "orphaned",
        }
    }
}

impl Trigger {
    /// The API v5 spelling, as stored in the database.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Trigger::Unspecified => "unspecified",
            Trigger::Manual => "manual",
            Trigger::Scheduled => "scheduled",
        }
    }
}

/// How a command may run next to others; Sonarr's `Command` properties of the
/// same names, applied as `CommandQueue.TryGet` does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CommandFlags {
    /// Never two disk-access commands at once.
    pub requires_disk_access: bool,
    /// Runs alone: waits for running commands, blocks new ones.
    pub is_exclusive: bool,
    /// While running, exclusive commands wait so other work can go on.
    pub is_long_running: bool,
}

/// A row of the `commands` table (Sonarr's `CommandModel`).
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    /// Database id, as API v5 shows it.
    pub id: i32,
    /// Canonical command name (`RefreshSeries`).
    pub name: String,
    /// Command-specific arguments (a JSON object).
    pub body: Value,
    /// Claim order relative to other queued commands.
    pub priority: Priority,
    /// What queued it.
    pub trigger: Trigger,
    /// Where it is in its life.
    pub status: Status,
    /// Verdict once finished.
    pub result: CommandResult,
    /// Latest progress or completion message for the user.
    pub message: Option<String>,
    /// Failure detail, when it failed.
    pub exception: Option<String>,
    /// See [`CommandFlags::requires_disk_access`].
    pub requires_disk_access: bool,
    /// See [`CommandFlags::is_exclusive`].
    pub is_exclusive: bool,
    /// See [`CommandFlags::is_long_running`].
    pub is_long_running: bool,
    /// Whether the UI shows its progress (Sonarr's `SendUpdatesToClient`).
    pub send_updates_to_client: bool,
    /// Whether finishing it updates its scheduled task's last run time.
    pub update_scheduled_task: bool,
    /// User agent of the API client that queued it.
    pub client_user_agent: Option<String>,
    /// When it was queued.
    pub queued_at: DateTime<Utc>,
    /// When its current or last run started.
    pub started_at: Option<DateTime<Utc>>,
    /// When it finished.
    pub ended_at: Option<DateTime<Utc>>,
    /// When `status` last changed.
    pub state_changed_at: DateTime<Utc>,
    /// Runs started so far, interrupted shutdown runs not counted.
    pub attempts: i32,
    /// Runs allowed before an unresponsive command ends as orphaned.
    pub max_attempts: i32,
}

/// What to queue. Build one with
/// [`Registry::new_command`](crate::commands::Registry::new_command) so the
/// name and flags come from the command's definition.
#[derive(Debug, Clone, PartialEq)]
pub struct NewCommand {
    /// Canonical command name.
    pub name: String,
    /// Command-specific arguments as a JSON object. Sort lists whose order
    /// doesn't matter (ids), since duplicates are detected on the exact value.
    pub body: Value,
    /// Claim order relative to other queued commands.
    pub priority: Priority,
    /// What is queuing it.
    pub trigger: Trigger,
    /// How it may run next to other commands.
    pub flags: CommandFlags,
    /// Whether the UI shows its progress.
    pub send_updates_to_client: bool,
    /// Whether finishing it updates its scheduled task's last run time.
    pub update_scheduled_task: bool,
    /// User agent of the API client queuing it.
    pub client_user_agent: Option<String>,
    /// Runs allowed before an unresponsive command ends as orphaned.
    pub max_attempts: i32,
}

/// Result of [`push`](crate::commands::push).
#[derive(Debug, Clone, PartialEq)]
pub enum Pushed {
    /// Queued as a new command.
    Created(Command),
    /// An identical command was already queued or running; it is returned
    /// instead of queuing a second one (Sonarr's `Push`).
    Existing(Command),
}

impl Pushed {
    /// The command, new or existing.
    #[must_use]
    pub fn command(&self) -> &Command {
        match self {
            Pushed::Created(command) | Pushed::Existing(command) => command,
        }
    }
}

/// How a run ended, reported by the worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The handler finished.
    Completed {
        /// Completion message for the user, if any.
        message: Option<String>,
    },
    /// The handler failed or panicked.
    Failed {
        /// What went wrong, for the user.
        message: String,
        /// Detail for the `exception` field.
        exception: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enums_serialize_as_api_v5_strings() {
        assert_eq!(
            serde_json::to_string(&Status::Orphaned).unwrap(),
            r#""orphaned""#
        );
        assert_eq!(
            serde_json::to_string(&Trigger::Scheduled).unwrap(),
            r#""scheduled""#
        );
        assert_eq!(serde_json::to_string(&Priority::High).unwrap(), r#""high""#);
        assert_eq!(
            serde_json::to_string(&CommandResult::Unsuccessful).unwrap(),
            r#""unsuccessful""#
        );
    }

    #[test]
    fn priority_orders_low_normal_high() {
        assert!(Priority::Low < Priority::Normal && Priority::Normal < Priority::High);
        assert_eq!(Priority::Low as i16, -1);
    }
}

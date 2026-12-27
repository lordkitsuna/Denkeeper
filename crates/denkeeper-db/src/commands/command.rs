//! [`Command`] rows and the values that describe them.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::commands::command_names;

/// Sonarr's `CommandStatus`, spelled as API v5 spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Status {
    Queued,
    /// Claimed by a worker, which holds its lease.
    Started,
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
    Low = -1,
    Normal = 0,
    High = 1,
}

/// Sonarr's `CommandTrigger`: what queued the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Trigger {
    Unspecified,
    /// A user, through the UI or the API.
    Manual,
    Scheduled,
}

/// Sonarr's `CommandResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum CommandResult {
    /// Not finished, or finished without a verdict.
    Unknown,
    Successful,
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
    pub id: i32,
    /// Canonical command name (`RefreshSeries`).
    pub name: String,
    /// Command-specific arguments (a JSON object).
    pub body: Value,
    pub priority: Priority,
    pub trigger: Trigger,
    pub status: Status,
    pub result: CommandResult,
    /// Latest progress or completion message for the user.
    pub message: Option<String>,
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
    pub client_user_agent: Option<String>,
    pub queued_at: DateTime<Utc>,
    /// When its current or last run started.
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub state_changed_at: DateTime<Utc>,
    /// Runs started so far, interrupted shutdown runs not counted.
    pub attempts: i32,
    /// Runs allowed before an unresponsive command ends as orphaned.
    pub max_attempts: i32,
    /// Sonarr's `SuppressMessages`: an API client queued it without asking for
    /// progress updates.
    pub suppress_messages: bool,
}

/// What to queue. Build one with
/// [`Registry::new_command`](crate::commands::Registry::new_command) so the
/// name and flags come from the command's definition.
#[derive(Debug, Clone, PartialEq)]
pub struct NewCommand {
    pub name: String,
    /// Command-specific arguments as a JSON object. Sort lists whose order
    /// doesn't matter (ids), since duplicates are detected on the exact value.
    pub body: Value,
    pub priority: Priority,
    pub trigger: Trigger,
    pub flags: CommandFlags,
    pub send_updates_to_client: bool,
    /// Whether finishing it updates its scheduled task's last run time.
    pub update_scheduled_task: bool,
    pub client_user_agent: Option<String>,
    /// Runs allowed before an unresponsive command ends as orphaned.
    pub max_attempts: i32,
    /// Sonarr's `SuppressMessages`: an API client queued it without asking for
    /// progress updates.
    pub suppress_messages: bool,
}

/// The keys an `ImportListSync` names one list by: the shows', and the
/// movies' and the music's, which share the command's name (D161, D177).
const LIST_DEFINITION_KEYS: [&str; 3] = ["definitionId", "movieDefinitionId", "musicDefinitionId"];

impl NewCommand {
    /// Whether finishing it should update its scheduled task: not when
    /// it was asked for a few items only, so refreshing one series
    /// doesn't put off the library's refresh. Upstream's
    /// `UpdateScheduledTask` overrides (Sonarr's `RefreshSeriesCommand`,
    /// Radarr's `RefreshMovieCommand` and `RefreshCollectionsCommand`,
    /// Lidarr's `RefreshArtistCommand` and `RefreshAlbumCommand`, the
    /// three's `ImportListSyncCommand` and `BackupCommand`).
    #[must_use]
    pub fn updates_scheduled_task(&self) -> bool {
        if !self.update_scheduled_task {
            return false;
        }
        let names = |keys: &[&str]| keys.iter().any(|key| names_items(&self.body, key));
        match self.name.as_str() {
            command_names::REFRESH_SERIES => !names(&["seriesIds", "seriesId"]),
            command_names::REFRESH_MOVIE => !names(&["movieIds", "movieId"]),
            command_names::REFRESH_ARTIST => !names(&["artistIds", "artistId"]),
            command_names::REFRESH_ALBUM => !names(&["albumId", "albumIds"]),
            command_names::REFRESH_COLLECTIONS => !names(&["collectionIds"]),
            command_names::IMPORT_LIST_SYNC => !names(&LIST_DEFINITION_KEYS),
            command_names::BACKUP => self.trigger == Trigger::Scheduled,
            _ => true,
        }
    }
}

/// Whether `body` has `key` (any case) naming something: a non-empty
/// list or any value but null.
fn names_items(body: &Value, key: &str) -> bool {
    body.as_object().is_some_and(|fields| {
        fields
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(key))
            .any(|(_, value)| match value {
                Value::Null => false,
                Value::Array(items) => !items.is_empty(),
                _ => true,
            })
    })
}

/// Result of [`push`](crate::commands::push).
#[derive(Debug, Clone, PartialEq)]
pub enum Pushed {
    Created(Command),
    /// An identical command was already queued or running; it is returned
    /// instead of queuing a second one (Sonarr's `Push`).
    Existing(Command),
}

impl Pushed {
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
    Completed {
        message: Option<String>,
    },
    Failed {
        message: String,
        /// Detail for the `exception` field.
        exception: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_library_runs_update_their_scheduled_task() {
        let new = |name: &str, body: Value, trigger: Trigger| NewCommand {
            name: name.to_owned(),
            body,
            priority: Priority::Normal,
            trigger,
            flags: CommandFlags::default(),
            send_updates_to_client: false,
            update_scheduled_task: true,
            client_user_agent: None,
            max_attempts: 3,
            suppress_messages: false,
        };
        let manual = Trigger::Manual;
        assert!(
            new("RefreshSeries", serde_json::json!({}), manual).updates_scheduled_task(),
            "a series refresh without ids is a whole-library run"
        );
        assert!(
            new(
                "RefreshSeries",
                serde_json::json!({"seriesIds": []}),
                manual
            )
            .updates_scheduled_task(),
            "an empty id list is a whole-library run"
        );
        assert!(
            !new(
                "RefreshSeries",
                serde_json::json!({"seriesIds": [3], "isNewSeries": true}),
                manual
            )
            .updates_scheduled_task(),
            "refreshing a new series is not the scheduled run"
        );
        assert!(
            !new("RefreshSeries", serde_json::json!({"SeriesId": 3}), manual)
                .updates_scheduled_task(),
            "refreshing one series is not the scheduled run"
        );
        assert!(
            !new("RefreshMovie", serde_json::json!({"movieIds": [1]}), manual)
                .updates_scheduled_task(),
            "refreshing some movies is not the scheduled run"
        );
        assert!(
            !new(
                "RefreshArtist",
                serde_json::json!({"artistIds": [1]}),
                manual
            )
            .updates_scheduled_task(),
            "refreshing some artists is not the scheduled run"
        );
        assert!(
            !new("RefreshAlbum", serde_json::json!({"albumId": 1}), manual)
                .updates_scheduled_task(),
            "refreshing one album is not the scheduled run"
        );
        assert!(
            !new(
                "RefreshCollections",
                serde_json::json!({"collectionIds": [1]}),
                manual
            )
            .updates_scheduled_task(),
            "refreshing some collections is not the scheduled run"
        );
        assert!(
            !new(
                "ImportListSync",
                serde_json::json!({"definitionId": 2}),
                manual
            )
            .updates_scheduled_task(),
            "syncing one import list is not the scheduled run"
        );
        assert!(
            !new("Backup", serde_json::json!({}), manual).updates_scheduled_task(),
            "a manual backup leaves the scheduled one alone"
        );
        assert!(
            new("Backup", serde_json::json!({}), Trigger::Scheduled).updates_scheduled_task(),
            "a scheduled backup updates its task"
        );
        assert!(
            new("RssSync", serde_json::json!({}), manual).updates_scheduled_task(),
            "a manual RSS sync counts as the scheduled run"
        );
        let mut off = new("RssSync", serde_json::json!({}), manual);
        off.update_scheduled_task = false;
        assert!(
            !off.updates_scheduled_task(),
            "a command can opt out of updating its task"
        );
    }

    #[test]
    fn one_movie_or_music_list_sync_leaves_the_scheduled_task() {
        let sync = |body: Value| NewCommand {
            name: "ImportListSync".to_owned(),
            body,
            priority: Priority::Normal,
            trigger: Trigger::Unspecified,
            flags: CommandFlags::default(),
            send_updates_to_client: false,
            update_scheduled_task: true,
            client_user_agent: None,
            max_attempts: 3,
            suppress_messages: false,
        };
        for key in [
            "movieDefinitionId",
            "musicDefinitionId",
            "MovieDefinitionId",
        ] {
            assert!(
                !sync(serde_json::json!({ key: 4 })).updates_scheduled_task(),
                "one list named by {key} isn't the scheduled run"
            );
        }
        assert!(
            sync(serde_json::json!({"movieDefinitionId": null})).updates_scheduled_task(),
            "a null id names no list"
        );
        assert!(
            sync(serde_json::json!({})).updates_scheduled_task(),
            "every list is the scheduled run"
        );
    }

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
        assert!(
            Priority::Low < Priority::Normal && Priority::Normal < Priority::High,
            "priorities order low, normal, high"
        );
        assert_eq!(Priority::Low as i16, -1);
    }
}

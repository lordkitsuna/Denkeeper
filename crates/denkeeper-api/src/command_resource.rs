//! [`CommandResource`]: `/api/v5/command`, and reading the body clients POST.

use std::cmp::Reverse;

use chrono::{DateTime, TimeDelta, Utc};
use denkeeper_db::commands::{Command, CommandResult, Priority, Status, Trigger};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::case_insensitive;

/// Sonarr's `CommandResource` (v5). `None` fields are left out, as Sonarr's
/// serializer drops nulls.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResource {
    pub id: i32,
    pub name: String,
    /// `name` with spaces before inner capitals (`Rss Sync`), Sonarr's
    /// `SplitCamelCase`.
    pub command_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Sonarr's serialized `Command`: the command's own arguments plus the
    /// generic properties every command has.
    pub body: Value,
    pub priority: Priority,
    pub status: Status,
    pub result: CommandResult,
    pub queued: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<DateTime<Utc>>,
    /// .NET `TimeSpan` text (`00:00:01.5000000`), set once ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exception: Option<String>,
    pub trigger: Trigger,
    /// The queuing client's user agent; browsers' (`Mozilla/5.0 …`) are
    /// left out, as upstream does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_user_agent: Option<String>,
    /// When the status last changed. Upstream sends `started ?? ended` here
    /// (D12).
    pub state_change_time: DateTime<Utc>,
    pub send_updates_to_client: bool,
    pub update_scheduled_task: bool,
}

impl CommandResource {
    /// The resource for a stored command.
    #[must_use]
    pub fn from_command(command: &Command) -> Self {
        let duration = match (command.started_at, command.ended_at) {
            (Some(started), Some(ended)) => Some(timespan(ended - started)),
            _ => None,
        };
        Self {
            id: command.id,
            name: command.name.clone(),
            command_name: split_camel_case(&command.name),
            message: command.message.clone(),
            body: command_body(command),
            priority: command.priority,
            status: command.status,
            result: command.result,
            queued: command.queued_at,
            started: command.started_at,
            ended: command.ended_at,
            duration,
            exception: command.exception.clone(),
            trigger: command.trigger,
            client_user_agent: command
                .client_user_agent
                .clone()
                .filter(|agent| !agent.starts_with("Mozilla/5.0")),
            state_change_time: command.state_changed_at,
            send_updates_to_client: command.send_updates_to_client,
            update_scheduled_task: command.update_scheduled_task,
        }
    }
}

/// Upstream's `Command` serialization: the stored arguments plus the base
/// properties. Unset optional ones are left out like any other null.
fn command_body(command: &Command) -> Value {
    let mut body = match &command.body {
        Value::Object(arguments) => arguments.clone(),
        _ => Map::new(),
    };
    let flags = [
        ("sendUpdatesToClient", command.send_updates_to_client),
        ("updateScheduledTask", command.update_scheduled_task),
        ("requiresDiskAccess", command.requires_disk_access),
        ("isExclusive", command.is_exclusive),
        ("isLongRunning", command.is_long_running),
        ("suppressMessages", command.suppress_messages),
    ];
    for (key, flag) in flags {
        body.insert(key.to_owned(), Value::Bool(flag));
    }
    body.insert("name".to_owned(), Value::String(command.name.clone()));
    body.insert(
        "trigger".to_owned(),
        Value::String(command.trigger.as_str().to_owned()),
    );
    if let Some(agent) = &command.client_user_agent {
        body.insert("clientUserAgent".to_owned(), Value::String(agent.clone()));
    }
    Value::Object(body)
}

/// Sonarr's `SplitCamelCase`: a space before every capital but the first.
/// The commands' `commandName`, and how the UI names a command.
#[must_use]
pub fn split_camel_case(name: &str) -> String {
    let mut split = String::with_capacity(name.len() + 4);
    for (index, character) in name.char_indices() {
        if index > 0 && character.is_ascii_uppercase() {
            split.push(' ');
        }
        split.push(character);
    }
    split
}

/// .NET `TimeSpan.ToString()` ("c" format): `[-][d.]hh:mm:ss[.fffffff]`.
fn timespan(duration: TimeDelta) -> String {
    let sign = if duration < TimeDelta::zero() {
        "-"
    } else {
        ""
    };
    let duration = duration.abs();
    let seconds = duration.num_seconds();
    let ticks = duration.subsec_nanos() / 100;
    let (days, hours) = (seconds / 86_400, (seconds / 3_600) % 24);
    let (minutes, seconds) = ((seconds / 60) % 60, seconds % 60);
    let mut text = String::from(sign);
    if days > 0 {
        text.push_str(&format!("{days}."));
    }
    text.push_str(&format!("{hours:02}:{minutes:02}:{seconds:02}"));
    if ticks > 0 {
        text.push_str(&format!(".{ticks:07}"));
    }
    text
}

/// Orders commands as upstream's `GET /api/v5/command` does: started first,
/// then by status in `CommandStatus` order, then high priority first. Upstream
/// keeps queue order for ties; id order is the same thing here.
pub fn sort_for_listing(commands: &mut [Command]) {
    commands.sort_by_key(|command| {
        (
            command.status != Status::Started,
            status_rank(command.status),
            Reverse(command.priority),
            command.id,
        )
    });
}

fn status_rank(status: Status) -> u8 {
    match status {
        Status::Queued => 0,
        Status::Started => 1,
        Status::Completed => 2,
        Status::Failed => 3,
        Status::Aborted => 4,
        Status::Cancelled => 5,
        Status::Orphaned => 6,
    }
}

/// Keys of the resource and of Sonarr's base `Command`. Whatever else a client
/// POSTs is the command's own arguments (upstream deserializes the whole body
/// into the command's class).
const RESOURCE_KEYS: &[&str] = &[
    "id",
    "name",
    "commandName",
    "message",
    "body",
    "priority",
    "status",
    "result",
    "queued",
    "started",
    "ended",
    "duration",
    "exception",
    "trigger",
    "clientUserAgent",
    "stateChangeTime",
    "sendUpdatesToClient",
    "updateScheduledTask",
    "lastExecutionTime",
    "completionMessage",
    "requiresDiskAccess",
    "isExclusive",
    "isLongRunning",
    "lastStartTime",
    "suppressMessages",
];

/// The fields of a POST body that steer queuing.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestFields {
    name: Option<Value>,
    priority: Option<Priority>,
    send_updates_to_client: Option<bool>,
}

/// A parsed `POST /api/v5/command` body.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandRequest {
    pub name: String,
    pub priority: Priority,
    /// What the client asked for; the queued command always sends updates,
    /// and this decides `suppressMessages` (upstream does the same).
    pub send_updates_to_client: bool,
    /// The command's own arguments, keys as the client sent them.
    pub arguments: Value,
}

/// Why a POST body was refused.
#[derive(Debug)]
pub enum CommandRequestError {
    /// Not a JSON object, or a field of the wrong type.
    Invalid(String),
    /// `name` missing or blank; carries what was sent.
    NameBlank(Value),
}

impl CommandRequest {
    /// Reads a POST body: names and enum values in any letter case.
    pub fn parse(body: Value) -> Result<Self, CommandRequestError> {
        let Value::Object(object) = body else {
            return Err(CommandRequestError::Invalid(
                "the command body must be a JSON object".to_owned(),
            ));
        };
        let fields = case_insensitive::from_value::<RequestFields>(Value::Object(object.clone()))
            .map_err(|error| CommandRequestError::Invalid(error.to_string()))?;
        let name = match fields.name {
            Some(Value::String(name)) if !name.trim().is_empty() => name,
            Some(Value::String(blank)) => {
                return Err(CommandRequestError::NameBlank(Value::String(blank)));
            }
            None | Some(Value::Null) => return Err(CommandRequestError::NameBlank(Value::Null)),
            Some(other) => {
                return Err(CommandRequestError::Invalid(format!(
                    "name must be a string, got {other}"
                )));
            }
        };
        let mut arguments = Map::new();
        for (key, value) in object {
            if !RESOURCE_KEYS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&key))
            {
                arguments.insert(key, value);
            }
        }
        Ok(Self {
            name,
            priority: fields.priority.unwrap_or(Priority::Normal),
            send_updates_to_client: fields.send_updates_to_client.unwrap_or(false),
            arguments: Value::Object(arguments),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn command(id: i32, status: Status, priority: Priority) -> Command {
        let at = DateTime::parse_from_rfc3339("2026-12-06T17:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        Command {
            id,
            name: "RssSync".to_owned(),
            body: json!({"seriesIds": [1]}),
            priority,
            trigger: Trigger::Manual,
            status,
            result: CommandResult::Unknown,
            message: None,
            exception: None,
            requires_disk_access: false,
            is_exclusive: false,
            is_long_running: false,
            send_updates_to_client: true,
            update_scheduled_task: true,
            client_user_agent: None,
            queued_at: at,
            started_at: None,
            ended_at: None,
            state_changed_at: at,
            attempts: 0,
            max_attempts: 2,
            suppress_messages: false,
        }
    }

    #[test]
    fn resource_matches_upstream_shape() {
        let mut stored = command(7, Status::Completed, Priority::High);
        stored.started_at = Some(stored.queued_at);
        stored.ended_at = Some(stored.queued_at + TimeDelta::milliseconds(1500));
        stored.client_user_agent = Some("Prowlarr/2.0".to_owned());
        let json = serde_json::to_value(CommandResource::from_command(&stored)).unwrap();
        assert_eq!(json["commandName"], "Rss Sync");
        assert_eq!(json["duration"], "00:00:01.5000000");
        assert_eq!(json["priority"], "high");
        assert_eq!(json["clientUserAgent"], "Prowlarr/2.0");
        assert_eq!(json["body"]["seriesIds"], json!([1]));
        assert_eq!(json["body"]["name"], "RssSync");
        assert_eq!(json["body"]["trigger"], "manual");
        assert!(
            json.get("message").is_none(),
            "null fields are left out: {json}"
        );
        assert!(
            json.get("exception").is_none(),
            "null fields are left out: {json}"
        );
    }

    #[test]
    fn browser_user_agents_are_hidden_like_upstream() {
        let mut stored = command(1, Status::Queued, Priority::Normal);
        stored.client_user_agent = Some("Mozilla/5.0 (X11)".to_owned());
        let resource = CommandResource::from_command(&stored);
        assert_eq!(resource.client_user_agent, None);
        assert_eq!(resource.body["clientUserAgent"], "Mozilla/5.0 (X11)");
    }

    #[test]
    fn timespans_use_dotnet_format() {
        assert_eq!(timespan(TimeDelta::seconds(5)), "00:00:05");
        assert_eq!(timespan(TimeDelta::seconds(90_061)), "1.01:01:01");
        assert_eq!(
            timespan(TimeDelta::microseconds(1_234_567)),
            "00:00:01.2345670"
        );
        assert_eq!(timespan(TimeDelta::seconds(-5)), "-00:00:05");
    }

    #[test]
    fn camel_case_splits_like_upstream() {
        assert_eq!(split_camel_case("RssSync"), "Rss Sync");
        assert_eq!(split_camel_case("MessagingCleanup"), "Messaging Cleanup");
        assert_eq!(split_camel_case("Backup"), "Backup");
    }

    #[test]
    fn listing_puts_started_first_then_status_then_priority() {
        let mut list = vec![
            command(1, Status::Completed, Priority::Normal),
            command(2, Status::Queued, Priority::Low),
            command(3, Status::Queued, Priority::High),
            command(4, Status::Started, Priority::Low),
        ];
        sort_for_listing(&mut list);
        let order: Vec<i32> = list.iter().map(|command| command.id).collect();
        assert_eq!(order, vec![4, 3, 2, 1]);
    }

    #[test]
    fn request_reads_fields_in_any_case_and_keeps_the_rest_as_arguments() {
        let request = CommandRequest::parse(json!({
            "Name": "RefreshSeries",
            "PRIORITY": "high",
            "sendUpdatesToClient": true,
            "seriesIds": [2, 1],
            "trigger": "scheduled",
        }))
        .unwrap();
        assert_eq!(request.name, "RefreshSeries");
        assert_eq!(request.priority, Priority::High);
        assert!(request.send_updates_to_client, "client asked for updates");
        assert_eq!(request.arguments, json!({"seriesIds": [2, 1]}));
    }

    #[test]
    fn request_without_a_name_is_a_blank_name() {
        assert!(
            matches!(
                CommandRequest::parse(json!({"priority": "normal"})),
                Err(CommandRequestError::NameBlank(Value::Null))
            ),
            "a request without a name is a blank name"
        );
        assert!(
            matches!(
                CommandRequest::parse(json!({"name": "  "})),
                Err(CommandRequestError::NameBlank(_))
            ),
            "a name of spaces is a blank name"
        );
        assert!(
            matches!(
                CommandRequest::parse(json!(["name"])),
                Err(CommandRequestError::Invalid(_))
            ),
            "a body that is no object is invalid"
        );
        assert!(
            matches!(
                CommandRequest::parse(json!({"name": "X", "priority": "urgent"})),
                Err(CommandRequestError::Invalid(_))
            ),
            "an unknown priority is invalid"
        );
    }
}

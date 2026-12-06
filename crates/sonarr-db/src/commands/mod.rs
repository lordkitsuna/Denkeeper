//! The persistent command queue (docs/DECISIONS.md D6).
//!
//! Sonarr keeps its queue in memory and marks every started command
//! `orphaned` after a restart (FINDINGS.md). Here the table is the queue:
//! claiming, leases, retries and exclusivity are all transactions on it, so a
//! crash or restart loses nothing.

mod worker;

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

pub use worker::{
    CommandError, Definition, HandlerResult, Registry, UnknownCommand, Worker, WorkerOptions,
};

/// `pg_notify` channel written by the `commands_notify` triggers.
pub const NOTIFY_CHANNEL: &str = "sonarr_commands";

/// Advisory lock key that serializes claims, so exclusivity checks and the
/// claim itself can't interleave between workers. Arbitrary, fixed.
const CLAIM_LOCK_KEY: i64 = 0x736f_6e61_7272_0001;

/// Sonarr's `CommandStatus`, spelled as API v5 spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Status {
    Queued,
    Started,
    Completed,
    Failed,
    Aborted,
    Cancelled,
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

/// Sonarr's `CommandTrigger`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Trigger {
    Unspecified,
    Manual,
    Scheduled,
}

/// Sonarr's `CommandResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "camelCase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum CommandResult {
    Unknown,
    Successful,
    Unsuccessful,
    Indeterminate,
}

impl Status {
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

/// A command row.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub id: i32,
    pub name: String,
    pub body: Value,
    pub priority: Priority,
    pub trigger: Trigger,
    pub status: Status,
    pub result: CommandResult,
    pub message: Option<String>,
    pub exception: Option<String>,
    pub requires_disk_access: bool,
    pub is_exclusive: bool,
    pub is_long_running: bool,
    pub send_updates_to_client: bool,
    pub update_scheduled_task: bool,
    pub client_user_agent: Option<String>,
    pub queued_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub state_changed_at: DateTime<Utc>,
    pub attempts: i32,
    pub max_attempts: i32,
}

/// What to queue. Build one with [`Registry::new_command`] so the name and flags
/// come from the command's definition.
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
    pub update_scheduled_task: bool,
    pub client_user_agent: Option<String>,
    pub max_attempts: i32,
}

/// Result of [`push`].
#[derive(Debug, Clone, PartialEq)]
pub enum Pushed {
    Created(Command),
    /// An identical command was already queued or running; it is returned
    /// instead of queuing a second one (Sonarr's `Push`).
    Existing(Command),
}

impl Pushed {
    pub fn command(&self) -> &Command {
        match self {
            Pushed::Created(command) | Pushed::Existing(command) => command,
        }
    }
}

/// How a run ended, from the worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Completed {
        message: Option<String>,
    },
    Failed {
        message: String,
        exception: Option<String>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum CancelError {
    #[error("command {0} not found")]
    NotFound(i32),
    /// Sonarr answers 409 Conflict ("Unable to cancel task").
    #[error("command {0} is not queued")]
    NotQueued(i32),
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
}

fn seconds(duration: Duration) -> f64 {
    duration.as_secs_f64()
}

/// Queues `new`, or returns the identical command already queued or running.
pub async fn push(pool: &PgPool, new: &NewCommand) -> Result<Pushed, sqlx::Error> {
    // Two tries: the existing duplicate can finish between the insert and the
    // lookup, and then a fresh insert succeeds.
    for _ in 0..2 {
        let created = sqlx::query_as!(
            Command,
            r#"
            INSERT INTO commands (name, body, priority, trigger, requires_disk_access, is_exclusive,
                                  is_long_running, send_updates_to_client, update_scheduled_task,
                                  client_user_agent, max_attempts)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
            ON CONFLICT (name, md5(body::text)) WHERE status IN ('queued', 'started') DO NOTHING
            RETURNING id, name, body, priority AS "priority: Priority", trigger AS "trigger: Trigger",
                      status AS "status: Status", result AS "result: CommandResult", message, exception,
                      requires_disk_access, is_exclusive, is_long_running, send_updates_to_client,
                      update_scheduled_task, client_user_agent, queued_at, started_at, ended_at,
                      state_changed_at, attempts, max_attempts
            "#,
            new.name,
            new.body,
            new.priority as i16,
            new.trigger.as_str(),
            new.flags.requires_disk_access,
            new.flags.is_exclusive,
            new.flags.is_long_running,
            new.send_updates_to_client,
            new.update_scheduled_task,
            new.client_user_agent,
            new.max_attempts,
        )
        .fetch_optional(pool)
        .await?;
        if let Some(command) = created {
            return Ok(Pushed::Created(command));
        }

        let existing = sqlx::query_as!(
            Command,
            r#"
            SELECT id, name, body, priority AS "priority: Priority", trigger AS "trigger: Trigger",
                   status AS "status: Status", result AS "result: CommandResult", message, exception,
                   requires_disk_access, is_exclusive, is_long_running, send_updates_to_client,
                   update_scheduled_task, client_user_agent, queued_at, started_at, ended_at,
                   state_changed_at, attempts, max_attempts
            FROM commands
            WHERE name = $1 AND md5(body::text) = md5($2::jsonb::text)
              AND status IN ('queued', 'started')
            "#,
            new.name,
            new.body,
        )
        .fetch_optional(pool)
        .await?;
        if let Some(command) = existing {
            return Ok(Pushed::Existing(command));
        }
    }
    Err(sqlx::Error::Protocol(
        "command kept changing while being queued".into(),
    ))
}

/// Starts the next command that may run now, leasing it to `owner` for `lease`.
///
/// Sonarr's `CommandQueue.TryGet` rules: while a disk-access command runs, only
/// commands without disk access may start; while a long-running command runs,
/// exclusive commands wait; nothing starts beside an exclusive command, and an
/// exclusive command waits until nothing runs. Order: priority, then queue time.
pub async fn claim(
    pool: &PgPool,
    owner: Uuid,
    lease: Duration,
) -> Result<Option<Command>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query!("SELECT pg_advisory_xact_lock($1)", CLAIM_LOCK_KEY)
        .execute(&mut *tx)
        .await?;

    let running = sqlx::query!(
        r#"
        SELECT coalesce(bool_or(requires_disk_access), false) AS "disk!",
               coalesce(bool_or(is_long_running), false)      AS "long_running!",
               coalesce(bool_or(is_exclusive), false)         AS "exclusive!",
               count(*)                                       AS "count!"
        FROM commands WHERE status = 'started'
        "#
    )
    .fetch_one(&mut *tx)
    .await?;
    if running.exclusive {
        return Ok(None);
    }

    let candidate = sqlx::query!(
        r#"
        SELECT id, is_exclusive FROM commands
        WHERE status = 'queued'
          AND (NOT $1 OR NOT requires_disk_access)
          AND ($1 OR NOT $2 OR NOT is_exclusive)
        ORDER BY priority DESC, queued_at, id
        LIMIT 1
        "#,
        running.disk,
        running.long_running,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(candidate) = candidate else {
        return Ok(None);
    };
    if candidate.is_exclusive && running.count > 0 {
        return Ok(None);
    }

    let command = sqlx::query_as!(
        Command,
        r#"
        UPDATE commands
        SET status = 'started', started_at = now(), attempts = attempts + 1,
            lease_owner = $2, lease_expires_at = now() + make_interval(secs => $3)
        WHERE id = $1
        RETURNING id, name, body, priority AS "priority: Priority", trigger AS "trigger: Trigger",
                  status AS "status: Status", result AS "result: CommandResult", message, exception,
                  requires_disk_access, is_exclusive, is_long_running, send_updates_to_client,
                  update_scheduled_task, client_user_agent, queued_at, started_at, ended_at,
                  state_changed_at, attempts, max_attempts
        "#,
        candidate.id,
        owner,
        seconds(lease),
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(command))
}

/// Extends the lease. `false` means `owner` no longer holds the command (its
/// lease expired and it was recovered), so the run must stop.
pub async fn heartbeat(
    pool: &PgPool,
    id: i32,
    owner: Uuid,
    lease: Duration,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        r#"
        UPDATE commands SET lease_expires_at = now() + make_interval(secs => $3)
        WHERE id = $1 AND lease_owner = $2 AND status = 'started'
        "#,
        id,
        owner,
        seconds(lease),
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Records how a run ended. `false` if `owner` had lost the command.
pub async fn finish(
    pool: &PgPool,
    id: i32,
    owner: Uuid,
    outcome: &Outcome,
) -> Result<bool, sqlx::Error> {
    let (status, result, message, exception) = match outcome {
        Outcome::Completed { message } => {
            (Status::Completed, "successful", message.as_deref(), None)
        }
        Outcome::Failed { message, exception } => (
            Status::Failed,
            "unsuccessful",
            Some(message.as_str()),
            exception.as_deref(),
        ),
    };
    let done = sqlx::query!(
        r#"
        UPDATE commands
        SET status = $3, result = $4, message = coalesce($5, message), exception = $6,
            ended_at = now(), lease_owner = NULL, lease_expires_at = NULL
        WHERE id = $1 AND lease_owner = $2 AND status = 'started'
        "#,
        id,
        owner,
        status.as_str(),
        result,
        message,
        exception,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Puts every command `owner` still runs back in the queue, giving back the
/// attempt: used on clean shutdown, where the run was interrupted, not failed.
pub async fn release_owned(pool: &PgPool, owner: Uuid) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!(
        r#"
        UPDATE commands
        SET status = 'queued', started_at = NULL, attempts = greatest(attempts - 1, 0),
            lease_owner = NULL, lease_expires_at = NULL
        WHERE lease_owner = $1 AND status = 'started'
        "#,
        owner,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Counts from [`recover_expired`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Recovered {
    pub requeued: u64,
    pub orphaned: u64,
}

/// Commands whose lease ran out (the worker died or hung) go back to the queue
/// while attempts remain, otherwise they end as `orphaned`.
pub async fn recover_expired(pool: &PgPool) -> Result<Recovered, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        WITH expired AS (
            SELECT id FROM commands
            WHERE status = 'started' AND lease_expires_at < now()
            FOR UPDATE SKIP LOCKED
        )
        UPDATE commands c
        SET status     = CASE WHEN c.attempts < c.max_attempts THEN 'queued' ELSE 'orphaned' END,
            started_at = CASE WHEN c.attempts < c.max_attempts THEN NULL ELSE c.started_at END,
            ended_at   = CASE WHEN c.attempts < c.max_attempts THEN NULL ELSE now() END,
            message    = CASE WHEN c.attempts < c.max_attempts THEN c.message
                              ELSE 'Stopped responding (lease expired) and out of attempts' END,
            lease_owner = NULL, lease_expires_at = NULL
        FROM expired
        WHERE c.id = expired.id
        RETURNING c.status AS "status: Status"
        "#
    )
    .fetch_all(pool)
    .await?;
    let mut recovered = Recovered::default();
    for row in rows {
        match row.status {
            Status::Queued => recovered.requeued += 1,
            _ => recovered.orphaned += 1,
        }
    }
    if recovered != Recovered::default() {
        tracing::warn!(
            requeued = recovered.requeued,
            orphaned = recovered.orphaned,
            "recovered commands with expired leases"
        );
    }
    Ok(recovered)
}

/// Cancels a command that hasn't started (Sonarr only cancels queued ones).
pub async fn cancel(pool: &PgPool, id: i32) -> Result<Command, CancelError> {
    let cancelled = sqlx::query_as!(
        Command,
        r#"
        UPDATE commands SET status = 'cancelled', ended_at = now()
        WHERE id = $1 AND status = 'queued'
        RETURNING id, name, body, priority AS "priority: Priority", trigger AS "trigger: Trigger",
                  status AS "status: Status", result AS "result: CommandResult", message, exception,
                  requires_disk_access, is_exclusive, is_long_running, send_updates_to_client,
                  update_scheduled_task, client_user_agent, queued_at, started_at, ended_at,
                  state_changed_at, attempts, max_attempts
        "#,
        id,
    )
    .fetch_optional(pool)
    .await?;
    match cancelled {
        Some(command) => Ok(command),
        None if get(pool, id).await?.is_some() => Err(CancelError::NotQueued(id)),
        None => Err(CancelError::NotFound(id)),
    }
}

pub async fn get(pool: &PgPool, id: i32) -> Result<Option<Command>, sqlx::Error> {
    sqlx::query_as!(
        Command,
        r#"
        SELECT id, name, body, priority AS "priority: Priority", trigger AS "trigger: Trigger",
               status AS "status: Status", result AS "result: CommandResult", message, exception,
               requires_disk_access, is_exclusive, is_long_running, send_updates_to_client,
               update_scheduled_task, client_user_agent, queued_at, started_at, ended_at,
               state_changed_at, attempts, max_attempts
        FROM commands WHERE id = $1
        "#,
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Deletes commands that ended more than `older_than` ago (Sonarr keeps a day).
pub async fn trim(pool: &PgPool, older_than: Duration) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!(
        "DELETE FROM commands WHERE ended_at < now() - make_interval(secs => $1)",
        seconds(older_than),
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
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

//! The queue's SQL: push, claim, leases, results, recovery, cancel, trim.

use std::time::Duration;

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::commands::command::{
    Command, CommandResult, NewCommand, Outcome, Priority, Pushed, Status, Trigger,
};

/// `pg_notify` channel written by the `commands_notify` triggers.
pub const NOTIFY_CHANNEL: &str = "sonarr_commands";

/// Advisory lock key that serializes claims, so exclusivity checks and the
/// claim itself can't interleave between workers. Arbitrary, fixed.
const CLAIM_LOCK_KEY: i64 = 0x736f_6e61_7272_0001;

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
    let mut connection = pool.acquire().await?;
    push_in(&mut connection, new).await
}

/// [`push`] on a connection, so a command can be queued in the transaction
/// that makes it necessary; the worker hears of it when that commits.
pub async fn push_in(
    connection: &mut PgConnection,
    new: &NewCommand,
) -> Result<Pushed, sqlx::Error> {
    // Two tries: the existing duplicate can finish between the insert and the
    // lookup, and then a fresh insert succeeds.
    for _ in 0..2 {
        let created = sqlx::query_as!(
            Command,
            r#"
            INSERT INTO commands (name, body, priority, trigger, requires_disk_access, is_exclusive,
                                  is_long_running, send_updates_to_client, update_scheduled_task,
                                  client_user_agent, max_attempts, suppress_messages)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
            ON CONFLICT (name, md5(body::text)) WHERE status IN ('queued', 'started') DO NOTHING
            RETURNING id, name, body, priority AS "priority: Priority", trigger AS "trigger: Trigger",
                      status AS "status: Status", result AS "result: CommandResult", message, exception,
                      requires_disk_access, is_exclusive, is_long_running, send_updates_to_client,
                      update_scheduled_task, client_user_agent, queued_at, started_at, ended_at,
                      state_changed_at, attempts, max_attempts, suppress_messages
            "#,
            new.name,
            new.body,
            new.priority as i16,
            new.trigger.as_str(),
            new.flags.requires_disk_access,
            new.flags.is_exclusive,
            new.flags.is_long_running,
            new.send_updates_to_client,
            new.updates_scheduled_task(),
            new.client_user_agent,
            new.max_attempts,
            new.suppress_messages,
        )
        .fetch_optional(&mut *connection)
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
                   state_changed_at, attempts, max_attempts, suppress_messages
            FROM commands
            WHERE name = $1 AND md5(body::text) = md5($2::jsonb::text)
              AND status IN ('queued', 'started')
            "#,
            new.name,
            new.body,
        )
        .fetch_optional(&mut *connection)
        .await?;
        if let Some(command) = existing {
            return Ok(Pushed::Existing(command));
        }
    }
    Err(sqlx::Error::Protocol(
        "command kept changing while being queued".to_owned(),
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
    claim_from(pool, owner, lease, Priority::Low).await
}

/// [`claim`] among the commands of priority `floor` and above: the
/// worker's slot kept for high-priority commands (D261).
///
/// # Errors
/// The database's.
pub async fn claim_from(
    pool: &PgPool,
    owner: Uuid,
    lease: Duration,
    floor: Priority,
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
    // Paused by the user (D191): nothing starts.
    let paused = sqlx::query_scalar!("SELECT paused FROM command_queue_state WHERE id = 1")
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or(false);
    if paused {
        return Ok(None);
    }

    let candidate = sqlx::query!(
        r#"
        SELECT id, is_exclusive FROM commands
        WHERE status = 'queued'
          AND (NOT $1 OR NOT requires_disk_access)
          AND ($1 OR NOT $2 OR NOT is_exclusive)
          AND priority >= $3
        ORDER BY priority DESC, queued_at, id
        LIMIT 1
        "#,
        running.disk,
        running.long_running,
        floor as i16,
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
                  state_changed_at, attempts, max_attempts, suppress_messages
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

/// Extends the lease. `false` means `owner`'s run `attempt` no longer holds
/// the command (its lease expired and it was recovered, perhaps by the
/// same owner as a new attempt), so the run must stop.
pub async fn heartbeat(
    pool: &PgPool,
    id: i32,
    owner: Uuid,
    attempt: i32,
    lease: Duration,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        r#"
        UPDATE commands SET lease_expires_at = now() + make_interval(secs => $3)
        WHERE id = $1 AND lease_owner = $2 AND attempts = $4 AND status = 'started'
        "#,
        id,
        owner,
        seconds(lease),
        attempt,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Sets a running command's progress message ("Removed 40 of 1,953"),
/// which the pages following it show as it changes. Nothing when it is no
/// longer running.
pub async fn progress(pool: &PgPool, id: i32, message: &str) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE commands SET message = $2 WHERE id = $1 AND status = 'started'",
        id,
        message,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Records how a run ended. `false` if `owner`'s run `attempt` had lost
/// the command.
pub async fn finish(
    pool: &PgPool,
    id: i32,
    owner: Uuid,
    attempt: i32,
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
    // A completed command that updates its scheduled task records the run
    // there in the same statement (upstream's `TaskManager` on
    // `CommandExecutedEvent`).
    let done = sqlx::query_scalar!(
        r#"
        WITH done AS (
            UPDATE commands
            SET status = $3, result = $4, message = coalesce($5, message), exception = $6,
                ended_at = now(), lease_owner = NULL, lease_expires_at = NULL
            WHERE id = $1 AND lease_owner = $2 AND attempts = $7 AND status = 'started'
            RETURNING name, update_scheduled_task, started_at
        ), task AS (
            UPDATE scheduled_tasks t
            SET last_execution = now(), last_start = done.started_at
            FROM done
            WHERE done.update_scheduled_task AND $3 = 'completed' AND t.name = done.name
            RETURNING 1
        )
        SELECT count(*) AS "count!" FROM done
        "#,
        id,
        owner,
        status.as_str(),
        result,
        message,
        exception,
        attempt,
    )
    .fetch_one(pool)
    .await?;
    Ok(done == 1)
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

/// Whether the user paused the queue (D191).
pub async fn paused(pool: &PgPool) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query_scalar!("SELECT paused FROM command_queue_state WHERE id = 1")
            .fetch_optional(pool)
            .await?
            .unwrap_or(false),
    )
}

/// Pauses the queue or resumes it (D191). Pausing stops new commands
/// from starting; running ones finish. Resuming wakes the workers.
pub async fn set_paused(pool: &PgPool, paused: bool) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO command_queue_state (id, paused) VALUES (1, $1)
         ON CONFLICT (id) DO UPDATE SET paused = $1",
        paused
    )
    .execute(pool)
    .await?;
    if !paused {
        sqlx::query!("SELECT pg_notify($1, '')", NOTIFY_CHANNEL)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// Cancels every queued command (D191's "cancel all"); started ones run
/// on, as [`cancel`] leaves them. Returns how many were cancelled.
pub async fn cancel_queued(pool: &PgPool) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE commands SET status = 'cancelled', ended_at = now() WHERE status = 'queued'"
    )
    .execute(pool)
    .await?
    .rows_affected())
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
                  state_changed_at, attempts, max_attempts, suppress_messages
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

/// Commands an API client should see: everything queued or running, plus those
/// that ended within `ended_within`. Sonarr shows what its in-memory queue
/// still holds, which drops finished commands after about five minutes.
pub async fn list_recent(
    pool: &PgPool,
    ended_within: Duration,
) -> Result<Vec<Command>, sqlx::Error> {
    sqlx::query_as!(
        Command,
        r#"
        SELECT id, name, body, priority AS "priority: Priority", trigger AS "trigger: Trigger",
               status AS "status: Status", result AS "result: CommandResult", message, exception,
               requires_disk_access, is_exclusive, is_long_running, send_updates_to_client,
               update_scheduled_task, client_user_agent, queued_at, started_at, ended_at,
               state_changed_at, attempts, max_attempts, suppress_messages
        FROM commands
        WHERE status IN ('queued', 'started')
           OR ended_at > now() - make_interval(secs => $1)
        ORDER BY id
        "#,
        seconds(ended_within),
    )
    .fetch_all(pool)
    .await
}

pub async fn get(pool: &PgPool, id: i32) -> Result<Option<Command>, sqlx::Error> {
    sqlx::query_as!(
        Command,
        r#"
        SELECT id, name, body, priority AS "priority: Priority", trigger AS "trigger: Trigger",
               status AS "status: Status", result AS "result: CommandResult", message, exception,
               requires_disk_access, is_exclusive, is_long_running, send_updates_to_client,
               update_scheduled_task, client_user_agent, queued_at, started_at, ended_at,
               state_changed_at, attempts, max_attempts, suppress_messages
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

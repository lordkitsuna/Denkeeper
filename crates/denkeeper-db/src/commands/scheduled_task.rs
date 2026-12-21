//! Scheduled tasks: commands pushed on an interval (upstream's
//! `Jobs/TaskManager` and `Jobs/Scheduler`).

use chrono::DateTime;
use chrono::Utc;
use sqlx::PgPool;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledTask {
    /// API v5's task id.
    pub id: i32,
    /// The command's name.
    pub name: String,
    pub interval_minutes: i32,
    /// When it last completed.
    pub last_execution: Option<DateTime<Utc>>,
    /// When it was last pushed or started.
    pub last_start: Option<DateTime<Utc>>,
}

/// Registers a task or changes its interval; its run times are kept.
pub async fn ensure_scheduled_task(
    pool: &PgPool,
    name: &str,
    interval_minutes: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        INSERT INTO scheduled_tasks (name, interval_minutes) VALUES ($1, $2)
        ON CONFLICT (name) DO UPDATE SET interval_minutes = excluded.interval_minutes
        "#,
        name,
        interval_minutes
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Registers a task at `interval_minutes` unless it's registered; a
/// stored interval (one the user set) is kept.
pub async fn register_scheduled_task(
    pool: &PgPool,
    name: &str,
    interval_minutes: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO scheduled_tasks (name, interval_minutes) VALUES ($1, $2) ON CONFLICT (name) DO NOTHING",
        name,
        interval_minutes
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Unregisters a task (a schedule turned off, as an RSS sync interval of
/// 0); its command can still be run by hand.
pub async fn remove_scheduled_task(pool: &PgPool, name: &str) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM scheduled_tasks WHERE name = $1", name)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn scheduled_tasks(pool: &PgPool) -> Result<Vec<ScheduledTask>, sqlx::Error> {
    sqlx::query_as!(
        ScheduledTask,
        "SELECT id, name, interval_minutes, last_execution, last_start FROM scheduled_tasks ORDER BY name"
    )
    .fetch_all(pool)
    .await
}

/// Claims the tasks due now: neither completed nor pushed within their
/// interval. Claiming sets `last_start`, so a task whose command keeps
/// failing is retried once per interval, not on every tick.
pub async fn claim_due_tasks(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        UPDATE scheduled_tasks SET last_start = now()
        WHERE greatest(last_execution, last_start) IS NULL
           OR greatest(last_execution, last_start)
              + make_interval(mins => interval_minutes) <= now()
        RETURNING name
        "#
    )
    .fetch_all(pool)
    .await
}

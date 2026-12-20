//! The database log (D124, upstream's `Logs` table): events written by
//! the server's `tracing` layer, read paged by `/api/v5/log`.

use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// An event to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewLogEvent {
    pub time: DateTime<Utc>,
    /// `trace` to `fatal`.
    pub level: &'static str,
    pub logger: String,
    pub message: String,
}

/// A stored event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEvent {
    pub id: i64,
    pub time: DateTime<Utc>,
    pub level: String,
    pub logger: String,
    pub message: String,
    pub exception: Option<String>,
    pub exception_type: Option<String>,
}

/// Stores `events` in one statement.
pub async fn insert_log_events(pool: &PgPool, events: &[NewLogEvent]) -> Result<(), sqlx::Error> {
    if events.is_empty() {
        return Ok(());
    }
    let times: Vec<DateTime<Utc>> = events.iter().map(|event| event.time).collect();
    let levels: Vec<String> = events.iter().map(|event| event.level.to_owned()).collect();
    let loggers: Vec<String> = events.iter().map(|event| event.logger.clone()).collect();
    let messages: Vec<String> = events.iter().map(|event| event.message.clone()).collect();
    sqlx::query!(
        "INSERT INTO logs.events (time, level, logger, message)
         SELECT * FROM unnest($1::timestamptz[], $2::text[], $3::text[], $4::text[])",
        &times,
        &levels,
        &loggers,
        &messages,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// How many events have one of `levels` (all when empty).
pub async fn log_event_count(pool: &PgPool, levels: &[&str]) -> Result<i64, sqlx::Error> {
    let levels: Vec<String> = levels.iter().map(|level| (*level).to_owned()).collect();
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!" FROM logs.events
           WHERE cardinality($1::text[]) = 0 OR level = ANY($1)"#,
        &levels,
    )
    .fetch_one(pool)
    .await
}

/// One page of events with one of `levels` (all when empty), by id: the
/// order they were written in.
pub async fn log_event_page(
    pool: &PgPool,
    levels: &[&str],
    ascending: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<LogEvent>, sqlx::Error> {
    let levels: Vec<String> = levels.iter().map(|level| (*level).to_owned()).collect();
    sqlx::query_as!(
        LogEvent,
        r#"SELECT id, time, level, logger, message, exception, exception_type
           FROM logs.events
           WHERE cardinality($1::text[]) = 0 OR level = ANY($1)
           ORDER BY CASE WHEN $2 THEN id END ASC, CASE WHEN NOT $2 THEN id END DESC
           LIMIT $3 OFFSET $4"#,
        &levels,
        ascending,
        limit,
        offset,
    )
    .fetch_all(pool)
    .await
}

/// Upstream's `TrimLogDatabase`: deletes events from before `before`; how
/// many.
pub async fn trim_log_events(pool: &PgPool, before: DateTime<Utc>) -> Result<u64, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM logs.events WHERE time <= $1", before)
            .execute(pool)
            .await?
            .rows_affected(),
    )
}

/// Upstream's `ClearLog` command: every event goes.
pub async fn clear_log_events(pool: &PgPool) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!("DELETE FROM logs.events")
        .execute(pool)
        .await?
        .rows_affected())
}

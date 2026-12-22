//! The notification outbox (migration 28, D37): events queued in the
//! transaction that caused them, delivered and retried by the server's
//! delivery loop.

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use sqlx::PgPool;

/// An event to queue, with upstream's rules for who gets it.
#[derive(Debug, Clone)]
pub struct NewNotification<'a> {
    /// The event's name (`Grab`).
    pub event: &'a str,
    /// Events a connection must all have on (an upgrade needs `Download`
    /// and `Upgrade`, as upstream).
    pub required: &'a [&'a str],
    /// For upstream's tag rule: a connection with tags only hears about
    /// series sharing one, and nothing about events without a series.
    pub series_id: Option<i32>,
    /// The same for a movie's notice (D166): the movie's tags.
    pub movie_id: Option<i32>,
    /// The same for an artist's notice (D177): the artist's tags.
    pub artist_id: Option<i32>,
    /// The library whose connections hear it (`series`, `movies`,
    /// `music`); `None`
    /// for both, once per linked pair, the shows' copy first (health).
    pub library: Option<&'a str>,
    /// Health events ignore tags, as upstream.
    pub ignore_tags: bool,
    /// A health warning: only connections with `includeHealthWarnings`.
    pub warning: bool,
    pub notice: &'a Value,
}

/// Queues `notification` for every connection that wants it. Writes
/// nothing (and returns `None`) when none does.
pub async fn enqueue_notification(
    connection: &mut sqlx::PgConnection,
    notification: &NewNotification<'_>,
) -> Result<Option<i64>, sqlx::Error> {
    let required: Vec<String> = notification
        .required
        .iter()
        .map(|e| (*e).to_owned())
        .collect();
    let id = sqlx::query_scalar!(
        r#"
        WITH candidates AS (
            SELECT c.id, c.link_id, c.library FROM connections c
            WHERE ($7::text IS NULL OR c.library = $7)
              AND $1::text[] <@ c.events
              AND (NOT $2 OR c.include_health_warnings)
              AND ($3
                   OR NOT EXISTS (SELECT 1 FROM connection_tags ct WHERE ct.connection_id = c.id)
                   OR EXISTS (SELECT 1 FROM connection_tags ct
                              JOIN series_tags st ON st.tag_id = ct.tag_id
                              WHERE ct.connection_id = c.id AND st.series_id = $4)
                   OR EXISTS (SELECT 1 FROM connection_tags ct
                              JOIN movie_tags mt ON mt.tag_id = ct.tag_id
                              WHERE ct.connection_id = c.id AND mt.movie_id = $8)
                   OR EXISTS (SELECT 1 FROM connection_tags ct
                              JOIN artist_tags at ON at.tag_id = ct.tag_id
                              WHERE ct.connection_id = c.id AND at.artist_id = $9))
        ), targets AS (
            -- A linked pair hears an event for both libraries once (D166).
            SELECT DISTINCT ON (link_id) id FROM candidates
            ORDER BY link_id, library <> 'series'
        ), event AS (
            INSERT INTO notification_events (event, notice)
            SELECT $5, $6 WHERE EXISTS (SELECT 1 FROM targets)
            RETURNING id
        ), deliveries AS (
            INSERT INTO notification_deliveries (event_id, connection_id)
            SELECT event.id, targets.id FROM event, targets
        )
        SELECT id AS "id!" FROM event
        "#,
        &required,
        notification.warning,
        notification.ignore_tags,
        notification.series_id,
        notification.event,
        notification.notice,
        notification.library,
        notification.movie_id,
        notification.artist_id,
    )
    .fetch_optional(connection)
    .await?;
    Ok(id)
}

/// A delivery claimed for sending.
#[derive(Debug, Clone, PartialEq)]
pub struct DueDelivery {
    pub event_id: i64,
    pub connection_id: i32,
    /// Including this one.
    pub attempts: i32,
    pub notice: Value,
    pub connection_name: String,
    pub implementation: String,
    pub settings: Map<String, Value>,
}

/// Claims up to `limit` deliveries that are due: each is leased for
/// `lease_seconds` (another worker skips it meanwhile; one that crashed
/// mid-send is retried after the lease) and its attempt counted.
pub async fn claim_due_deliveries(
    pool: &PgPool,
    limit: i64,
    lease_seconds: f64,
) -> Result<Vec<DueDelivery>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        WITH due AS (
            SELECT event_id, connection_id FROM notification_deliveries
            WHERE next_attempt_at <= now()
            ORDER BY next_attempt_at
            LIMIT $1
            FOR UPDATE SKIP LOCKED
        ), claimed AS (
            UPDATE notification_deliveries d
            SET attempts = d.attempts + 1,
                next_attempt_at = now() + make_interval(secs => $2)
            FROM due
            WHERE d.event_id = due.event_id AND d.connection_id = due.connection_id
            RETURNING d.event_id, d.connection_id, d.attempts
        )
        SELECT claimed.event_id, claimed.connection_id, claimed.attempts, e.notice,
               c.name, c.implementation, c.settings
        FROM claimed
        JOIN notification_events e ON e.id = claimed.event_id
        JOIN connections c ON c.id = claimed.connection_id
        ORDER BY claimed.event_id
        "#,
        limit,
        lease_seconds,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| DueDelivery {
            event_id: row.event_id,
            connection_id: row.connection_id,
            attempts: row.attempts,
            notice: row.notice,
            connection_name: row.name,
            implementation: row.implementation,
            settings: match row.settings {
                Value::Object(map) => map,
                _ => Map::new(),
            },
        })
        .collect())
}

pub async fn delivery_sent(
    pool: &PgPool,
    event_id: i64,
    connection_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"UPDATE notification_deliveries
           SET sent_at = now(), next_attempt_at = NULL, last_error = NULL
           WHERE event_id = $1 AND connection_id = $2"#,
        event_id,
        connection_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Records a failed attempt: tried again at `retry_at`, or given up when
/// `None`.
pub async fn delivery_failed(
    pool: &PgPool,
    event_id: i64,
    connection_id: i32,
    error: &str,
    retry_at: Option<DateTime<Utc>>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"UPDATE notification_deliveries
           SET last_error = $3, next_attempt_at = $4
           WHERE event_id = $1 AND connection_id = $2"#,
        event_id,
        connection_id,
        error,
        retry_at
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes events older than `before` whose deliveries are all finished
/// (sent or given up); returns how many.
pub async fn trim_notifications(pool: &PgPool, before: DateTime<Utc>) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!(
        r#"
        DELETE FROM notification_events e
        WHERE e.created_at < $1
          AND NOT EXISTS (SELECT 1 FROM notification_deliveries d
                          WHERE d.event_id = e.id AND d.next_attempt_at IS NOT NULL)
        "#,
        before
    )
    .execute(pool)
    .await?;
    Ok(deleted.rows_affected())
}

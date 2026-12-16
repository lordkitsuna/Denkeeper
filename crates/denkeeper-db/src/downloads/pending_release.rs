//! Pending releases (upstream's `PendingReleaseRepository`; D38).

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgExecutor;

#[derive(Debug, Clone, PartialEq)]
pub struct PendingRelease {
    pub id: i32,
    pub series_id: i32,
    /// `None` for a pushed release from an indexer Sonarr doesn't have
    /// (migration 47).
    pub indexer_id: Option<i32>,
    pub title: String,
    pub publish_date: DateTime<Utc>,
    pub added: DateTime<Utc>,
    /// `delay`, `downloadClientUnavailable` or `fallback`.
    pub reason: String,
    pub episode_ids: Vec<i32>,
    pub release: Value,
}

/// A release to hold.
#[derive(Debug, Clone, PartialEq)]
pub struct NewPendingRelease<'a> {
    pub series_id: i32,
    pub indexer_id: Option<i32>,
    pub title: &'a str,
    pub publish_date: DateTime<Utc>,
    pub reason: &'a str,
    pub episode_ids: &'a [i32],
    pub release: &'a Value,
}

/// Every pending release, oldest first.
pub async fn pending_releases(
    executor: impl PgExecutor<'_>,
) -> Result<Vec<PendingRelease>, sqlx::Error> {
    sqlx::query_as!(
        PendingRelease,
        "SELECT id, series_id, indexer_id, title, publish_date, added, reason, episode_ids, release
         FROM pending_releases ORDER BY id"
    )
    .fetch_all(executor)
    .await
}

/// One series' pending releases.
pub async fn series_pending_releases(
    executor: impl PgExecutor<'_>,
    series_id: i32,
) -> Result<Vec<PendingRelease>, sqlx::Error> {
    sqlx::query_as!(
        PendingRelease,
        "SELECT id, series_id, indexer_id, title, publish_date, added, reason, episode_ids, release
         FROM pending_releases WHERE series_id = $1 ORDER BY id",
        series_id
    )
    .fetch_all(executor)
    .await
}

/// Upstream's `AddMany` for one release: the same release (title,
/// publish date, indexer) already held takes the new reason, unless it was
/// held for an unavailable client; duplicates go. Otherwise it's added.
pub async fn hold_release(
    connection: &mut sqlx::PgConnection,
    new: &NewPendingRelease<'_>,
) -> Result<(), sqlx::Error> {
    let matching = sqlx::query!(
        "SELECT id, reason FROM pending_releases
         WHERE series_id = $1 AND title = $2 AND publish_date = $3 AND indexer_id IS NOT DISTINCT FROM $4
         ORDER BY id",
        new.series_id,
        new.title,
        new.publish_date,
        new.indexer_id,
    )
    .fetch_all(&mut *connection)
    .await?;
    let Some(first) = matching.first() else {
        sqlx::query!(
            "INSERT INTO pending_releases (series_id, indexer_id, title, publish_date, reason,
                                           episode_ids, release)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
            new.series_id,
            new.indexer_id,
            new.title,
            new.publish_date,
            new.reason,
            new.episode_ids,
            new.release,
        )
        .execute(&mut *connection)
        .await?;
        return Ok(());
    };
    if first.reason != new.reason && first.reason != "downloadClientUnavailable" {
        sqlx::query!(
            "UPDATE pending_releases SET reason = $2 WHERE id = $1",
            first.id,
            new.reason
        )
        .execute(&mut *connection)
        .await?;
    }
    let duplicates: Vec<i32> = matching.iter().skip(1).map(|row| row.id).collect();
    if !duplicates.is_empty() {
        delete_pending_releases(&mut *connection, &duplicates).await?;
    }
    Ok(())
}

/// Deletes pending releases by id.
pub async fn delete_pending_releases(
    executor: impl PgExecutor<'_>,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM pending_releases WHERE id = ANY($1)", ids)
            .execute(executor)
            .await?
            .rows_affected(),
    )
}

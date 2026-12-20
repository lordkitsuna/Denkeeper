//! The movies' pending releases (Radarr's `PendingReleaseRepository`;
//! D137).

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgExecutor;

#[derive(Debug, Clone, PartialEq)]
pub struct MoviePendingRelease {
    pub id: i32,
    pub movie_id: i32,
    /// `None` for a pushed release of no known indexer.
    pub indexer_id: Option<i32>,
    pub title: String,
    pub publish_date: DateTime<Utc>,
    pub added: DateTime<Utc>,
    /// `delay`, `downloadClientUnavailable` or `fallback`.
    pub reason: String,
    pub release: Value,
}

/// A release to hold.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMoviePendingRelease<'a> {
    pub movie_id: i32,
    pub indexer_id: Option<i32>,
    pub title: &'a str,
    pub publish_date: DateTime<Utc>,
    pub reason: &'a str,
    pub release: &'a Value,
}

/// Every movie's pending releases, oldest first.
pub async fn movie_pending_releases(
    executor: impl PgExecutor<'_>,
) -> Result<Vec<MoviePendingRelease>, sqlx::Error> {
    sqlx::query_as!(
        MoviePendingRelease,
        "SELECT id, movie_id, indexer_id, title, publish_date, added, reason, release
         FROM movie_pending_releases ORDER BY id"
    )
    .fetch_all(executor)
    .await
}

/// One movie's pending releases (Radarr's `AllByMovieId`).
pub async fn movie_pending_of(
    executor: impl PgExecutor<'_>,
    movie_id: i32,
) -> Result<Vec<MoviePendingRelease>, sqlx::Error> {
    sqlx::query_as!(
        MoviePendingRelease,
        "SELECT id, movie_id, indexer_id, title, publish_date, added, reason, release
         FROM movie_pending_releases WHERE movie_id = $1 ORDER BY id",
        movie_id
    )
    .fetch_all(executor)
    .await
}

/// Radarr's `AddMany` for one release: the same release (title, publish
/// date, indexer) already held takes the new reason, unless it was held for
/// an unavailable client; duplicates go. Otherwise it's added.
pub async fn hold_movie_release(
    connection: &mut sqlx::PgConnection,
    new: &NewMoviePendingRelease<'_>,
) -> Result<(), sqlx::Error> {
    let matching = sqlx::query!(
        "SELECT id, reason FROM movie_pending_releases
         WHERE movie_id = $1 AND title = $2 AND publish_date = $3
           AND indexer_id IS NOT DISTINCT FROM $4
         ORDER BY id",
        new.movie_id,
        new.title,
        new.publish_date,
        new.indexer_id,
    )
    .fetch_all(&mut *connection)
    .await?;
    let Some(first) = matching.first() else {
        sqlx::query!(
            "INSERT INTO movie_pending_releases (movie_id, indexer_id, title, publish_date, reason,
                                                 release)
             VALUES ($1, $2, $3, $4, $5, $6)",
            new.movie_id,
            new.indexer_id,
            new.title,
            new.publish_date,
            new.reason,
            new.release,
        )
        .execute(&mut *connection)
        .await?;
        return Ok(());
    };
    if first.reason != new.reason && first.reason != "downloadClientUnavailable" {
        sqlx::query!(
            "UPDATE movie_pending_releases SET reason = $2 WHERE id = $1",
            first.id,
            new.reason
        )
        .execute(&mut *connection)
        .await?;
    }
    let duplicates: Vec<i32> = matching.iter().skip(1).map(|row| row.id).collect();
    if !duplicates.is_empty() {
        delete_movie_pending_releases(&mut *connection, &duplicates).await?;
    }
    Ok(())
}

/// Deletes pending releases by id.
pub async fn delete_movie_pending_releases(
    executor: impl PgExecutor<'_>,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM movie_pending_releases WHERE id = ANY($1)", ids)
            .execute(executor)
            .await?
            .rows_affected(),
    )
}

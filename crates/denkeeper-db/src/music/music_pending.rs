//! The music's pending releases (Lidarr's `PendingReleaseRepository`;
//! D177).

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgExecutor;

#[derive(Debug, Clone, PartialEq)]
pub struct MusicPendingRelease {
    pub id: i32,
    pub artist_id: i32,
    /// The albums the release maps to, in its order.
    pub album_ids: Vec<i32>,
    /// `None` for a pushed release of no known indexer.
    pub indexer_id: Option<i32>,
    pub title: String,
    pub publish_date: DateTime<Utc>,
    pub added: DateTime<Utc>,
    /// `delay`, `downloadClientUnavailable` or `fallback`.
    pub reason: String,
    /// Lidarr's `ReleaseSourceType` name.
    pub release_source: String,
    pub release: Value,
}

/// A release to hold.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMusicPendingRelease<'a> {
    pub artist_id: i32,
    pub album_ids: &'a [i32],
    pub indexer_id: Option<i32>,
    pub title: &'a str,
    pub publish_date: DateTime<Utc>,
    pub reason: &'a str,
    pub release_source: &'a str,
    pub release: &'a Value,
}

/// Every artist's pending releases, oldest first (Lidarr's `All`).
pub async fn music_pending_releases(
    executor: impl PgExecutor<'_>,
) -> Result<Vec<MusicPendingRelease>, sqlx::Error> {
    sqlx::query_as!(
        MusicPendingRelease,
        "SELECT id, artist_id, album_ids, indexer_id, title, publish_date, added, reason,
                release_source, release
         FROM music_pending_releases ORDER BY id"
    )
    .fetch_all(executor)
    .await
}

/// One artist's pending releases (Lidarr's `AllByArtistId`).
pub async fn music_pending_of(
    executor: impl PgExecutor<'_>,
    artist_id: i32,
) -> Result<Vec<MusicPendingRelease>, sqlx::Error> {
    sqlx::query_as!(
        MusicPendingRelease,
        "SELECT id, artist_id, album_ids, indexer_id, title, publish_date, added, reason,
                release_source, release
         FROM music_pending_releases WHERE artist_id = $1 ORDER BY id",
        artist_id
    )
    .fetch_all(executor)
    .await
}

/// Lidarr's `AddMany` for one release: the same release (title, publish
/// date, indexer) already held for any of its albums takes the new
/// reason, unless it was held for an unavailable client; duplicates go.
/// Otherwise it's added.
pub async fn hold_music_release(
    connection: &mut sqlx::PgConnection,
    new: &NewMusicPendingRelease<'_>,
) -> Result<(), sqlx::Error> {
    let matching = sqlx::query!(
        "SELECT id, reason FROM music_pending_releases
         WHERE artist_id = $1 AND album_ids && $2 AND title = $3 AND publish_date = $4
           AND indexer_id IS NOT DISTINCT FROM $5
         ORDER BY id",
        new.artist_id,
        new.album_ids,
        new.title,
        new.publish_date,
        new.indexer_id,
    )
    .fetch_all(&mut *connection)
    .await?;
    let Some(first) = matching.first() else {
        sqlx::query!(
            "INSERT INTO music_pending_releases (artist_id, album_ids, indexer_id, title,
                                                 publish_date, reason, release_source, release)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            new.artist_id,
            new.album_ids,
            new.indexer_id,
            new.title,
            new.publish_date,
            new.reason,
            new.release_source,
            new.release,
        )
        .execute(&mut *connection)
        .await?;
        return Ok(());
    };
    if first.reason != new.reason && first.reason != "downloadClientUnavailable" {
        sqlx::query!(
            "UPDATE music_pending_releases SET reason = $2 WHERE id = $1",
            first.id,
            new.reason
        )
        .execute(&mut *connection)
        .await?;
    }
    let duplicates: Vec<i32> = matching.iter().skip(1).map(|row| row.id).collect();
    if !duplicates.is_empty() {
        delete_music_pending_releases(&mut *connection, &duplicates).await?;
    }
    Ok(())
}

/// Deletes pending releases by id.
pub async fn delete_music_pending_releases(
    executor: impl PgExecutor<'_>,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM music_pending_releases WHERE id = ANY($1)", ids)
            .execute(executor)
            .await?
            .rows_affected(),
    )
}

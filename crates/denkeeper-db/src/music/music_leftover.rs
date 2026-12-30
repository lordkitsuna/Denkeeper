//! Audio files Music > Library Import left where they were
//! (`music_library_leftovers`; D198, step 23d): the library has their
//! tracks in a better copy, or already had them. Activity > Cleanup
//! lists them for the user to remove or keep, each only while its track
//! has a library file other than it; nothing removes them by itself.

use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// A file to list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMusicLeftover {
    pub path: String,
    /// Bytes.
    pub size: i64,
    /// The album that has the better copy.
    pub album_id: Option<i32>,
    /// The track whose library file it copies.
    pub track_id: i32,
    pub reason: String,
}

/// A row of `music_library_leftovers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicLeftover {
    pub id: i64,
    pub path: String,
    /// Bytes, when listed.
    pub size: i64,
    pub album_id: Option<i32>,
    pub track_id: i32,
    pub reason: String,
    pub added: DateTime<Utc>,
    /// Whether it may go: its album is there, its track has a library
    /// file other than it, and it isn't a library file itself.
    pub spare: bool,
}

/// Lists the files, in one transaction; a path listed already takes the
/// new size, album, track and reason and keeps when it was first listed.
///
/// # Errors
/// The database's.
pub async fn add_music_leftovers(
    pool: &PgPool,
    leftovers: &[NewMusicLeftover],
) -> Result<(), sqlx::Error> {
    if leftovers.is_empty() {
        return Ok(());
    }
    let mut transaction = pool.begin().await?;
    for leftover in leftovers {
        sqlx::query!(
            r#"
            INSERT INTO music_library_leftovers (path, size, album_id, track_id, reason)
            VALUES ($1, $2, $3, $4, $5)
            ON CONFLICT (path) DO UPDATE
            SET size = EXCLUDED.size, album_id = EXCLUDED.album_id,
                track_id = EXCLUDED.track_id, reason = EXCLUDED.reason
            "#,
            leftover.path,
            leftover.size.max(0),
            leftover.album_id,
            leftover.track_id,
            leftover.reason,
        )
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await
}

/// Every listed file, by path, with whether it may go.
///
/// # Errors
/// The database's.
pub async fn music_leftovers(pool: &PgPool) -> Result<Vec<MusicLeftover>, sqlx::Error> {
    leftovers_of(pool, None).await
}

/// The listed file `id`, read again (with whether it may go) right
/// before it is removed; `None` once its row is gone.
///
/// # Errors
/// The database's.
pub async fn music_leftover(pool: &PgPool, id: i64) -> Result<Option<MusicLeftover>, sqlx::Error> {
    Ok(leftovers_of(pool, Some(id)).await?.pop())
}

/// The rows, all of them or `id`'s, by path.
async fn leftovers_of(pool: &PgPool, id: Option<i64>) -> Result<Vec<MusicLeftover>, sqlx::Error> {
    sqlx::query_as!(
        MusicLeftover,
        r#"
        SELECT l.id, l.path, l.size, l.album_id, l.track_id, l.reason, l.added,
               (l.album_id IS NOT NULL
                AND NOT EXISTS (
                    SELECT 1 FROM track_files own
                    WHERE own.path = l.path AND own.album_id IS NOT NULL
                )
                AND EXISTS (
                    SELECT 1
                    FROM tracks t
                    JOIN album_releases r ON r.id = t.album_release_id
                    JOIN track_files f ON f.id = t.track_file_id
                    WHERE t.id = l.track_id AND r.album_id = l.album_id AND f.path <> l.path
                )) AS "spare!"
        FROM music_library_leftovers l
        WHERE $1::bigint IS NULL OR l.id = $1
        ORDER BY l.path, l.id
        "#,
        id,
    )
    .fetch_all(pool)
    .await
}

/// Drops the rows (files removed, or gone from disk); how many went.
///
/// # Errors
/// The database's.
pub async fn delete_music_leftovers(pool: &PgPool, ids: &[i64]) -> Result<u64, sqlx::Error> {
    if ids.is_empty() {
        return Ok(0);
    }
    Ok(sqlx::query!(
        "DELETE FROM music_library_leftovers WHERE id = ANY($1)",
        ids
    )
    .execute(pool)
    .await?
    .rows_affected())
}

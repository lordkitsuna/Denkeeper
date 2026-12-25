//! Audio files Music > Library Import left where they were
//! (`music_library_leftovers`; D198, step 23d): the library has their
//! tracks in a better copy, or already had them. Activity > Cleanup
//! lists them for the user to remove or keep; nothing removes them by
//! itself.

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
    pub reason: String,
    pub added: DateTime<Utc>,
}

/// Lists the files, in one transaction; a path listed already takes the
/// new size, album and reason and keeps when it was first listed.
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
            INSERT INTO music_library_leftovers (path, size, album_id, reason)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (path) DO UPDATE
            SET size = EXCLUDED.size, album_id = EXCLUDED.album_id, reason = EXCLUDED.reason
            "#,
            leftover.path,
            leftover.size.max(0),
            leftover.album_id,
            leftover.reason,
        )
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await
}

/// Every listed file, by path.
///
/// # Errors
/// The database's.
pub async fn music_leftovers(pool: &PgPool) -> Result<Vec<MusicLeftover>, sqlx::Error> {
    sqlx::query_as!(
        MusicLeftover,
        r#"
        SELECT id, path, size, album_id, reason, added
        FROM music_library_leftovers
        ORDER BY path, id
        "#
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

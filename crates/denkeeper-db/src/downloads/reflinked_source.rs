//! The library files Denkeeper made by a reflink (D216, migration 141),
//! with the device, inode and size of the file each was cloned from: the
//! download's file keeps them, and Activity > Cleanup reads them to keep
//! that download, as it keeps one hardlinked into the library.

use sqlx::{PgExecutor, PgPool};

/// A reflinked library file and its source's identity when it was cloned.
/// The numbers are the kernel's; the columns hold their bits (`bigint`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflinkedSource {
    /// The library file's absolute path.
    pub library_path: String,
    pub source_dev: u64,
    pub source_ino: u64,
    /// Bytes.
    pub source_size: u64,
    /// The reflink's own device and inode: a rename or a move within its
    /// filesystem keeps them, so the row follows the file.
    pub library_dev: u64,
    pub library_ino: u64,
}

/// Records `source` for its library path, replacing what was recorded
/// there (a file placed again at the same path).
///
/// # Errors
/// The database's.
pub async fn record_reflinked_source(
    executor: impl PgExecutor<'_>,
    source: &ReflinkedSource,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO reflinked_sources
             (library_path, source_dev, source_ino, source_size, library_dev, library_ino)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (library_path) DO UPDATE
         SET source_dev = EXCLUDED.source_dev, source_ino = EXCLUDED.source_ino,
             source_size = EXCLUDED.source_size, library_dev = EXCLUDED.library_dev,
             library_ino = EXCLUDED.library_ino, recorded_at = now()",
        source.library_path,
        source.source_dev.cast_signed(),
        source.source_ino.cast_signed(),
        // A file's size is never past `i64::MAX`.
        i64::try_from(source.source_size).unwrap_or(i64::MAX),
        source.library_dev.cast_signed(),
        source.library_ino.cast_signed(),
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// Forgets what was recorded for `paths`: their files are gone, or are no
/// reflinks any more. Returns how many rows went.
///
/// # Errors
/// The database's.
pub async fn forget_reflinked_sources(
    executor: impl PgExecutor<'_>,
    paths: &[String],
) -> Result<u64, sqlx::Error> {
    if paths.is_empty() {
        return Ok(0);
    }
    Ok(sqlx::query!(
        "DELETE FROM reflinked_sources WHERE library_path = ANY($1)",
        paths
    )
    .execute(executor)
    .await?
    .rows_affected())
}

/// Every recorded reflink, by library path.
///
/// # Errors
/// The database's.
pub async fn reflinked_sources(pool: &PgPool) -> Result<Vec<ReflinkedSource>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT library_path, source_dev, source_ino, source_size, library_dev, library_ino
         FROM reflinked_sources ORDER BY library_path"
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| ReflinkedSource {
            library_path: row.library_path,
            source_dev: row.source_dev.cast_unsigned(),
            source_ino: row.source_ino.cast_unsigned(),
            source_size: u64::try_from(row.source_size).unwrap_or_default(),
            library_dev: row.library_dev.cast_unsigned(),
            library_ino: row.library_ino.cast_unsigned(),
        })
        .collect())
}

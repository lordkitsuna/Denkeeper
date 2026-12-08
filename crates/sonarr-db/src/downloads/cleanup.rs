//! What the download folder cleanup (D15) reads: each tracked download's
//! import outcome, and where the library's files are.

use sqlx::PgPool;

/// A tracked download the client still lists, and what became of its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOutcome {
    pub download_id: String,
    /// `tracked_downloads.state`.
    pub state: String,
    /// Its series is still in the library (deleting a series clears it).
    pub has_series: bool,
    /// Files imported from it.
    pub imported: i64,
    /// Of those, files whose episode file is still in the library (an
    /// upgrade or a deleted series clears the link).
    pub in_library: i64,
}

/// The outcome of every download of `client_id` the client still lists.
pub async fn download_outcomes(
    pool: &PgPool,
    client_id: i32,
) -> Result<Vec<DownloadOutcome>, sqlx::Error> {
    sqlx::query_as!(
        DownloadOutcome,
        r#"
        SELECT t.download_id, t.state,
               t.series_id IS NOT NULL AS "has_series!",
               count(*) FILTER (WHERE f.state = 'imported') AS "imported!",
               count(*) FILTER (WHERE f.state = 'imported' AND f.episode_file_id IS NOT NULL)
                   AS "in_library!"
        FROM tracked_downloads t
        LEFT JOIN download_files f ON f.tracked_download_id = t.id
        WHERE t.download_client_id = $1 AND t.gone_at IS NULL
        GROUP BY t.id
        "#,
        client_id,
    )
    .fetch_all(pool)
    .await
}

/// Every episode file's full path (series folder and relative path), for
/// telling which downloaded files are hardlinked into the library.
pub async fn library_file_paths(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT rtrim(s.path, '/') || '/' || f.relative_path AS "path!"
        FROM episode_files f JOIN series s ON s.id = f.series_id
        "#
    )
    .fetch_all(pool)
    .await
}

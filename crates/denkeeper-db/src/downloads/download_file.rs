//! The files of a tracked download and what became of each (D8, D28).

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadFile {
    pub tracked_download_id: i32,
    /// Relative to the download's output path; '' for a single file.
    pub relative_path: String,
    pub size: i64,
    pub modified: Option<DateTime<Utc>>,
    /// `imported`, `skipped` or `rejected`.
    pub state: String,
    pub episode_file_id: Option<i32>,
    /// The movie file it became (D142).
    pub movie_file_id: Option<i32>,
    /// The track file it became (D181).
    pub track_file_id: Option<i32>,
    /// The extra version's episode file it became (D186).
    pub episode_version_file_id: Option<i32>,
    /// The extra version's movie file it became (D186).
    pub movie_version_file_id: Option<i32>,
    pub reasons: Vec<String>,
}

pub async fn download_files(
    pool: &PgPool,
    tracked_download_id: i32,
) -> Result<Vec<DownloadFile>, sqlx::Error> {
    sqlx::query_as!(
        DownloadFile,
        r#"
        SELECT tracked_download_id, relative_path, size, modified, state, episode_file_id,
               movie_file_id, track_file_id, episode_version_file_id, movie_version_file_id,
               reasons
        FROM download_files WHERE tracked_download_id = $1 ORDER BY relative_path
        "#,
        tracked_download_id
    )
    .fetch_all(pool)
    .await
}

/// Records a file's outcome (in the caller's transaction); one recorded
/// anew is no longer one a music library reset unlinked.
pub async fn set_download_file(
    connection: &mut PgConnection,
    file: &DownloadFile,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        INSERT INTO download_files (tracked_download_id, relative_path, size, modified, state,
                                    episode_file_id, movie_file_id, track_file_id,
                                    episode_version_file_id, movie_version_file_id, reasons)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        ON CONFLICT (tracked_download_id, relative_path) DO UPDATE
        SET size = EXCLUDED.size, modified = EXCLUDED.modified, state = EXCLUDED.state,
            episode_file_id = EXCLUDED.episode_file_id, movie_file_id = EXCLUDED.movie_file_id,
            track_file_id = EXCLUDED.track_file_id,
            episode_version_file_id = EXCLUDED.episode_version_file_id,
            movie_version_file_id = EXCLUDED.movie_version_file_id, reasons = EXCLUDED.reasons,
            unlinked_by_reset = false, updated_at = now()
        "#,
        file.tracked_download_id,
        file.relative_path,
        file.size,
        file.modified,
        file.state,
        file.episode_file_id,
        file.movie_file_id,
        file.track_file_id,
        file.episode_version_file_id,
        file.movie_version_file_id,
        &file.reasons,
    )
    .execute(connection)
    .await?;
    Ok(())
}

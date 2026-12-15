//! [`ExtraFile`] rows: subtitles and other files kept beside an episode
//! file, and metadata files (upstream's `ExtraFile` tables; D69).

use sqlx::{PgExecutor, PgPool};

/// One extra file; `relative_path` is under the series folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraFile {
    pub id: i32,
    pub series_id: i32,
    pub episode_file_id: Option<i32>,
    pub season_number: Option<i32>,
    /// `subtitle`, `other` or `metadata`.
    pub kind: String,
    pub relative_path: String,
    pub extension: String,
    pub language_id: Option<i32>,
    pub language_tags: Vec<String>,
    pub title: Option<String>,
    pub copy: i32,
    pub consumer: Option<String>,
    pub metadata_type: Option<String>,
    pub hash: Option<String>,
}

/// A row to add, or to replace the one at the same path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewExtraFile {
    pub series_id: i32,
    pub episode_file_id: Option<i32>,
    pub season_number: Option<i32>,
    pub kind: String,
    pub relative_path: String,
    pub extension: String,
    pub language_id: Option<i32>,
    pub language_tags: Vec<String>,
    pub title: Option<String>,
    pub copy: i32,
    pub consumer: Option<String>,
    pub metadata_type: Option<String>,
    pub hash: Option<String>,
}

/// Adds the row, or replaces the one already at its path (upstream's
/// `Upsert`). Its id.
///
/// # Errors
/// The database's, or an episode file that isn't the series'.
pub async fn upsert_extra_file(
    executor: impl PgExecutor<'_>,
    file: &NewExtraFile,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO extra_files (series_id, episode_file_id, season_number, kind, relative_path,
                                 extension, language_id, language_tags, title, copy, consumer,
                                 metadata_type, hash)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
        ON CONFLICT (series_id, relative_path) DO UPDATE
        SET episode_file_id = excluded.episode_file_id,
            season_number = excluded.season_number,
            kind = excluded.kind,
            extension = excluded.extension,
            language_id = excluded.language_id,
            language_tags = excluded.language_tags,
            title = excluded.title,
            copy = excluded.copy,
            consumer = excluded.consumer,
            metadata_type = excluded.metadata_type,
            hash = excluded.hash,
            last_updated = now()
        RETURNING id
        "#,
        file.series_id,
        file.episode_file_id,
        file.season_number,
        file.kind,
        file.relative_path,
        file.extension,
        file.language_id,
        &file.language_tags,
        file.title,
        file.copy,
        file.consumer,
        file.metadata_type,
        file.hash,
    )
    .fetch_one(executor)
    .await
}

/// The series' extra files, by path.
///
/// # Errors
/// The database's.
pub async fn series_extra_files(
    pool: &PgPool,
    series_id: i32,
) -> Result<Vec<ExtraFile>, sqlx::Error> {
    sqlx::query_as!(
        ExtraFile,
        r#"
        SELECT id, series_id, episode_file_id, season_number, kind, relative_path, extension,
               language_id, language_tags, title, copy, consumer, metadata_type, hash
        FROM extra_files
        WHERE series_id = $1
        ORDER BY relative_path
        "#,
        series_id
    )
    .fetch_all(pool)
    .await
}

/// The extra files of these episode files.
///
/// # Errors
/// The database's.
pub async fn episode_files_extras(
    pool: &PgPool,
    episode_file_ids: &[i32],
) -> Result<Vec<ExtraFile>, sqlx::Error> {
    sqlx::query_as!(
        ExtraFile,
        r#"
        SELECT id, series_id, episode_file_id, season_number, kind, relative_path, extension,
               language_id, language_tags, title, copy, consumer, metadata_type, hash
        FROM extra_files
        WHERE episode_file_id = ANY($1)
        ORDER BY relative_path
        "#,
        episode_file_ids
    )
    .fetch_all(pool)
    .await
}

/// A moved extra file's new path and copy number.
///
/// # Errors
/// The database's (another row at that path, too).
pub async fn move_extra_file(
    executor: impl PgExecutor<'_>,
    id: i32,
    relative_path: &str,
    copy: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE extra_files SET relative_path = $2, copy = $3, last_updated = now() WHERE id = $1",
        id,
        relative_path,
        copy
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// Forgets extra files (their files are gone or going).
///
/// # Errors
/// The database's.
pub async fn delete_extra_files(
    executor: impl PgExecutor<'_>,
    ids: &[i32],
) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM extra_files WHERE id = ANY($1)", ids)
        .execute(executor)
        .await?;
    Ok(())
}

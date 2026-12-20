//! A movie's extra files (`movie_extra_files`; D146): subtitles, other
//! files and the metadata consumers' files, as the shows' extra files
//! (D69).

use sqlx::{PgExecutor, PgPool};

/// A row of `movie_extra_files`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieExtraFile {
    pub id: i32,
    pub movie_id: i32,
    pub movie_file_id: Option<i32>,
    /// `subtitle`, `other` or `metadata`.
    pub kind: String,
    /// Relative to the movie's folder.
    pub relative_path: String,
    pub extension: String,
    /// Radarr's language id.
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
pub struct NewMovieExtraFile {
    pub movie_id: i32,
    pub movie_file_id: Option<i32>,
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

/// Adds the row, or replaces the one already at its path (Radarr's
/// `Upsert`). Its id.
///
/// # Errors
/// The database's, or a movie file that isn't the movie's.
pub async fn upsert_movie_extra_file(
    executor: impl PgExecutor<'_>,
    file: &NewMovieExtraFile,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO movie_extra_files (movie_id, movie_file_id, kind, relative_path, extension,
                                       language_id, language_tags, title, copy, consumer,
                                       metadata_type, hash)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
        ON CONFLICT (movie_id, relative_path) DO UPDATE
        SET movie_file_id = excluded.movie_file_id,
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
        file.movie_id,
        file.movie_file_id,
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

/// The movie's extra files, by path.
///
/// # Errors
/// The database's.
pub async fn movie_extra_files(
    pool: &PgPool,
    movie_id: i32,
) -> Result<Vec<MovieExtraFile>, sqlx::Error> {
    sqlx::query_as!(
        MovieExtraFile,
        r#"
        SELECT id, movie_id, movie_file_id, kind, relative_path, extension, language_id,
               language_tags, title, copy, consumer, metadata_type, hash
        FROM movie_extra_files
        WHERE movie_id = $1
        ORDER BY relative_path
        "#,
        movie_id
    )
    .fetch_all(pool)
    .await
}

/// The extra files of these movie files.
///
/// # Errors
/// The database's.
pub async fn movie_files_extras(
    pool: &PgPool,
    movie_file_ids: &[i32],
) -> Result<Vec<MovieExtraFile>, sqlx::Error> {
    sqlx::query_as!(
        MovieExtraFile,
        r#"
        SELECT id, movie_id, movie_file_id, kind, relative_path, extension, language_id,
               language_tags, title, copy, consumer, metadata_type, hash
        FROM movie_extra_files
        WHERE movie_file_id = ANY($1)
        ORDER BY relative_path
        "#,
        movie_file_ids
    )
    .fetch_all(pool)
    .await
}

/// A moved extra file's new path and copy number.
///
/// # Errors
/// The database's (another row at that path, too).
pub async fn move_movie_extra_file(
    executor: impl PgExecutor<'_>,
    id: i32,
    relative_path: &str,
    copy: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE movie_extra_files SET relative_path = $2, copy = $3, last_updated = now()
        WHERE id = $1
        "#,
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
pub async fn delete_movie_extra_files(
    executor: impl PgExecutor<'_>,
    ids: &[i32],
) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM movie_extra_files WHERE id = ANY($1)", ids)
        .execute(executor)
        .await?;
    Ok(())
}

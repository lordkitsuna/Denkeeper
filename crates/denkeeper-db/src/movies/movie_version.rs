//! A movie's extra versions and their files (D186): each with its own
//! name and quality profile; the main version is the movie and
//! `movie_files`, which these never touch.

use chrono::{DateTime, Utc};
use sqlx::PgExecutor;

use super::MovieFileRow;

/// A stored extra version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieVersionRow {
    pub id: i32,
    pub movie_id: i32,
    /// What its file names end with: ` - {name}`.
    pub name: String,
    pub quality_profile_id: i32,
    pub monitored: bool,
    pub added: DateTime<Utc>,
}

/// A version's file: `version_id` and the file in `movie_files`' shape.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieVersionFile {
    pub version_id: i32,
    pub file: MovieFileRow,
}

/// Why a version wasn't saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveMovieVersionError {
    /// Another version of the movie has the name, ignoring case.
    #[error("The movie already has a version named so.")]
    NameTaken,
    /// The name breaks the table's rule (D186).
    #[error(
        "A version's name is 1 to 32 letters, digits, spaces and + - . _ ( ), not starting or ending with a space."
    )]
    BadName,
    /// The movie, version or profile is gone.
    #[error("Not found.")]
    Missing,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

fn save_error(error: sqlx::Error) -> SaveMovieVersionError {
    match &error {
        sqlx::Error::Database(database) if database.is_unique_violation() => {
            SaveMovieVersionError::NameTaken
        }
        sqlx::Error::Database(database) if database.is_check_violation() => {
            SaveMovieVersionError::BadName
        }
        sqlx::Error::Database(database) if database.is_foreign_key_violation() => {
            SaveMovieVersionError::Missing
        }
        _ => SaveMovieVersionError::Database(error),
    }
}

/// The versions of `movie_ids` (every movie's for `None`), by movie and
/// name.
pub async fn movie_versions(
    executor: impl PgExecutor<'_>,
    movie_ids: Option<&[i32]>,
) -> Result<Vec<MovieVersionRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieVersionRow,
        r#"
        SELECT id, movie_id, name, quality_profile_id, monitored, added
        FROM movie_versions
        WHERE $1::integer[] IS NULL OR movie_id = ANY($1)
        ORDER BY movie_id, lower(name)
        "#,
        movie_ids,
    )
    .fetch_all(executor)
    .await
}

/// Adds a version; returns its id.
///
/// # Errors
/// [`SaveMovieVersionError`]: a taken or bad name, a missing movie or
/// profile.
pub async fn add_movie_version(
    executor: impl PgExecutor<'_>,
    movie_id: i32,
    name: &str,
    quality_profile_id: i32,
    monitored: bool,
) -> Result<i32, SaveMovieVersionError> {
    sqlx::query_scalar!(
        "INSERT INTO movie_versions (movie_id, name, quality_profile_id, monitored)
         VALUES ($1, $2, $3, $4) RETURNING id",
        movie_id,
        name,
        quality_profile_id,
        monitored,
    )
    .fetch_one(executor)
    .await
    .map_err(save_error)
}

/// Changes a version of `movie_id`.
///
/// # Errors
/// As [`add_movie_version`]; `Missing` when the movie has no such
/// version.
pub async fn update_movie_version(
    executor: impl PgExecutor<'_>,
    movie_id: i32,
    id: i32,
    name: &str,
    quality_profile_id: i32,
    monitored: bool,
) -> Result<(), SaveMovieVersionError> {
    let done = sqlx::query!(
        "UPDATE movie_versions SET name = $3, quality_profile_id = $4, monitored = $5
         WHERE id = $2 AND movie_id = $1",
        movie_id,
        id,
        name,
        quality_profile_id,
        monitored,
    )
    .execute(executor)
    .await
    .map_err(save_error)?;
    if done.rows_affected() == 0 {
        return Err(SaveMovieVersionError::Missing);
    }
    Ok(())
}

/// Deletes a version of `movie_id` with its file's record; false when
/// there was none.
pub async fn delete_movie_version(
    executor: impl PgExecutor<'_>,
    movie_id: i32,
    id: i32,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "DELETE FROM movie_versions WHERE id = $2 AND movie_id = $1",
        movie_id,
        id,
    )
    .execute(executor)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The version files of `movie_ids`, ordered by id.
pub async fn movie_version_files(
    executor: impl PgExecutor<'_>,
    movie_ids: &[i32],
) -> Result<Vec<MovieVersionFile>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT id, version_id, movie_id, relative_path, size, date_added, scene_name,
               release_group, edition, original_file_path, indexer_flags, quality_id,
               revision_version, revision_real, revision_is_repack, languages, media_info
        FROM movie_version_files
        WHERE movie_id = ANY($1)
        ORDER BY id
        "#,
        movie_ids,
    )
    .fetch_all(executor)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| MovieVersionFile {
            version_id: row.version_id,
            file: MovieFileRow {
                id: row.id,
                movie_id: row.movie_id,
                relative_path: row.relative_path,
                size: row.size,
                date_added: row.date_added,
                scene_name: row.scene_name,
                release_group: row.release_group,
                edition: row.edition,
                original_file_path: row.original_file_path,
                indexer_flags: row.indexer_flags,
                quality_id: row.quality_id,
                revision_version: row.revision_version,
                revision_real: row.revision_real,
                revision_is_repack: row.revision_is_repack,
                languages: row.languages,
                media_info: row.media_info,
            },
        })
        .collect())
}

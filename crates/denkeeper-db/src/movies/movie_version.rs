//! A movie's extra versions and their files (D186): each with its own
//! name and quality profile; the main version is the movie and
//! `movie_files`, which these never touch.

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgExecutor, PgPool};

use super::{MovieFileRow, MovieHistoryEvent, MovieHistoryRow, NewMovieFile};
use crate::constraint;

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
    if constraint::violates(&error, constraint::MOVIE_VERSION_NAME) {
        return SaveMovieVersionError::NameTaken;
    }
    // The name's is the table's only check; each foreign key names a row
    // that is gone.
    match &error {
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

/// What [`delete_movie_version`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MovieVersionDeletion {
    Deleted,
    /// The movie has no such version.
    NotFound,
    /// A download of the version is still in the queue: nothing deleted
    /// (D186), since the download would lose where it goes.
    InQueue,
}

/// Deletes a version of `movie_id` with its file's record and its
/// history, which would otherwise read as the main version's. Its
/// tracked downloads stay, unlinked: deleted, the next poll would find a
/// finished one in the client again as a new download to import, and the
/// finished ones nothing judges or imports again. One still in the queue
/// refuses the deletion; they are counted once the version's row is
/// locked, so a grab can't link one to it in the meantime (D192: a grab
/// linking it waits for the lock, then finds the version gone).
pub async fn delete_movie_version(
    pool: &PgPool,
    movie_id: i32,
    id: i32,
) -> Result<MovieVersionDeletion, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let found = sqlx::query_scalar!(
        "SELECT id FROM movie_versions WHERE id = $2 AND movie_id = $1 FOR UPDATE",
        movie_id,
        id,
    )
    .fetch_optional(&mut *transaction)
    .await?;
    if found.is_none() {
        return Ok(MovieVersionDeletion::NotFound);
    }
    if version_downloads_in_queue(&mut *transaction, id).await? > 0 {
        return Ok(MovieVersionDeletion::InQueue);
    }
    sqlx::query!(
        "DELETE FROM movie_history
         WHERE id IN (SELECT history_id FROM movie_history_versions WHERE version_id = $1)",
        id,
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!("DELETE FROM movie_versions WHERE id = $1", id)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(MovieVersionDeletion::Deleted)
}

/// The version files of `movie_ids`, ordered by id.
pub async fn movie_version_files(
    executor: impl PgExecutor<'_>,
    movie_ids: &[i32],
) -> Result<Vec<MovieVersionFile>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT id, version_id, movie_id, relative_path, size, date_added, scene_name,
               release_group, edition, original_file_path, indexer_flags, indexer, quality_id,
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
                indexer: row.indexer,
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

/// A version of `movie_id`.
pub async fn movie_version(
    executor: impl PgExecutor<'_>,
    movie_id: i32,
    id: i32,
) -> Result<Option<MovieVersionRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieVersionRow,
        "SELECT id, movie_id, name, quality_profile_id, monitored, added
         FROM movie_versions WHERE id = $2 AND movie_id = $1",
        movie_id,
        id,
    )
    .fetch_optional(executor)
    .await
}

/// Records which version a tracked download is for; `None` makes it the
/// main version's.
pub async fn link_download_version(
    connection: &mut PgConnection,
    tracked_download_id: i32,
    version_id: Option<i32>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM tracked_download_versions WHERE tracked_download_id = $1",
        tracked_download_id
    )
    .execute(&mut *connection)
    .await?;
    if let Some(version_id) = version_id {
        sqlx::query!(
            "INSERT INTO tracked_download_versions (tracked_download_id, version_id)
             VALUES ($1, $2)",
            tracked_download_id,
            version_id,
        )
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

/// Records that a history row is a version's.
pub async fn link_history_version(
    executor: impl PgExecutor<'_>,
    history_id: i32,
    version_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO movie_history_versions (history_id, version_id) VALUES ($1, $2)",
        history_id,
        version_id,
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// The versions of the tracked downloads among `tracked_download_ids`
/// that are a version's: (tracked download id, version id).
pub async fn download_versions(
    executor: impl PgExecutor<'_>,
    tracked_download_ids: &[i32],
) -> Result<Vec<(i32, i32)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT tracked_download_id, version_id FROM tracked_download_versions
         WHERE tracked_download_id = ANY($1)",
        tracked_download_ids,
    )
    .fetch_all(executor)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.tracked_download_id, row.version_id))
        .collect())
}

/// How many of a version's downloads are still in the queue.
pub async fn version_downloads_in_queue(
    executor: impl PgExecutor<'_>,
    version_id: i32,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!"
        FROM tracked_download_versions v JOIN tracked_downloads d ON d.id = v.tracked_download_id
        WHERE v.version_id = $1 AND d.gone_at IS NULL
          AND d.state NOT IN ('imported', 'failed', 'ignored')
        "#,
        version_id,
    )
    .fetch_one(executor)
    .await
}

/// A download of a movie the clients still list (not gone), with the
/// version it is for: what a grab for one version checks against the
/// others' (D192).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedMovieDownload {
    pub download_client_id: i32,
    pub download_id: String,
    /// The client's title.
    pub title: String,
    /// The release title it was grabbed as.
    pub matched_title: Option<String>,
    /// `None` for the main version's.
    pub version_id: Option<i32>,
}

/// `movie_id`'s downloads the clients still list, in any state.
pub async fn movie_tracked_downloads(
    executor: impl PgExecutor<'_>,
    movie_id: i32,
) -> Result<Vec<TrackedMovieDownload>, sqlx::Error> {
    sqlx::query_as!(
        TrackedMovieDownload,
        r#"
        SELECT d.download_client_id, d.download_id, d.title, d.matched_title,
               v.version_id AS "version_id?"
        FROM tracked_downloads d
        LEFT JOIN tracked_download_versions v ON v.tracked_download_id = d.id
        WHERE d.movie_id = $1 AND d.gone_at IS NULL
        ORDER BY d.id
        "#,
        movie_id,
    )
    .fetch_all(executor)
    .await
}

/// Which version a tracked download is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadOwner {
    Main,
    Version(i32),
}

/// Whose `movie_id`'s download `download_id` of the client is, when the
/// client still lists it; its row locked until the transaction ends, so
/// a grab recording the same download for another version waits (D192).
pub async fn tracked_download_owner(
    connection: &mut PgConnection,
    movie_id: i32,
    download_client_id: i32,
    download_id: &str,
) -> Result<Option<DownloadOwner>, sqlx::Error> {
    let row = sqlx::query!(
        r#"
        SELECT v.version_id AS "version_id?"
        FROM tracked_downloads d
        LEFT JOIN tracked_download_versions v ON v.tracked_download_id = d.id
        WHERE d.download_client_id = $1 AND d.download_id = $2 AND d.movie_id = $3
          AND d.gone_at IS NULL
        FOR UPDATE OF d
        "#,
        download_client_id,
        download_id,
        movie_id,
    )
    .fetch_optional(connection)
    .await?;
    Ok(row.map(|row| {
        row.version_id
            .map_or(DownloadOwner::Main, DownloadOwner::Version)
    }))
}

/// A version's history, newest first: the version's rows of
/// [`super::movie_history_of`].
pub async fn movie_version_history(
    executor: impl PgExecutor<'_>,
    version_id: i32,
) -> Result<Vec<MovieHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieHistoryRow,
        r#"
        SELECT h.id, h.movie_id, h.event_type AS "event_type!: MovieHistoryEvent", h.date, h.quality_id,
               h.revision_version, h.revision_real, h.revision_is_repack, h.source_title,
               h.download_id, h.languages, h.data
        FROM movie_history h JOIN movie_history_versions v ON v.history_id = h.id
        WHERE v.version_id = $1
        ORDER BY h.date DESC, h.id DESC
        "#,
        version_id,
    )
    .fetch_all(executor)
    .await
}

/// Stores `file` as version `version_id`'s, replacing the record of any
/// file it had; returns the new id. `file.movie_id` is the version's
/// movie.
pub async fn insert_movie_version_file(
    connection: &mut PgConnection,
    version_id: i32,
    file: &NewMovieFile,
) -> Result<i32, sqlx::Error> {
    sqlx::query!(
        "DELETE FROM movie_version_files WHERE version_id = $1",
        version_id
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query_scalar!(
        r#"
        INSERT INTO movie_version_files (version_id, movie_id, relative_path, size, scene_name,
                                         release_group, edition, original_file_path,
                                         indexer_flags, quality_id, revision_version,
                                         revision_real, revision_is_repack, languages, indexer)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
        RETURNING id
        "#,
        version_id,
        file.movie_id,
        file.relative_path,
        file.size,
        file.scene_name,
        file.release_group,
        file.edition,
        file.original_file_path,
        file.indexer_flags,
        file.quality_id,
        file.revision_version,
        file.revision_real,
        file.revision_is_repack,
        &file.languages,
        file.indexer,
    )
    .fetch_one(connection)
    .await
}

/// Deletes version files' records; returns how many there were.
pub async fn delete_movie_version_files(
    executor: impl PgExecutor<'_>,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM movie_version_files WHERE id = ANY($1)", ids)
        .execute(executor)
        .await?;
    Ok(deleted.rows_affected())
}

/// A version file's new place, relative to the movie's folder.
pub async fn set_movie_version_file_path(
    executor: impl PgExecutor<'_>,
    id: i32,
    relative_path: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE movie_version_files SET relative_path = $2 WHERE id = $1",
        id,
        relative_path
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// A version file's size in bytes, as found on disk.
pub async fn set_movie_version_file_size(
    executor: impl PgExecutor<'_>,
    id: i32,
    size: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE movie_version_files SET size = $2 WHERE id = $1",
        id,
        size
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// The versions of the history rows among `history_ids` that are a
/// version's: (history id, version id).
pub async fn history_versions(
    executor: impl PgExecutor<'_>,
    history_ids: &[i32],
) -> Result<Vec<(i32, i32)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT history_id, version_id FROM movie_history_versions
         WHERE history_id = ANY($1)",
        history_ids,
    )
    .fetch_all(executor)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.history_id, row.version_id))
        .collect())
}

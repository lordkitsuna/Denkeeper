//! A series' extra versions and their episode files (D186, 20e): each
//! with its own name and quality profile; the main version is the series
//! and `episode_files`, which these never touch.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, PgExecutor, PgPool};

use super::{Coverage, ImportedFile};
use crate::constraint;

/// A stored extra version of a series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesVersionRow {
    pub id: i32,
    pub series_id: i32,
    /// What its file names end with: ` - {name}`.
    pub name: String,
    pub quality_profile_id: i32,
    pub monitored: bool,
    pub added: DateTime<Utc>,
}

/// A version's episode file with the episodes it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeVersionFile {
    pub id: i32,
    pub version_id: i32,
    pub series_id: i32,
    /// Relative to the series folder.
    pub relative_path: String,
    /// Bytes.
    pub size: i64,
    pub release_group: Option<String>,
    pub scene_name: Option<String>,
    pub original_file_path: Option<String>,
    pub indexer_flags: i32,
    /// The indexer it was grabbed from, when known (D191).
    pub indexer: Option<String>,
    /// API v5 `QualityModel` and `Language` list, as `episode_files`.
    pub quality: Value,
    pub languages: Value,
    pub date_added: DateTime<Utc>,
    pub episode_ids: Vec<i32>,
}

/// Why a series version wasn't saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveSeriesVersionError {
    /// Another version of the series has the name, ignoring case.
    #[error("The series already has a version named so.")]
    NameTaken,
    /// The name breaks the table's rule (D186).
    #[error(
        "A version's name is 1 to 32 letters, digits, spaces and + - . _ ( ), not starting or ending with a space."
    )]
    BadName,
    /// The series, version or profile is gone.
    #[error("Not found.")]
    Missing,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

fn save_error(error: sqlx::Error) -> SaveSeriesVersionError {
    if constraint::violates(&error, constraint::SERIES_VERSION_NAME) {
        return SaveSeriesVersionError::NameTaken;
    }
    // The name's is the table's only check; each foreign key names a row
    // that is gone.
    match &error {
        sqlx::Error::Database(database) if database.is_check_violation() => {
            SaveSeriesVersionError::BadName
        }
        sqlx::Error::Database(database) if database.is_foreign_key_violation() => {
            SaveSeriesVersionError::Missing
        }
        _ => SaveSeriesVersionError::Database(error),
    }
}

/// The versions of `series_ids` (every series' for `None`), by series and
/// name.
pub async fn series_versions(
    executor: impl PgExecutor<'_>,
    series_ids: Option<&[i32]>,
) -> Result<Vec<SeriesVersionRow>, sqlx::Error> {
    sqlx::query_as!(
        SeriesVersionRow,
        r#"
        SELECT id, series_id, name, quality_profile_id, monitored, added
        FROM series_versions
        WHERE $1::integer[] IS NULL OR series_id = ANY($1)
        ORDER BY series_id, lower(name)
        "#,
        series_ids,
    )
    .fetch_all(executor)
    .await
}

/// One version of `series_id`.
pub async fn series_version(
    executor: impl PgExecutor<'_>,
    series_id: i32,
    id: i32,
) -> Result<Option<SeriesVersionRow>, sqlx::Error> {
    sqlx::query_as!(
        SeriesVersionRow,
        "SELECT id, series_id, name, quality_profile_id, monitored, added
         FROM series_versions WHERE id = $2 AND series_id = $1",
        series_id,
        id,
    )
    .fetch_optional(executor)
    .await
}

/// Adds a version; returns its id.
///
/// # Errors
/// [`SaveSeriesVersionError`]: a taken or bad name, a missing series or
/// profile.
pub async fn add_series_version(
    executor: impl PgExecutor<'_>,
    series_id: i32,
    name: &str,
    quality_profile_id: i32,
    monitored: bool,
) -> Result<i32, SaveSeriesVersionError> {
    sqlx::query_scalar!(
        "INSERT INTO series_versions (series_id, name, quality_profile_id, monitored)
         VALUES ($1, $2, $3, $4) RETURNING id",
        series_id,
        name,
        quality_profile_id,
        monitored,
    )
    .fetch_one(executor)
    .await
    .map_err(save_error)
}

/// Changes a version of `series_id`.
///
/// # Errors
/// As [`add_series_version`]; `Missing` when the series has no such
/// version.
pub async fn update_series_version(
    executor: impl PgExecutor<'_>,
    series_id: i32,
    id: i32,
    name: &str,
    quality_profile_id: i32,
    monitored: bool,
) -> Result<(), SaveSeriesVersionError> {
    let done = sqlx::query!(
        "UPDATE series_versions SET name = $3, quality_profile_id = $4, monitored = $5
         WHERE id = $2 AND series_id = $1",
        series_id,
        id,
        name,
        quality_profile_id,
        monitored,
    )
    .execute(executor)
    .await
    .map_err(save_error)?;
    if done.rows_affected() == 0 {
        return Err(SaveSeriesVersionError::Missing);
    }
    Ok(())
}

/// What [`delete_series_version`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesVersionDeletion {
    Deleted,
    /// The series has no such version.
    NotFound,
    /// Refused: some of its downloads are still in the queue.
    DownloadsInQueue,
}

/// Deletes a version of `series_id` with its files' records and its
/// history, recent and archived: either would otherwise read as the main
/// version's (an archived row keeps its id but loses its link; D192).
/// Its tracked downloads stay, unlinked, as a movie version's do. While
/// one is still in the queue the delete is refused, counted after the
/// version's row is locked: a grab linking a download holds a key share
/// on it, so one in flight is waited for and then counted (D192).
pub async fn delete_series_version(
    pool: &PgPool,
    series_id: i32,
    id: i32,
) -> Result<SeriesVersionDeletion, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let found = sqlx::query_scalar!(
        "SELECT id FROM series_versions WHERE id = $2 AND series_id = $1 FOR UPDATE",
        series_id,
        id,
    )
    .fetch_optional(&mut *transaction)
    .await?;
    if found.is_none() {
        return Ok(SeriesVersionDeletion::NotFound);
    }
    if series_version_downloads_in_queue(&mut *transaction, id).await? > 0 {
        return Ok(SeriesVersionDeletion::DownloadsInQueue);
    }
    // Recent rows are deleted first: an archive move holding some is waited
    // for, so the archive is then read with what it moved, and the series'
    // archive lock comes after the row locks, as in the move (migration
    // 136). Archived rows are taken out of their packed chunks (migration
    // 128); the links then go with the version.
    sqlx::query!(
        "DELETE FROM history
         WHERE id IN (SELECT history_id FROM history_series_versions WHERE version_id = $1)",
        id,
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query_scalar!(
        r#"
        SELECT history_archive_forget(
                   $1, ARRAY(SELECT history_id FROM history_series_versions WHERE version_id = $2))
               AS "forgotten!"
        "#,
        series_id,
        id,
    )
    .fetch_one(&mut *transaction)
    .await?;
    sqlx::query!("DELETE FROM series_versions WHERE id = $1", id)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(SeriesVersionDeletion::Deleted)
}

/// The version files of `series_id` (of one version with `version_id`),
/// by relative path.
pub async fn episode_version_files(
    executor: impl PgExecutor<'_>,
    series_id: i32,
    version_id: Option<i32>,
) -> Result<Vec<EpisodeVersionFile>, sqlx::Error> {
    sqlx::query_as!(
        EpisodeVersionFile,
        r#"
        SELECT f.id, f.version_id, f.series_id, f.relative_path, f.size, f.release_group,
               f.scene_name, f.original_file_path, f.indexer_flags, f.indexer, f.quality,
               f.languages, f.date_added,
               COALESCE(array_agg(DISTINCT c.episode_id) FILTER (WHERE c.episode_id IS NOT NULL),
                        '{}') AS "episode_ids!"
        FROM episode_version_files f
        LEFT JOIN episode_version_file_coverage c ON c.file_id = f.id
        WHERE f.series_id = $1 AND ($2::integer IS NULL OR f.version_id = $2)
        GROUP BY f.id
        ORDER BY f.relative_path
        "#,
        series_id,
        version_id,
    )
    .fetch_all(executor)
    .await
}

/// Adds a version's file and its coverage in the caller's transaction,
/// after deleting `replaced` (the version's files; their coverage goes
/// with them). Returns the new file's id.
pub async fn replace_episode_version_files(
    connection: &mut PgConnection,
    version_id: i32,
    replaced: &[i32],
    new: &ImportedFile,
) -> Result<i32, sqlx::Error> {
    sqlx::query!(
        "DELETE FROM episode_version_files WHERE version_id = $1 AND id = ANY($2)",
        version_id,
        replaced,
    )
    .execute(&mut *connection)
    .await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO episode_version_files (version_id, series_id, relative_path, size,
                                           scene_name, release_group, original_file_path,
                                           release_type, indexer_flags, quality, languages,
                                           indexer, media_info)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
        RETURNING id
        "#,
        version_id,
        new.series_id,
        new.relative_path,
        new.size,
        new.scene_name,
        new.release_group,
        new.original_file_path,
        new.release_type,
        new.indexer_flags,
        new.quality,
        new.languages,
        new.indexer,
        new.media_info,
    )
    .fetch_one(&mut *connection)
    .await?;
    let episodes: Vec<i32> = new.coverage.iter().map(|held| held.episode_id).collect();
    let parts: Vec<i16> = new
        .coverage
        .iter()
        .map(|held: &Coverage| held.part)
        .collect();
    sqlx::query!(
        r#"
        INSERT INTO episode_version_file_coverage (file_id, version_id, episode_id, series_id, part)
        SELECT $1, $2, episode, $3, part FROM unnest($4::int4[], $5::int2[]) AS held(episode, part)
        "#,
        id,
        version_id,
        new.series_id,
        &episodes,
        &parts,
    )
    .execute(&mut *connection)
    .await?;
    Ok(id)
}

/// Deletes version files' rows (not the files on disk); returns how many.
pub async fn delete_episode_version_files(
    executor: impl PgExecutor<'_>,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM episode_version_files WHERE id = ANY($1)", ids)
            .execute(executor)
            .await?
            .rows_affected(),
    )
}

/// A renamed version file's new path, relative to the series folder.
/// False when the file is gone.
pub async fn set_episode_version_file_path(
    executor: impl PgExecutor<'_>,
    file_id: i32,
    relative_path: &str,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE episode_version_files SET relative_path = $2 WHERE id = $1",
        file_id,
        relative_path
    )
    .execute(executor)
    .await?
    .rows_affected()
        > 0)
}

/// Records which version a tracked series download is for; `None` makes
/// it the main version's.
pub async fn link_series_download_version(
    connection: &mut PgConnection,
    tracked_download_id: i32,
    version_id: Option<i32>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM tracked_download_series_versions WHERE tracked_download_id = $1",
        tracked_download_id
    )
    .execute(&mut *connection)
    .await?;
    if let Some(version_id) = version_id {
        sqlx::query!(
            "INSERT INTO tracked_download_series_versions (tracked_download_id, version_id)
             VALUES ($1, $2)",
            tracked_download_id,
            version_id,
        )
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

/// Records that history rows are a version's.
pub async fn link_series_history_version(
    executor: impl PgExecutor<'_>,
    history_ids: &[i32],
    version_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO history_series_versions (history_id, version_id)
         SELECT id, $2 FROM unnest($1::int4[]) AS ids(id)
         ON CONFLICT (history_id) DO UPDATE SET version_id = EXCLUDED.version_id",
        history_ids,
        version_id,
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// A tracked download already recorded for a client's download id, as a
/// grab finds it when the client answers a second add of the same
/// release with the download it already has (D192).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordedSeriesDownload {
    pub tracked_download_id: i32,
    /// Still in the client (not gone): a grab of it doesn't restart it,
    /// so it stays whose it was.
    pub present: bool,
    /// The extra version it is for; `None` for the main version.
    pub version_id: Option<i32>,
}

/// The tracked download for `download_id` of a client, if any, locked
/// for the caller's transaction (a grab recording over it).
pub async fn recorded_series_download(
    connection: &mut PgConnection,
    download_client_id: i32,
    download_id: &str,
) -> Result<Option<RecordedSeriesDownload>, sqlx::Error> {
    let row = sqlx::query!(
        r#"
        SELECT d.id, d.gone_at IS NULL AS "present!", v.version_id AS "version_id?"
        FROM tracked_downloads d
        LEFT JOIN tracked_download_series_versions v ON v.tracked_download_id = d.id
        WHERE d.download_client_id = $1 AND d.download_id = $2
        FOR UPDATE OF d
        "#,
        download_client_id,
        download_id,
    )
    .fetch_optional(&mut *connection)
    .await?;
    Ok(row.map(|row| RecordedSeriesDownload {
        tracked_download_id: row.id,
        present: row.present,
        version_id: row.version_id,
    }))
}

/// One of a series' downloads, with the version it is for (D192).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedSeriesDownload {
    pub download_id: String,
    /// The client's title.
    pub title: String,
    /// The release title it was grabbed as.
    pub matched_title: Option<String>,
    /// `None` for the main version's.
    pub version_id: Option<i32>,
}

/// `series_id`'s downloads the clients still list, in any state (as
/// `movie_tracked_downloads` for a movie).
pub async fn series_tracked_downloads(
    executor: impl PgExecutor<'_>,
    series_id: i32,
) -> Result<Vec<TrackedSeriesDownload>, sqlx::Error> {
    sqlx::query_as!(
        TrackedSeriesDownload,
        r#"
        SELECT d.download_id, d.title, d.matched_title, v.version_id AS "version_id?"
        FROM tracked_downloads d
        LEFT JOIN tracked_download_series_versions v ON v.tracked_download_id = d.id
        WHERE d.series_id = $1 AND d.gone_at IS NULL
        ORDER BY d.id
        "#,
        series_id,
    )
    .fetch_all(executor)
    .await
}

/// The versions of the tracked downloads among `tracked_download_ids`
/// that are a version's: (tracked download id, version id).
pub async fn series_download_versions(
    executor: impl PgExecutor<'_>,
    tracked_download_ids: &[i32],
) -> Result<Vec<(i32, i32)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT tracked_download_id, version_id FROM tracked_download_series_versions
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

/// How many of a series version's downloads are still in the queue.
pub async fn series_version_downloads_in_queue(
    executor: impl PgExecutor<'_>,
    version_id: i32,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!"
        FROM tracked_download_series_versions v
        JOIN tracked_downloads d ON d.id = v.tracked_download_id
        WHERE v.version_id = $1 AND d.gone_at IS NULL
          AND d.state NOT IN ('imported', 'failed', 'ignored')
        "#,
        version_id,
    )
    .fetch_one(executor)
    .await
}

/// The versions of the history rows among `history_ids` that are a
/// version's: (history id, version id).
pub async fn series_history_versions(
    executor: impl PgExecutor<'_>,
    history_ids: &[i32],
) -> Result<Vec<(i32, i32)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT history_id, version_id FROM history_series_versions WHERE history_id = ANY($1)",
        history_ids,
    )
    .fetch_all(executor)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.history_id, row.version_id))
        .collect())
}

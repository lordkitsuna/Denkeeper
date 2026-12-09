//! Episode files and which episodes they hold.

use serde_json::Value;
use sqlx::PgConnection;

#[derive(Debug, Clone, PartialEq)]
pub struct NewEpisodeFile {
    pub series_id: i32,
    /// Relative to the series folder.
    pub relative_path: String,
    /// Bytes.
    pub size: i64,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    /// Sonarr's `QualityModel` as JSON until qualities get their own step.
    pub quality: Value,
}

/// One episode, or one piece of it, held by a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coverage {
    pub episode_id: i32,
    /// 0 for the whole episode; 1, 2, ... for a piece of a split episode.
    pub part: i16,
}

/// Adds a file and what it holds, all or nothing. Fails (and adds nothing) when
/// an episode part already has a file, when an episode would be held both whole
/// and in pieces, or when an episode belongs to another series. That last check
/// is deferred to commit (G2): inside a caller's transaction it fails at the
/// caller's commit, not here.
pub async fn insert_episode_file(
    connection: &mut PgConnection,
    new: &NewEpisodeFile,
    coverage: &[Coverage],
) -> Result<i32, sqlx::Error> {
    use sqlx::Connection;

    let mut transaction = connection.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO episode_files (series_id, relative_path, size, scene_name, release_group, quality)
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id
        "#,
        new.series_id,
        new.relative_path,
        new.size,
        new.scene_name,
        new.release_group,
        new.quality,
    )
    .fetch_one(&mut *transaction)
    .await?;
    for held in coverage {
        sqlx::query!(
            r#"
            INSERT INTO episode_file_coverage (episode_file_id, episode_id, series_id, part)
            VALUES ($1, $2, $3, $4)
            "#,
            id,
            held.episode_id,
            new.series_id,
            held.part,
        )
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;
    Ok(id)
}

/// What decisions read of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct FileQuality {
    pub id: i32,
    /// Sonarr's `QualityModel` JSON.
    pub quality: Value,
    pub release_group: Option<String>,
    pub scene_name: Option<String>,
    pub original_file_path: Option<String>,
    /// Relative to the series folder.
    pub relative_path: String,
    /// Bytes.
    pub size: i64,
    /// API v5 `Language` list.
    pub languages: Value,
    pub indexer_flags: i32,
}

/// Every file of a series with what decisions read of it.
pub async fn episode_file_qualities(
    pool: &sqlx::PgPool,
    series_id: i32,
) -> Result<Vec<FileQuality>, sqlx::Error> {
    sqlx::query_as!(
        FileQuality,
        "SELECT id, quality, release_group, scene_name, original_file_path, relative_path, size, languages, indexer_flags FROM episode_files WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
}

/// A file to add from an import or a disk scan (D28).
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedFile {
    pub series_id: i32,
    /// Relative to the series folder.
    pub relative_path: String,
    /// Bytes.
    pub size: i64,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    /// Where the file came from (the download's path).
    pub original_file_path: Option<String>,
    /// `unknown`, `singleEpisode`, `multiEpisode`, `seasonPack` or
    /// `multiSeasonPack`.
    pub release_type: String,
    pub indexer_flags: i32,
    /// API v5 `QualityModel` and `Language` list.
    pub quality: Value,
    pub languages: Value,
    pub coverage: Vec<Coverage>,
}

/// Adds the file in the caller's transaction, after deleting `replaced`
/// (their coverage goes with them). Returns the new file's id.
pub async fn replace_episode_files(
    connection: &mut PgConnection,
    replaced: &[i32],
    new: &ImportedFile,
) -> Result<i32, sqlx::Error> {
    sqlx::query!("DELETE FROM episode_files WHERE id = ANY($1)", replaced)
        .execute(&mut *connection)
        .await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO episode_files (series_id, relative_path, size, scene_name, release_group,
                                   original_file_path, release_type, indexer_flags, quality,
                                   languages)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
        RETURNING id
        "#,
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
    )
    .fetch_one(&mut *connection)
    .await?;
    let episodes: Vec<i32> = new.coverage.iter().map(|held| held.episode_id).collect();
    let parts: Vec<i16> = new.coverage.iter().map(|held| held.part).collect();
    sqlx::query!(
        r#"
        INSERT INTO episode_file_coverage (episode_file_id, episode_id, series_id, part)
        SELECT $1, episode, $2, part FROM unnest($3::int4[], $4::int2[]) AS held(episode, part)
        "#,
        id,
        new.series_id,
        &episodes,
        &parts,
    )
    .execute(&mut *connection)
    .await?;
    Ok(id)
}

/// A stored file with the episodes it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredFile {
    pub id: i32,
    pub relative_path: String,
    pub size: i64,
    pub release_group: Option<String>,
    pub quality: Value,
    pub episode_ids: Vec<i32>,
}

/// Every file of the series, by relative path.
pub async fn series_files(
    pool: &sqlx::PgPool,
    series_id: i32,
) -> Result<Vec<StoredFile>, sqlx::Error> {
    sqlx::query_as!(
        StoredFile,
        r#"
        SELECT f.id, f.relative_path, f.size, f.release_group, f.quality,
               COALESCE(array_agg(DISTINCT c.episode_id) FILTER (WHERE c.episode_id IS NOT NULL),
                        '{}') AS "episode_ids!"
        FROM episode_files f LEFT JOIN episode_file_coverage c ON c.episode_file_id = f.id
        WHERE f.series_id = $1
        GROUP BY f.id
        ORDER BY f.relative_path
        "#,
        series_id
    )
    .fetch_all(pool)
    .await
}

/// Deletes the rows (not the files on disk).
pub async fn delete_episode_files(
    executor: impl sqlx::PgExecutor<'_>,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM episode_files WHERE id = ANY($1)", ids)
            .execute(executor)
            .await?
            .rows_affected(),
    )
}

/// A renamed file's new path, relative to the series folder (D44). False
/// when the file is gone.
pub async fn set_episode_file_path(
    connection: &mut sqlx::PgConnection,
    file_id: i32,
    relative_path: &str,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE episode_files SET relative_path = $2 WHERE id = $1",
        file_id,
        relative_path
    )
    .execute(connection)
    .await?
    .rows_affected()
        > 0)
}

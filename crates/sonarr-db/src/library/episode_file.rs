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
}

/// Every file of a series with what decisions read of it.
pub async fn episode_file_qualities(
    pool: &sqlx::PgPool,
    series_id: i32,
) -> Result<Vec<FileQuality>, sqlx::Error> {
    sqlx::query_as!(
        FileQuality,
        "SELECT id, quality, release_group, scene_name, original_file_path, relative_path, size FROM episode_files WHERE series_id = $1",
        series_id
    )
    .fetch_all(pool)
    .await
}

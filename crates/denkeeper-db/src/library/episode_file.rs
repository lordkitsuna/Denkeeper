//! Episode files and which episodes they hold.

use serde_json::Value;
use sqlx::PgConnection;
use sqlx::PgPool;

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
    /// The indexer it was grabbed from, when known (D191).
    pub indexer: Option<String>,
    /// When the file was added: the RSS proper check reads it.
    pub date_added: chrono::DateTime<chrono::Utc>,
}

/// Every file of a series with what decisions read of it.
pub async fn episode_file_qualities(
    pool: &sqlx::PgPool,
    series_id: i32,
) -> Result<Vec<FileQuality>, sqlx::Error> {
    sqlx::query_as!(
        FileQuality,
        "SELECT id, quality, release_group, scene_name, original_file_path, relative_path, size, languages, indexer_flags, indexer, date_added FROM episode_files WHERE series_id = $1",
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
    /// The indexer it was grabbed from, when known (D191).
    pub indexer: Option<String>,
    /// API v5 `QualityModel` and `Language` list.
    pub quality: Value,
    pub languages: Value,
    /// What ffprobe read of the file (upstream's `MediaInfoModel`), when
    /// it was read (D241).
    pub media_info: Option<Value>,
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
                                   languages, indexer, media_info)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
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
        new.indexer,
        new.media_info,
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

/// Moves files to other episodes of `series_id` in the caller's
/// transaction: each file's coverage becomes its new one (D243). All the
/// old coverage goes before any is added, so files may trade episodes.
pub async fn relink_episode_files(
    connection: &mut PgConnection,
    series_id: i32,
    moves: &[(i32, Vec<Coverage>)],
) -> Result<(), sqlx::Error> {
    let ids: Vec<i32> = moves.iter().map(|(id, _)| *id).collect();
    sqlx::query!(
        "DELETE FROM episode_file_coverage WHERE series_id = $1 AND episode_file_id = ANY($2)",
        series_id,
        &ids,
    )
    .execute(&mut *connection)
    .await?;
    let (mut files, mut episodes, mut parts) = (Vec::new(), Vec::new(), Vec::new());
    for (id, coverage) in moves {
        for held in coverage {
            files.push(*id);
            episodes.push(held.episode_id);
            parts.push(held.part);
        }
    }
    sqlx::query!(
        r#"
        INSERT INTO episode_file_coverage (episode_file_id, episode_id, series_id, part)
        SELECT file, episode, $1, part
        FROM unnest($2::int4[], $3::int4[], $4::int2[]) AS held(file, episode, part)
        "#,
        series_id,
        &files,
        &episodes,
        &parts,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Sets when a file was added: an import keeps the other library's date
/// (D35).
pub async fn set_episode_file_date_added(
    executor: impl sqlx::PgExecutor<'_>,
    file_id: i32,
    date_added: chrono::DateTime<chrono::Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE episode_files SET date_added = $2 WHERE id = $1",
        file_id,
        date_added
    )
    .execute(executor)
    .await?;
    Ok(())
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

/// An episode file as `/api/v5/episodefile` shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeFileRow {
    pub id: i32,
    pub series_id: i32,
    /// The display season of the first episode it holds; 0 when it holds
    /// none.
    pub season_number: i32,
    /// Relative to the series folder.
    pub relative_path: String,
    pub size: i64,
    pub date_added: chrono::DateTime<chrono::Utc>,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    pub original_file_path: Option<String>,
    /// Upstream's `ReleaseType` name (`singleEpisode`).
    pub release_type: String,
    pub indexer_flags: i32,
    /// The indexer it was grabbed from, when known (D191).
    pub indexer: Option<String>,
    /// Sonarr's `QualityModel` JSON.
    pub quality: Value,
    /// API v5 `Language` list.
    pub languages: Value,
    pub episode_ids: Vec<i32>,
}

impl EpisodeFileRow {
    /// What format scoring and the cutoff read.
    #[must_use]
    pub fn as_quality(&self) -> FileQuality {
        FileQuality {
            id: self.id,
            quality: self.quality.clone(),
            release_group: self.release_group.clone(),
            scene_name: self.scene_name.clone(),
            original_file_path: self.original_file_path.clone(),
            relative_path: self.relative_path.clone(),
            size: self.size,
            languages: self.languages.clone(),
            indexer_flags: self.indexer_flags,
            indexer: self.indexer.clone(),
            date_added: self.date_added,
        }
    }
}

/// The files of `series_id`, or the files `ids` (either filter may be
/// `None`), by id.
pub async fn episode_file_rows(
    pool: &sqlx::PgPool,
    series_id: Option<i32>,
    ids: Option<&[i32]>,
) -> Result<Vec<EpisodeFileRow>, sqlx::Error> {
    sqlx::query_as!(
        EpisodeFileRow,
        r#"
        SELECT f.id, f.series_id, f.relative_path, f.size, f.date_added, f.scene_name,
               f.release_group, f.original_file_path, f.release_type, f.indexer_flags,
               f.indexer, f.quality, f.languages,
               coalesce((SELECT min(e.display_season_number) FROM episode_file_coverage c
                         JOIN episodes e ON e.id = c.episode_id
                         WHERE c.episode_file_id = f.id), 0) AS "season_number!",
               coalesce((SELECT array_agg(DISTINCT c.episode_id) FROM episode_file_coverage c
                         WHERE c.episode_file_id = f.id), '{}') AS "episode_ids!"
        FROM episode_files f
        WHERE ($1::int4 IS NULL OR f.series_id = $1)
          AND ($2::int4[] IS NULL OR f.id = ANY($2))
        ORDER BY f.id
        "#,
        series_id,
        ids as Option<&[i32]>,
    )
    .fetch_all(pool)
    .await
}

/// What a client may change on a file (upstream's `SetQuality` and bulk
/// `SetPropertiesBulk`); `None` keeps the stored value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EpisodeFileEdit {
    pub quality: Option<Value>,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    pub languages: Option<Value>,
    pub indexer_flags: Option<i32>,
    pub release_type: Option<String>,
}

/// Applies `edit` to the file; `false` when there is no such file.
pub async fn update_episode_file(
    connection: &mut PgConnection,
    id: i32,
    edit: &EpisodeFileEdit,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        r#"
        UPDATE episode_files SET
            quality = coalesce($2, quality),
            scene_name = coalesce($3, scene_name),
            release_group = coalesce($4, release_group),
            languages = coalesce($5, languages),
            indexer_flags = coalesce($6, indexer_flags),
            release_type = coalesce($7, release_type)
        WHERE id = $1
        "#,
        id,
        edit.quality,
        edit.scene_name,
        edit.release_group,
        edit.languages,
        edit.indexer_flags,
        edit.release_type,
    )
    .execute(&mut *connection)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Marks a file placed by hand or not (D265): a scan doesn't relink a
/// marked file to the episodes its name reads as.
pub async fn set_placed_by_hand(
    pool: &PgPool,
    file_id: i32,
    by_hand: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE episode_files SET placed_by_hand = $2 WHERE id = $1 AND placed_by_hand <> $2",
        file_id,
        by_hand
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The series' files placed by hand (D265).
pub async fn placed_by_hand(pool: &PgPool, series_id: i32) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM episode_files WHERE series_id = $1 AND placed_by_hand ORDER BY id",
        series_id
    )
    .fetch_all(pool)
    .await
}

//! Movie files (Radarr's `MovieFile` and `MediaFileRepository`; D141): at
//! most one per movie, with Radarr's quality and language ids.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, PgExecutor};

/// A stored movie file.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieFileRow {
    pub id: i32,
    pub movie_id: i32,
    /// Relative to the movie's folder.
    pub relative_path: String,
    /// Bytes.
    pub size: i64,
    pub date_added: DateTime<Utc>,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    pub edition: Option<String>,
    pub original_file_path: Option<String>,
    /// Radarr's `IndexerFlags` bits.
    pub indexer_flags: i32,
    /// The indexer it was grabbed from, when known (D191).
    pub indexer: Option<String>,
    /// Radarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    /// Radarr's language ids.
    pub languages: Vec<i32>,
    pub media_info: Option<Value>,
}

/// A movie file to store.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMovieFile {
    pub movie_id: i32,
    pub relative_path: String,
    pub size: i64,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    pub edition: Option<String>,
    pub original_file_path: Option<String>,
    pub indexer_flags: i32,
    /// The indexer it was grabbed from, when known (D191).
    pub indexer: Option<String>,
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub languages: Vec<i32>,
    /// What ffprobe read of the file (upstream's `MediaInfoModel`), when
    /// it was read (D241).
    pub media_info: Option<Value>,
}

impl NewMovieFile {
    /// Stores the file as the movie's, replacing the record of any file it
    /// had; returns the new id.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<i32, sqlx::Error> {
        sqlx::query!("DELETE FROM movie_files WHERE movie_id = $1", self.movie_id)
            .execute(&mut *connection)
            .await?;
        sqlx::query_scalar!(
            r#"
            INSERT INTO movie_files (movie_id, relative_path, size, scene_name, release_group,
                                     edition, original_file_path, indexer_flags, quality_id,
                                     revision_version, revision_real, revision_is_repack,
                                     languages, indexer, media_info)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)
            RETURNING id
            "#,
            self.movie_id,
            self.relative_path,
            self.size,
            self.scene_name,
            self.release_group,
            self.edition,
            self.original_file_path,
            self.indexer_flags,
            self.quality_id,
            self.revision_version,
            self.revision_real,
            self.revision_is_repack,
            &self.languages,
            self.indexer,
            self.media_info,
        )
        .fetch_one(connection)
        .await
    }
}

/// The files of `movie_ids`, or with `ids`; every file when both are
/// `None`. Ordered by id.
pub async fn movie_files(
    executor: impl PgExecutor<'_>,
    movie_ids: Option<&[i32]>,
    ids: Option<&[i32]>,
) -> Result<Vec<MovieFileRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieFileRow,
        r#"
        SELECT id, movie_id, relative_path, size, date_added, scene_name, release_group,
               edition, original_file_path, indexer_flags, indexer, quality_id,
               revision_version, revision_real, revision_is_repack, languages, media_info
        FROM movie_files
        WHERE ($1::integer[] IS NULL OR movie_id = ANY($1))
          AND ($2::integer[] IS NULL OR id = ANY($2))
        ORDER BY id
        "#,
        movie_ids,
        ids,
    )
    .fetch_all(executor)
    .await
}

/// What `PUT /api/v3/moviefile` changes; `None` keeps the stored value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MovieFileEdit {
    /// Quality id and revision (version, real, repack).
    pub quality: Option<(i32, i16, i16, bool)>,
    pub languages: Option<Vec<i32>>,
    pub indexer_flags: Option<i32>,
    /// `Some(None)` clears it.
    pub edition: Option<Option<String>>,
    pub release_group: Option<String>,
    pub scene_name: Option<String>,
}

/// Applies `edit`; false when there is no such file.
pub async fn update_movie_file(
    executor: impl PgExecutor<'_>,
    id: i32,
    edit: &MovieFileEdit,
) -> Result<bool, sqlx::Error> {
    let quality = edit.quality;
    let updated = sqlx::query!(
        r#"
        UPDATE movie_files SET
            quality_id = COALESCE($2, quality_id),
            revision_version = COALESCE($3, revision_version),
            revision_real = COALESCE($4, revision_real),
            revision_is_repack = COALESCE($5, revision_is_repack),
            languages = COALESCE($6, languages),
            indexer_flags = COALESCE($7, indexer_flags),
            edition = CASE WHEN $8 THEN $9 ELSE edition END,
            release_group = COALESCE($10, release_group),
            scene_name = COALESCE($11, scene_name)
        WHERE id = $1
        "#,
        id,
        quality.map(|q| q.0),
        quality.map(|q| q.1),
        quality.map(|q| q.2),
        quality.map(|q| q.3),
        edit.languages.as_deref(),
        edit.indexer_flags,
        edit.edition.is_some(),
        edit.edition.clone().flatten(),
        edit.release_group,
        edit.scene_name,
    )
    .execute(executor)
    .await?;
    Ok(updated.rows_affected() > 0)
}

/// Deletes the files' records; returns how many there were.
pub async fn delete_movie_files(
    executor: impl PgExecutor<'_>,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM movie_files WHERE id = ANY($1)", ids)
        .execute(executor)
        .await?;
    Ok(deleted.rows_affected())
}

/// Moves the file's record to `relative_path` (a rename); whether there
/// was one.
pub async fn set_movie_file_path(
    executor: impl PgExecutor<'_>,
    id: i32,
    relative_path: &str,
) -> Result<bool, sqlx::Error> {
    let updated = sqlx::query!(
        "UPDATE movie_files SET relative_path = $2 WHERE id = $1",
        id,
        relative_path
    )
    .execute(executor)
    .await?;
    Ok(updated.rows_affected() > 0)
}

/// Sets when a file was added: an import keeps the other library's date
/// (D176).
pub async fn set_movie_file_date_added(
    executor: impl PgExecutor<'_>,
    id: i32,
    date_added: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE movie_files SET date_added = $2 WHERE id = $1",
        id,
        date_added
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// Records a file's size as found on disk (Radarr's scan of changed sizes).
pub async fn set_movie_file_size(
    executor: impl PgExecutor<'_>,
    id: i32,
    size: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!("UPDATE movie_files SET size = $2 WHERE id = $1", id, size)
        .execute(executor)
        .await?;
    Ok(())
}

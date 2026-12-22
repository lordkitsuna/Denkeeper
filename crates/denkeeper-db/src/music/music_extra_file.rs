//! A track file's extra files (`music_extra_files`; D177): Lidarr's lyric
//! and other extra files and the metadata consumers' files, paths
//! relative to the artist's folder.

use sqlx::{PgConnection, PgExecutor};

/// A row of `music_extra_files`, with its artist's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicExtraFile {
    pub id: i32,
    pub artist_id: i32,
    pub artist_path: String,
    pub album_id: Option<i32>,
    pub track_file_id: Option<i32>,
    /// `lyric`, `other` or `metadata`.
    pub kind: String,
    /// Relative to the artist's folder.
    pub relative_path: String,
    pub extension: String,
    /// Metadata: the consumer (`XbmcMetadata`), what the file is
    /// (`ArtistMetadata`...) and a hash of what was written.
    pub consumer: Option<String>,
    pub metadata_type: Option<String>,
    pub hash: Option<String>,
}

/// A row to add, or to replace the artist's one at the same path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMusicExtraFile {
    pub artist_id: i32,
    pub album_id: Option<i32>,
    pub track_file_id: Option<i32>,
    pub kind: String,
    pub relative_path: String,
    pub extension: String,
    pub consumer: Option<String>,
    pub metadata_type: Option<String>,
    pub hash: Option<String>,
}

impl NewMusicExtraFile {
    /// Lidarr's `Upsert`: a row at the same path is replaced.
    ///
    /// # Errors
    /// The database's.
    pub async fn upsert(&self, executor: impl PgExecutor<'_>) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO music_extra_files
                 (artist_id, album_id, track_file_id, kind, relative_path, extension, consumer,
                  metadata_type, hash)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
             ON CONFLICT (artist_id, relative_path) DO UPDATE
             SET album_id = EXCLUDED.album_id, track_file_id = EXCLUDED.track_file_id,
                 kind = EXCLUDED.kind, extension = EXCLUDED.extension,
                 consumer = EXCLUDED.consumer, metadata_type = EXCLUDED.metadata_type,
                 hash = EXCLUDED.hash, last_updated = now()",
            self.artist_id,
            self.album_id,
            self.track_file_id,
            self.kind,
            self.relative_path,
            self.extension,
            self.consumer,
            self.metadata_type,
            self.hash,
        )
        .execute(executor)
        .await?;
        Ok(())
    }
}

/// The extras of these track files, or with `None` all of the artist's.
///
/// # Errors
/// The database's.
pub async fn music_extra_files(
    executor: impl PgExecutor<'_>,
    artist_id: Option<i32>,
    track_file_ids: &[i32],
) -> Result<Vec<MusicExtraFile>, sqlx::Error> {
    sqlx::query_as!(
        MusicExtraFile,
        "SELECT e.id, e.artist_id, a.path AS artist_path, e.album_id, e.track_file_id, e.kind,
                e.relative_path, e.extension, e.consumer, e.metadata_type, e.hash
         FROM music_extra_files e JOIN artists a ON a.id = e.artist_id
         WHERE ($1::int4 IS NULL OR e.artist_id = $1)
           AND ($1::int4 IS NOT NULL OR e.track_file_id = ANY($2))
         ORDER BY e.id",
        artist_id,
        track_file_ids,
    )
    .fetch_all(executor)
    .await
}

/// A moved extra's new place.
///
/// # Errors
/// The database's.
pub async fn move_music_extra_file(
    executor: impl PgExecutor<'_>,
    id: i32,
    relative_path: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE music_extra_files SET relative_path = $2, last_updated = now() WHERE id = $1",
        id,
        relative_path,
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// An extra's new extension (Lidarr's `-orig` for an other file moved
/// aside for metadata).
///
/// # Errors
/// The database's.
pub async fn set_music_extra_file_extension(
    executor: impl PgExecutor<'_>,
    id: i32,
    extension: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE music_extra_files SET extension = $2, last_updated = now() WHERE id = $1",
        id,
        extension,
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// The rows go; the number deleted.
///
/// # Errors
/// The database's.
pub async fn delete_music_extra_files(
    executor: impl PgExecutor<'_>,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM music_extra_files WHERE id = ANY($1)", ids)
            .execute(executor)
            .await?
            .rows_affected(),
    )
}

/// A track file's extras taken off it before its record is replaced, to
/// go on the new one with [`attach_music_extra_files`]; their ids.
///
/// # Errors
/// The database's.
pub async fn detach_music_extra_files(
    connection: &mut PgConnection,
    track_file_id: i32,
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "UPDATE music_extra_files SET track_file_id = NULL
         WHERE track_file_id = $1 RETURNING id",
        track_file_id,
    )
    .fetch_all(connection)
    .await
}

/// Detached extras on their track file's new record.
///
/// # Errors
/// The database's.
pub async fn attach_music_extra_files(
    connection: &mut PgConnection,
    ids: &[i32],
    track_file_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE music_extra_files SET track_file_id = $2 WHERE id = ANY($1)",
        ids,
        track_file_id,
    )
    .execute(connection)
    .await?;
    Ok(())
}

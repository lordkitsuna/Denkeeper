//! The music's track files (Lidarr's `TrackFile`; D177): an audio file
//! of an album, or unmapped, and the tracks it holds
//! (`tracks.track_file_id`).

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

/// A stored track file with its artist (through its album) and tracks.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackFileRow {
    pub id: i32,
    /// `None` for an unmapped file.
    pub artist_id: Option<i32>,
    pub album_id: Option<i32>,
    pub path: String,
    /// Bytes.
    pub size: i64,
    pub modified: DateTime<Utc>,
    pub date_added: DateTime<Utc>,
    pub original_file_path: Option<String>,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    /// Lidarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    /// Lidarr's `IndexerFlags` bits.
    pub indexer_flags: i32,
    /// Lidarr's `MediaInfoModel`, camelCase.
    pub media_info: Value,
    pub track_ids: Vec<i32>,
}

/// A track file to store, with the tracks it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct NewTrackFile {
    pub album_id: Option<i32>,
    pub path: String,
    pub size: i64,
    pub modified: DateTime<Utc>,
    pub original_file_path: Option<String>,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub indexer_flags: i32,
    pub media_info: Value,
    pub track_ids: Vec<i32>,
}

impl NewTrackFile {
    /// Writes the file and points its tracks at it, in the caller's
    /// transaction.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<i32, sqlx::Error> {
        let id = sqlx::query_scalar!(
            r#"
            INSERT INTO track_files (album_id, path, size, modified, original_file_path,
                                     scene_name, release_group, quality_id, revision_version,
                                     revision_real, revision_is_repack, indexer_flags, media_info)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
            RETURNING id
            "#,
            self.album_id,
            self.path,
            self.size,
            self.modified,
            self.original_file_path,
            self.scene_name,
            self.release_group,
            self.quality_id,
            self.revision_version,
            self.revision_real,
            self.revision_is_repack,
            self.indexer_flags,
            self.media_info,
        )
        .fetch_one(&mut *connection)
        .await?;
        sqlx::query!(
            "UPDATE tracks SET track_file_id = $1 WHERE id = ANY($2)",
            id,
            &self.track_ids
        )
        .execute(&mut *connection)
        .await?;
        Ok(id)
    }
}

/// Which track files a read returns (Lidarr's `GetFilesByArtist`,
/// `GetFilesByAlbum`, `Get(ids)` and `GetUnmappedFiles`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackFileSelection {
    Artist(i32),
    Albums(Vec<i32>),
    Ids(Vec<i32>),
    Unmapped,
    /// Files whose path starts with this (Lidarr's
    /// `GetFilesWithBasePath`; the caller ends it with a separator).
    UnderPath(String),
}

/// The selected track files, by id.
///
/// # Errors
/// The database's.
pub async fn track_files(
    pool: &PgPool,
    selection: &TrackFileSelection,
) -> Result<Vec<TrackFileRow>, sqlx::Error> {
    let (artist, albums, ids, unmapped, base) = match selection {
        TrackFileSelection::Artist(id) => (Some(*id), None, None, false, None),
        TrackFileSelection::Albums(ids) => (None, Some(ids.as_slice()), None, false, None),
        TrackFileSelection::Ids(ids) => (None, None, Some(ids.as_slice()), false, None),
        TrackFileSelection::Unmapped => (None, None, None, true, None),
        TrackFileSelection::UnderPath(base) => (None, None, None, false, Some(base.as_str())),
    };
    sqlx::query_as!(
        TrackFileRow,
        r#"
        SELECT f.id, a.id AS "artist_id?", f.album_id, f.path, f.size, f.modified, f.date_added,
               f.original_file_path, f.scene_name, f.release_group, f.quality_id,
               f.revision_version, f.revision_real, f.revision_is_repack, f.indexer_flags,
               f.media_info,
               array(SELECT t.id FROM tracks t WHERE t.track_file_id = f.id ORDER BY t.id)
                 AS "track_ids!"
        FROM track_files f
        LEFT JOIN albums al ON al.id = f.album_id
        LEFT JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE ($1::int4 IS NULL OR a.id = $1)
          AND ($2::int4[] IS NULL OR f.album_id = ANY($2))
          AND ($3::int4[] IS NULL OR f.id = ANY($3))
          AND (NOT $4 OR f.album_id IS NULL)
          AND ($5::text IS NULL OR starts_with(f.path, $5))
        ORDER BY f.id
        "#,
        artist,
        albums,
        ids,
        unmapped,
        base
    )
    .fetch_all(pool)
    .await
}

/// What a disk scan brings up to date on a changed file (Lidarr's
/// `DiskScanService`: size, date, media info and quality).
#[derive(Debug, Clone, PartialEq)]
pub struct ScannedTrackFile {
    pub id: i32,
    pub size: i64,
    pub modified: DateTime<Utc>,
    pub media_info: Value,
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
}

impl ScannedTrackFile {
    /// Writes it, in the caller's transaction.
    ///
    /// # Errors
    /// The database's.
    pub async fn update(&self, connection: &mut PgConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"
            UPDATE track_files SET size = $2, modified = $3, media_info = $4, quality_id = $5,
                   revision_version = $6, revision_real = $7, revision_is_repack = $8
            WHERE id = $1
            "#,
            self.id,
            self.size,
            self.modified,
            self.media_info,
            self.quality_id,
            self.revision_version,
            self.revision_real,
            self.revision_is_repack
        )
        .execute(connection)
        .await?;
        Ok(())
    }
}

/// What `PUT /api/v1/trackfile` and its editor change; `None` keeps.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackFileEdit {
    /// Quality id, revision version, real, repack.
    pub quality: Option<(i32, i16, i16, bool)>,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
}

/// Applies `edit` to the files; how many there were.
///
/// # Errors
/// The database's.
pub async fn update_track_files(
    pool: &PgPool,
    ids: &[i32],
    edit: &TrackFileEdit,
) -> Result<u64, sqlx::Error> {
    let (quality_id, version, real, repack) = match edit.quality {
        Some((id, version, real, repack)) => (Some(id), Some(version), Some(real), Some(repack)),
        None => (None, None, None, None),
    };
    let done = sqlx::query!(
        r#"
        UPDATE track_files SET
            quality_id = COALESCE($2, quality_id),
            revision_version = COALESCE($3, revision_version),
            revision_real = COALESCE($4, revision_real),
            revision_is_repack = COALESCE($5, revision_is_repack),
            scene_name = COALESCE($6, scene_name),
            release_group = COALESCE($7, release_group)
        WHERE id = ANY($1)
        "#,
        ids,
        quality_id,
        version,
        real,
        repack,
        edit.scene_name,
        edit.release_group
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Removes the files' records (their tracks lose the file, as Lidarr's
/// `DetachTrackFile`); how many there were.
///
/// # Errors
/// The database's.
pub async fn delete_track_files(
    connection: &mut PgConnection,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    let done = sqlx::query!("DELETE FROM track_files WHERE id = ANY($1)", ids)
        .execute(connection)
        .await?;
    Ok(done.rows_affected())
}

/// The artist's albums with a track of a monitored release that has no
/// file (Lidarr's `TracksWithoutFiles(albumId).Any()`); by id.
///
/// # Errors
/// The database's.
pub async fn albums_missing_tracks(pool: &PgPool, artist_id: i32) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT al.id FROM albums al
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE a.id = $1 AND EXISTS (
            SELECT 1 FROM album_releases r
            JOIN tracks t ON t.album_release_id = r.id
            WHERE r.album_id = al.id AND r.monitored AND t.track_file_id IS NULL
        )
        ORDER BY al.id
        "#,
        artist_id
    )
    .fetch_all(pool)
    .await
}

/// Every track of the album loses its file (Lidarr's `AlbumEditedService`
/// after the monitored release changes: the files are matched again by
/// the next scan), in the caller's transaction; the artist's path, `None`
/// when there is no such album.
///
/// # Errors
/// The database's.
pub async fn unlink_album_track_files(
    connection: &mut PgConnection,
    album_id: i32,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query!(
        "UPDATE tracks SET track_file_id = NULL
         WHERE track_file_id IS NOT NULL
           AND album_release_id IN (SELECT id FROM album_releases WHERE album_id = $1)",
        album_id
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query_scalar!(
        "SELECT a.path FROM albums al
         JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
         WHERE al.id = $1",
        album_id
    )
    .fetch_optional(&mut *connection)
    .await
}

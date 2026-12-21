//! The music's blocklist (Lidarr's `Blocklist`; D177): written when an
//! artist's download fails, read by decisions and the API.

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};

/// A stored blocklist row.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicBlocklistRow {
    pub id: i32,
    pub artist_id: i32,
    pub album_ids: Vec<i32>,
    pub source_title: String,
    /// Lidarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub date: DateTime<Utc>,
    pub published_date: Option<DateTime<Utc>>,
    /// Bytes.
    pub size: Option<i64>,
    /// `usenet` or `torrent`.
    pub protocol: String,
    pub indexer: Option<String>,
    /// Lidarr's `IndexerFlags` bits.
    pub indexer_flags: i32,
    pub message: Option<String>,
    pub torrent_info_hash: Option<String>,
}

/// A row to write; the date is now.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMusicBlocklist {
    pub artist_id: i32,
    pub album_ids: Vec<i32>,
    pub source_title: String,
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub published_date: Option<DateTime<Utc>>,
    pub size: Option<i64>,
    pub protocol: String,
    pub indexer: Option<String>,
    pub indexer_flags: i32,
    pub message: Option<String>,
    pub torrent_info_hash: Option<String>,
}

impl NewMusicBlocklist {
    /// Writes the row in the caller's transaction; the hash upper case.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<i32, sqlx::Error> {
        sqlx::query_scalar!(
            r#"
            INSERT INTO music_blocklist (artist_id, album_ids, source_title, quality_id,
                                         revision_version, revision_real, revision_is_repack,
                                         published_date, size, protocol, indexer, indexer_flags,
                                         message, torrent_info_hash)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, upper($14))
            RETURNING id
            "#,
            self.artist_id,
            &self.album_ids,
            self.source_title,
            self.quality_id,
            self.revision_version,
            self.revision_real,
            self.revision_is_repack,
            self.published_date,
            self.size,
            self.protocol,
            self.indexer,
            self.indexer_flags,
            self.message,
            self.torrent_info_hash,
        )
        .fetch_one(connection)
        .await
    }
}

/// One artist's rows, newest first (Lidarr's `BlocklistedByArtist`); an
/// artist's blocklist is small enough for decisions to read whole.
pub async fn music_blocklist_of(
    pool: &PgPool,
    artist_id: i32,
) -> Result<Vec<MusicBlocklistRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicBlocklistRow,
        r#"
        SELECT id, artist_id, album_ids, source_title, quality_id, revision_version,
               revision_real, revision_is_repack, date, published_date, size, protocol, indexer,
               indexer_flags, message, torrent_info_hash
        FROM music_blocklist WHERE artist_id = $1 ORDER BY date DESC, id DESC
        "#,
        artist_id
    )
    .fetch_all(pool)
    .await
}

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

/// Lidarr's sortable blocklist columns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MusicBlocklistSort {
    #[default]
    Date,
    /// `artists.sortName`.
    ArtistSortName,
    SourceTitle,
    Indexer,
}

impl MusicBlocklistSort {
    fn key(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::ArtistSortName => "artist",
            Self::SourceTitle => "sourceTitle",
            Self::Indexer => "indexer",
        }
    }
}

/// How many rows there are.
pub async fn music_blocklist_count(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT count(*) AS "count!" FROM music_blocklist"#)
        .fetch_one(pool)
        .await
}

/// One page, sorted (then by id, for a stable order).
pub async fn music_blocklist_page(
    pool: &PgPool,
    sort: MusicBlocklistSort,
    ascending: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<MusicBlocklistRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicBlocklistRow,
        r#"
        SELECT b.id, b.artist_id, b.album_ids, b.source_title, b.quality_id, b.revision_version,
               b.revision_real, b.revision_is_repack, b.date, b.published_date, b.size,
               b.protocol, b.indexer, b.indexer_flags, b.message, b.torrent_info_hash
        FROM music_blocklist b JOIN artists a ON a.id = b.artist_id
        ORDER BY
            CASE WHEN $1 = 'date' AND $2 THEN b.date END ASC,
            CASE WHEN $1 = 'date' AND NOT $2 THEN b.date END DESC,
            CASE WHEN $1 = 'artist' AND $2 THEN a.sort_name END ASC,
            CASE WHEN $1 = 'artist' AND NOT $2 THEN a.sort_name END DESC,
            CASE WHEN $1 = 'sourceTitle' AND $2 THEN b.source_title END ASC,
            CASE WHEN $1 = 'sourceTitle' AND NOT $2 THEN b.source_title END DESC,
            CASE WHEN $1 = 'indexer' AND $2 THEN b.indexer END ASC,
            CASE WHEN $1 = 'indexer' AND NOT $2 THEN b.indexer END DESC,
            b.id
        LIMIT $3 OFFSET $4
        "#,
        sort.key(),
        ascending,
        limit,
        offset,
    )
    .fetch_all(pool)
    .await
}

/// Deletes the rows; unknown ids are ignored, as Lidarr.
pub async fn delete_music_blocklist(pool: &PgPool, ids: &[i32]) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM music_blocklist WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(())
}

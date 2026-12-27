//! The music's history (Lidarr's `EntityHistory`; D177): one row per
//! event and album, with Lidarr's quality ids.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

use super::MusicHistoryEvent;

/// A stored history row.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicHistoryRow {
    pub id: i32,
    pub artist_id: i32,
    /// `None` for events of the whole artist.
    pub album_id: Option<i32>,
    pub track_id: Option<i32>,
    pub event_type: MusicHistoryEvent,
    pub date: DateTime<Utc>,
    /// Lidarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub source_title: String,
    pub download_id: Option<String>,
    /// A JSON object of strings.
    pub data: Value,
}

/// A history row to write.
#[derive(Debug, Clone)]
pub struct NewMusicHistory {
    pub artist_id: i32,
    pub album_id: Option<i32>,
    pub track_id: Option<i32>,
    pub event_type: MusicHistoryEvent,
    /// Lidarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub source_title: String,
    pub download_id: Option<String>,
    /// A JSON object of strings, camelCase keys.
    pub data: Value,
}

impl NewMusicHistory {
    /// Writes the row in the caller's transaction.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<i32, sqlx::Error> {
        sqlx::query_scalar!(
            r#"
            INSERT INTO music_history (artist_id, album_id, track_id, event_type, quality_id,
                                       revision_version, revision_real, revision_is_repack,
                                       source_title, download_id, data)
            VALUES ($1, $2, $3, $4::music_history_event, $5, $6, $7, $8, $9, $10, $11)
            RETURNING id
            "#,
            self.artist_id,
            self.album_id,
            self.track_id,
            self.event_type as MusicHistoryEvent,
            self.quality_id,
            self.revision_version,
            self.revision_real,
            self.revision_is_repack,
            self.source_title,
            self.download_id.as_deref().filter(|id| !id.is_empty()),
            self.data,
        )
        .fetch_one(connection)
        .await
    }
}

/// One artist's rows, newest first (Lidarr's `GetByArtist`); an album's
/// first row is its `MostRecentForAlbum`.
pub async fn music_history_of(
    pool: &PgPool,
    artist_id: i32,
    event_type: Option<MusicHistoryEvent>,
) -> Result<Vec<MusicHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT id, artist_id, album_id, track_id, event_type AS "event_type!: MusicHistoryEvent", date,
               quality_id, revision_version, revision_real, revision_is_repack, source_title,
               download_id, data
        FROM music_history
        WHERE artist_id = $1 AND ($2::music_history_event IS NULL OR event_type = $2::music_history_event)
        ORDER BY date DESC, id DESC
        "#,
        artist_id,
        event_type as Option<MusicHistoryEvent>,
    )
    .fetch_all(pool)
    .await
}

/// The paged history's filters (Lidarr's `GetHistory`); an empty list
/// doesn't filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MusicHistoryFilter {
    pub event_types: Vec<MusicHistoryEvent>,
    pub album_id: Option<i32>,
    pub download_id: Option<String>,
    pub artist_ids: Vec<i32>,
    pub qualities: Vec<i32>,
}

/// Lidarr's sortable history columns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MusicHistorySort {
    #[default]
    Date,
    /// `artists.sortName`.
    ArtistSortName,
    /// `albums.title`.
    AlbumTitle,
}

impl MusicHistorySort {
    fn key(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::ArtistSortName => "artist",
            Self::AlbumTitle => "album",
        }
    }
}

/// How many rows the filter keeps.
pub async fn music_history_count(
    pool: &PgPool,
    filter: &MusicHistoryFilter,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!" FROM music_history
        WHERE (cardinality($1::music_history_event[]) = 0 OR event_type = ANY($1::music_history_event[]))
          AND ($2::int4 IS NULL OR album_id = $2)
          AND ($3::text IS NULL OR download_id = $3)
          AND (cardinality($4::int4[]) = 0 OR artist_id = ANY($4))
          AND (cardinality($5::int4[]) = 0 OR quality_id = ANY($5))
        "#,
        filter.event_types.as_slice() as &[MusicHistoryEvent],
        filter.album_id,
        filter.download_id.as_deref(),
        &filter.artist_ids,
        &filter.qualities,
    )
    .fetch_one(pool)
    .await
}

/// One page, sorted (then by id, for a stable order).
pub async fn music_history_page(
    pool: &PgPool,
    filter: &MusicHistoryFilter,
    sort: MusicHistorySort,
    ascending: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<MusicHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT h.id, h.artist_id, h.album_id, h.track_id, h.event_type AS "event_type!: MusicHistoryEvent",
               h.date, h.quality_id, h.revision_version, h.revision_real, h.revision_is_repack,
               h.source_title, h.download_id, h.data
        FROM music_history h
        JOIN artists a ON a.id = h.artist_id
        LEFT JOIN albums al ON al.id = h.album_id
        WHERE (cardinality($1::music_history_event[]) = 0 OR h.event_type = ANY($1::music_history_event[]))
          AND ($2::int4 IS NULL OR h.album_id = $2)
          AND ($3::text IS NULL OR h.download_id = $3)
          AND (cardinality($4::int4[]) = 0 OR h.artist_id = ANY($4))
          AND (cardinality($5::int4[]) = 0 OR h.quality_id = ANY($5))
        ORDER BY
            CASE WHEN $6 = 'date' AND $7 THEN h.date END ASC,
            CASE WHEN $6 = 'date' AND NOT $7 THEN h.date END DESC,
            CASE WHEN $6 = 'artist' AND $7 THEN a.sort_name END ASC,
            CASE WHEN $6 = 'artist' AND NOT $7 THEN a.sort_name END DESC,
            CASE WHEN $6 = 'album' AND $7 THEN al.title END ASC,
            CASE WHEN $6 = 'album' AND NOT $7 THEN al.title END DESC,
            h.id
        LIMIT $8 OFFSET $9
        "#,
        filter.event_types.as_slice() as &[MusicHistoryEvent],
        filter.album_id,
        filter.download_id.as_deref(),
        &filter.artist_ids,
        &filter.qualities,
        sort.key(),
        ascending,
        limit,
        offset,
    )
    .fetch_all(pool)
    .await
}

/// Rows since `since`, oldest first (Lidarr's `Since`).
pub async fn music_history_since(
    pool: &PgPool,
    since: DateTime<Utc>,
    event_type: Option<MusicHistoryEvent>,
) -> Result<Vec<MusicHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT id, artist_id, album_id, track_id, event_type AS "event_type!: MusicHistoryEvent", date,
               quality_id, revision_version, revision_real, revision_is_repack, source_title,
               download_id, data
        FROM music_history
        WHERE date >= $1 AND ($2::music_history_event IS NULL OR event_type = $2::music_history_event)
        ORDER BY date, id
        "#,
        since,
        event_type as Option<MusicHistoryEvent>,
    )
    .fetch_all(pool)
    .await
}

/// One album's rows, newest first (Lidarr's `GetByAlbum`).
pub async fn album_history_of(
    pool: &PgPool,
    album_id: i32,
    event_type: Option<MusicHistoryEvent>,
) -> Result<Vec<MusicHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT id, artist_id, album_id, track_id, event_type AS "event_type!: MusicHistoryEvent", date,
               quality_id, revision_version, revision_real, revision_is_repack, source_title,
               download_id, data
        FROM music_history
        WHERE album_id = $1 AND ($2::music_history_event IS NULL OR event_type = $2::music_history_event)
        ORDER BY date DESC, id DESC
        "#,
        album_id,
        event_type as Option<MusicHistoryEvent>,
    )
    .fetch_all(pool)
    .await
}

/// A download's grabs, newest first (Lidarr's `FindByDownloadId` read
/// for its grabbed events): the artist and the albums it was grabbed
/// for.
pub async fn music_grabs_of_download(
    pool: &PgPool,
    download_id: &str,
) -> Result<Vec<MusicHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT id, artist_id, album_id, track_id, event_type AS "event_type!: MusicHistoryEvent", date,
               quality_id, revision_version, revision_real, revision_is_repack, source_title,
               download_id, data
        FROM music_history
        WHERE download_id = $1 AND event_type = 'grabbed'
        ORDER BY date DESC, id DESC
        "#,
        download_id,
    )
    .fetch_all(pool)
    .await
}

/// Every grab of each of `download_ids`, newest first per download: a
/// poll's items' grabs at once, not one query per item (D181).
///
/// # Errors
/// The database's.
pub async fn music_grabs_of_downloads(
    pool: &PgPool,
    download_ids: &[String],
) -> Result<Vec<MusicHistoryRow>, sqlx::Error> {
    if download_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT id, artist_id, album_id, track_id, event_type AS "event_type!: MusicHistoryEvent", date,
               quality_id, revision_version, revision_real, revision_is_repack, source_title,
               download_id, data
        FROM music_history
        WHERE download_id = ANY($1) AND event_type = 'grabbed'
        ORDER BY date DESC, id DESC
        "#,
        download_ids,
    )
    .fetch_all(pool)
    .await
}

/// The newest grab of each of `download_ids` (the queue's rows), in no
/// particular order.
///
/// # Errors
/// The database's.
pub async fn music_latest_grabs(
    pool: &PgPool,
    download_ids: &[String],
) -> Result<Vec<MusicHistoryRow>, sqlx::Error> {
    if download_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT DISTINCT ON (download_id)
               id, artist_id, album_id, track_id, event_type AS "event_type!: MusicHistoryEvent", date,
               quality_id, revision_version, revision_real, revision_is_repack, source_title,
               download_id, data
        FROM music_history
        WHERE download_id = ANY($1) AND event_type = 'grabbed'
        ORDER BY download_id, date DESC, id DESC
        "#,
        download_ids,
    )
    .fetch_all(pool)
    .await
}

/// The rows that say what became of each of `download_ids` after a grab
/// (Lidarr's download history: imported, imported in part, failed,
/// ignored), any order: the state a download whose tracked row was lost
/// comes back in.
///
/// # Errors
/// The database's.
pub async fn music_outcomes_of_downloads(
    pool: &PgPool,
    download_ids: &[String],
) -> Result<Vec<MusicHistoryRow>, sqlx::Error> {
    if download_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT id, artist_id, album_id, track_id, event_type AS "event_type!: MusicHistoryEvent", date,
               quality_id, revision_version, revision_real, revision_is_repack, source_title,
               download_id, data
        FROM music_history
        WHERE download_id = ANY($1)
          AND event_type IN ('downloadImported', 'albumImportIncomplete', 'downloadFailed',
                             'downloadIgnored')
        "#,
        download_ids,
    )
    .fetch_all(pool)
    .await
}

/// A download's history, newest first (Lidarr's `FindByDownloadId`).
///
/// # Errors
/// The database's.
pub async fn music_history_of_download(
    pool: &PgPool,
    download_id: &str,
) -> Result<Vec<MusicHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT id, artist_id, album_id, track_id, event_type AS "event_type!: MusicHistoryEvent", date,
               quality_id, revision_version, revision_real, revision_is_repack, source_title,
               download_id, data
        FROM music_history
        WHERE download_id = $1
        ORDER BY date DESC, id DESC
        "#,
        download_id,
    )
    .fetch_all(pool)
    .await
}

/// One history row by id.
pub async fn music_history_entry(
    pool: &PgPool,
    id: i32,
) -> Result<Option<MusicHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MusicHistoryRow,
        r#"
        SELECT id, artist_id, album_id, track_id, event_type AS "event_type!: MusicHistoryEvent", date,
               quality_id, revision_version, revision_real, revision_is_repack, source_title,
               download_id, data
        FROM music_history
        WHERE id = $1
        "#,
        id,
    )
    .fetch_optional(pool)
    .await
}

//! The movies' history (Radarr's `MovieHistory`; D135): one row per event,
//! with Radarr's quality and language ids.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

use super::MovieHistoryEvent;

/// A stored history row.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieHistoryRow {
    pub id: i32,
    pub movie_id: i32,
    pub event_type: MovieHistoryEvent,
    pub date: DateTime<Utc>,
    /// Radarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub source_title: String,
    pub download_id: Option<String>,
    /// Radarr's language ids.
    pub languages: Vec<i32>,
    /// A JSON object of strings.
    pub data: Value,
}

/// A history row to write.
#[derive(Debug, Clone)]
pub struct NewMovieHistory {
    pub movie_id: i32,
    pub event_type: MovieHistoryEvent,
    /// Radarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub source_title: String,
    pub download_id: Option<String>,
    /// Radarr's language ids.
    pub languages: Vec<i32>,
    /// A JSON object of strings, camelCase keys.
    pub data: Value,
}

impl NewMovieHistory {
    /// Writes the row in the caller's transaction.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<i32, sqlx::Error> {
        sqlx::query_scalar!(
            r#"
            INSERT INTO movie_history (movie_id, event_type, quality_id, revision_version,
                                       revision_real, revision_is_repack, source_title,
                                       download_id, languages, data)
            VALUES ($1, $2::movie_history_event, $3, $4, $5, $6, $7, $8, $9, $10)
            RETURNING id
            "#,
            self.movie_id,
            self.event_type as MovieHistoryEvent,
            self.quality_id,
            self.revision_version,
            self.revision_real,
            self.revision_is_repack,
            self.source_title,
            self.download_id.as_deref().filter(|id| !id.is_empty()),
            &self.languages,
            self.data,
        )
        .fetch_one(connection)
        .await
    }
}

/// The paged history's filters (Radarr's `GetHistory`); an empty list
/// doesn't filter. Languages and qualities match any of theirs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovieHistoryFilter {
    pub event_types: Vec<MovieHistoryEvent>,
    pub download_id: Option<String>,
    pub movie_ids: Vec<i32>,
    pub languages: Vec<i32>,
    pub qualities: Vec<i32>,
}

/// Radarr's sort keys for the paged history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MovieHistorySort {
    #[default]
    Date,
    Languages,
    /// `movieMetadata.sortTitle`.
    SortTitle,
    Quality,
}

impl MovieHistorySort {
    fn key(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Languages => "languages",
            Self::SortTitle => "sortTitle",
            Self::Quality => "quality",
        }
    }
}

/// How many rows the filter keeps.
pub async fn movie_history_count(
    pool: &PgPool,
    filter: &MovieHistoryFilter,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!" FROM movie_history
        WHERE (cardinality($1::movie_history_event[]) = 0 OR event_type = ANY($1::movie_history_event[]))
          AND ($2::text IS NULL OR download_id = $2)
          AND (cardinality($3::int4[]) = 0 OR movie_id = ANY($3))
          AND (cardinality($4::int4[]) = 0 OR languages && $4)
          AND (cardinality($5::int4[]) = 0 OR quality_id = ANY($5))
        "#,
        filter.event_types.as_slice() as &[MovieHistoryEvent],
        filter.download_id.as_deref(),
        &filter.movie_ids,
        &filter.languages,
        &filter.qualities,
    )
    .fetch_one(pool)
    .await
}

/// One page, sorted (then by id, for a stable order).
pub async fn movie_history_page(
    pool: &PgPool,
    filter: &MovieHistoryFilter,
    sort: MovieHistorySort,
    ascending: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<MovieHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieHistoryRow,
        r#"
        SELECT h.id, h.movie_id, h.event_type AS "event_type!: MovieHistoryEvent", h.date, h.quality_id,
               h.revision_version, h.revision_real, h.revision_is_repack, h.source_title,
               h.download_id, h.languages, h.data
        FROM movie_history h JOIN movies m ON m.id = h.movie_id
        WHERE (cardinality($1::movie_history_event[]) = 0 OR h.event_type = ANY($1::movie_history_event[]))
          AND ($2::text IS NULL OR h.download_id = $2)
          AND (cardinality($3::int4[]) = 0 OR h.movie_id = ANY($3))
          AND (cardinality($4::int4[]) = 0 OR h.languages && $4)
          AND (cardinality($5::int4[]) = 0 OR h.quality_id = ANY($5))
        ORDER BY
            CASE WHEN $6 = 'date' AND $7 THEN h.date END ASC,
            CASE WHEN $6 = 'date' AND NOT $7 THEN h.date END DESC,
            CASE WHEN $6 = 'languages' AND $7 THEN h.languages END ASC,
            CASE WHEN $6 = 'languages' AND NOT $7 THEN h.languages END DESC,
            CASE WHEN $6 = 'sortTitle' AND $7 THEN m.sort_title END ASC,
            CASE WHEN $6 = 'sortTitle' AND NOT $7 THEN m.sort_title END DESC,
            CASE WHEN $6 = 'quality' AND $7 THEN h.quality_id END ASC,
            CASE WHEN $6 = 'quality' AND NOT $7 THEN h.quality_id END DESC,
            h.id
        LIMIT $8 OFFSET $9
        "#,
        filter.event_types.as_slice() as &[MovieHistoryEvent],
        filter.download_id.as_deref(),
        &filter.movie_ids,
        &filter.languages,
        &filter.qualities,
        sort.key(),
        ascending,
        limit,
        offset,
    )
    .fetch_all(pool)
    .await
}

/// Rows since `since`, oldest first (Radarr's `Since`).
pub async fn movie_history_since(
    pool: &PgPool,
    since: DateTime<Utc>,
    event_type: Option<MovieHistoryEvent>,
) -> Result<Vec<MovieHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieHistoryRow,
        r#"
        SELECT id, movie_id, event_type AS "event_type!: MovieHistoryEvent", date, quality_id,
               revision_version, revision_real, revision_is_repack, source_title, download_id,
               languages, data
        FROM movie_history
        WHERE date >= $1 AND ($2::movie_history_event IS NULL OR event_type = $2::movie_history_event)
        ORDER BY date, id
        "#,
        since,
        event_type as Option<MovieHistoryEvent>,
    )
    .fetch_all(pool)
    .await
}

/// One movie's rows, newest first (Radarr's `GetByMovieId` and
/// `FindByMovieId`); its first is Radarr's `MostRecentForMovie`. The main
/// version's only: an extra version's rows (D186) are left out.
pub async fn movie_history_of(
    pool: &PgPool,
    movie_id: i32,
    event_type: Option<MovieHistoryEvent>,
) -> Result<Vec<MovieHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieHistoryRow,
        r#"
        SELECT id, movie_id, event_type AS "event_type!: MovieHistoryEvent", date, quality_id,
               revision_version, revision_real, revision_is_repack, source_title, download_id,
               languages, data
        FROM movie_history
        WHERE movie_id = $1 AND ($2::movie_history_event IS NULL OR event_type = $2::movie_history_event)
          AND NOT EXISTS (SELECT 1 FROM movie_history_versions v WHERE v.history_id = movie_history.id)
        ORDER BY date DESC, id DESC
        "#,
        movie_id,
        event_type as Option<MovieHistoryEvent>,
    )
    .fetch_all(pool)
    .await
}

/// The most recent grab of a download (Radarr's grabbed
/// `FindByDownloadId`).
pub async fn movie_grab_of_download(
    pool: &PgPool,
    download_id: &str,
) -> Result<Option<MovieHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieHistoryRow,
        r#"
        SELECT id, movie_id, event_type AS "event_type!: MovieHistoryEvent", date, quality_id,
               revision_version, revision_real, revision_is_repack, source_title, download_id,
               languages, data
        FROM movie_history
        WHERE download_id = $1 AND event_type = 'grabbed'
        ORDER BY date DESC, id DESC
        LIMIT 1
        "#,
        download_id,
    )
    .fetch_optional(pool)
    .await
}

/// [`movie_grab_of_download`] for several downloads at once (the queue's
/// rows): each one's newest grab, in no particular order.
pub async fn movie_grabs_of_downloads(
    pool: &PgPool,
    download_ids: &[String],
) -> Result<Vec<MovieHistoryRow>, sqlx::Error> {
    if download_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as!(
        MovieHistoryRow,
        r#"
        SELECT DISTINCT ON (download_id)
               id, movie_id, event_type AS "event_type!: MovieHistoryEvent", date, quality_id,
               revision_version, revision_real, revision_is_repack, source_title, download_id,
               languages, data
        FROM movie_history
        WHERE download_id = ANY($1) AND event_type = 'grabbed'
        ORDER BY download_id, date DESC, id DESC
        "#,
        download_ids,
    )
    .fetch_all(pool)
    .await
}

/// The rows that say what became of each of `download_ids` after a grab
/// (Radarr's download history: imported from it, failed, ignored), any
/// order: the state a download whose tracked row was lost comes back in.
pub async fn movie_outcomes_of_downloads(
    pool: &PgPool,
    download_ids: &[String],
) -> Result<Vec<MovieHistoryRow>, sqlx::Error> {
    if download_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as!(
        MovieHistoryRow,
        r#"
        SELECT id, movie_id, event_type AS "event_type!: MovieHistoryEvent", date, quality_id,
               revision_version, revision_real, revision_is_repack, source_title, download_id,
               languages, data
        FROM movie_history
        WHERE download_id = ANY($1)
          AND event_type IN ('downloadFolderImported', 'downloadFailed', 'downloadIgnored')
        "#,
        download_ids,
    )
    .fetch_all(pool)
    .await
}

/// One history row by id.
pub async fn movie_history_entry(
    pool: &PgPool,
    id: i32,
) -> Result<Option<MovieHistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieHistoryRow,
        r#"
        SELECT id, movie_id, event_type AS "event_type!: MovieHistoryEvent", date, quality_id,
               revision_version, revision_real, revision_is_repack, source_title, download_id,
               languages, data
        FROM movie_history
        WHERE id = $1
        "#,
        id,
    )
    .fetch_optional(pool)
    .await
}

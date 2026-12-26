//! Blocklist rows: written with a failed download, read by decisions and
//! the API.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

#[derive(Debug, Clone, PartialEq)]
pub struct BlocklistEntry {
    pub id: i32,
    pub series_id: i32,
    pub episode_ids: Vec<i32>,
    pub source_title: String,
    /// API v5 `QualityModel`.
    pub quality: Value,
    /// API v5 `Language` list.
    pub languages: Value,
    pub date: DateTime<Utc>,
    pub published_date: Option<DateTime<Utc>>,
    pub size: Option<i64>,
    /// `usenet` or `torrent`.
    pub protocol: String,
    pub indexer: Option<String>,
    pub indexer_flags: i32,
    pub release_type: Option<String>,
    pub message: Option<String>,
    pub source: Option<String>,
    pub torrent_info_hash: Option<String>,
}

/// A row to write; the date is now.
#[derive(Debug, Clone, PartialEq)]
pub struct NewBlocklist {
    pub series_id: i32,
    pub episode_ids: Vec<i32>,
    pub source_title: String,
    pub quality: Value,
    pub languages: Value,
    pub published_date: Option<DateTime<Utc>>,
    pub size: Option<i64>,
    pub protocol: String,
    pub indexer: Option<String>,
    pub indexer_flags: i32,
    pub release_type: Option<String>,
    pub message: Option<String>,
    pub source: Option<String>,
    pub torrent_info_hash: Option<String>,
}

impl NewBlocklist {
    /// Writes the row in the caller's transaction; the hash upper case.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<i32, sqlx::Error> {
        sqlx::query_scalar!(
            r#"
            INSERT INTO blocklist (series_id, episode_ids, source_title, quality, languages,
                                   published_date, size, protocol, indexer, indexer_flags,
                                   release_type, message, source, torrent_info_hash)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, upper($14))
            RETURNING id
            "#,
            self.series_id,
            &self.episode_ids,
            self.source_title,
            self.quality,
            self.languages,
            self.published_date,
            self.size,
            self.protocol,
            self.indexer,
            self.indexer_flags,
            self.release_type,
            self.message,
            self.source,
            self.torrent_info_hash,
        )
        .fetch_one(connection)
        .await
    }
}

/// One series' rows, for decisions (upstream queries by hash or title; a
/// series' blocklist is small enough to read whole once per run).
pub async fn series_blocklist(
    pool: &PgPool,
    series_id: i32,
) -> Result<Vec<BlocklistEntry>, sqlx::Error> {
    sqlx::query_as!(
        BlocklistEntry,
        r#"
        SELECT id, series_id, episode_ids, source_title, quality, languages, date, published_date,
               size, protocol, indexer, indexer_flags, release_type, message, source,
               torrent_info_hash
        FROM blocklist WHERE series_id = $1 ORDER BY id
        "#,
        series_id
    )
    .fetch_all(pool)
    .await
}

/// `seriesIds` and `protocols`; empty doesn't filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlocklistFilter {
    pub series_ids: Vec<i32>,
    pub protocols: Vec<String>,
}

/// Upstream's sort keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BlocklistSort {
    #[default]
    Date,
    Indexer,
    Quality,
    SeriesSortTitle,
    SourceTitle,
}

impl BlocklistSort {
    fn key(self) -> &'static str {
        match self {
            BlocklistSort::Date => "date",
            BlocklistSort::Indexer => "indexer",
            BlocklistSort::Quality => "quality",
            BlocklistSort::SeriesSortTitle => "series",
            BlocklistSort::SourceTitle => "sourceTitle",
        }
    }
}

pub async fn blocklist_count(pool: &PgPool, filter: &BlocklistFilter) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!" FROM blocklist
        WHERE (cardinality($1::int4[]) = 0 OR series_id = ANY($1))
          AND (cardinality($2::text[]) = 0 OR protocol = ANY($2))
        "#,
        &filter.series_ids,
        &filter.protocols,
    )
    .fetch_one(pool)
    .await
}

/// One page, sorted (then by id, for a stable order).
pub async fn blocklist_page(
    pool: &PgPool,
    filter: &BlocklistFilter,
    sort: BlocklistSort,
    ascending: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<BlocklistEntry>, sqlx::Error> {
    sqlx::query_as!(
        BlocklistEntry,
        r#"
        SELECT b.id, b.series_id, b.episode_ids, b.source_title, b.quality, b.languages, b.date,
               b.published_date, b.size, b.protocol, b.indexer, b.indexer_flags, b.release_type,
               b.message, b.source, b.torrent_info_hash
        FROM blocklist b JOIN series s ON s.id = b.series_id
        WHERE (cardinality($1::int4[]) = 0 OR b.series_id = ANY($1))
          AND (cardinality($2::text[]) = 0 OR b.protocol = ANY($2))
        ORDER BY
            CASE WHEN $3 = 'date' AND $4 THEN b.date END ASC,
            CASE WHEN $3 = 'date' AND NOT $4 THEN b.date END DESC,
            CASE WHEN $3 = 'indexer' AND $4 THEN b.indexer END ASC,
            CASE WHEN $3 = 'indexer' AND NOT $4 THEN b.indexer END DESC,
            CASE WHEN $3 = 'quality' AND $4 THEN (b.quality -> 'quality' ->> 'id')::int END ASC,
            CASE WHEN $3 = 'quality' AND NOT $4 THEN (b.quality -> 'quality' ->> 'id')::int END DESC,
            CASE WHEN $3 = 'series' AND $4 THEN s.sort_title END ASC,
            CASE WHEN $3 = 'series' AND NOT $4 THEN s.sort_title END DESC,
            CASE WHEN $3 = 'sourceTitle' AND $4 THEN b.source_title END ASC,
            CASE WHEN $3 = 'sourceTitle' AND NOT $4 THEN b.source_title END DESC,
            b.id
        LIMIT $5 OFFSET $6
        "#,
        &filter.series_ids,
        &filter.protocols,
        sort.key(),
        ascending,
        limit,
        offset,
    )
    .fetch_all(pool)
    .await
}

/// Deletes the rows; unknown ids are ignored, as upstream.
pub async fn delete_blocklist(pool: &PgPool, ids: &[i32]) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM blocklist WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(())
}

/// Whose blocklist `ClearBlocklist` empties: each upstream app's command
/// empties its own, so the API it was sent to decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlocklistLibrary {
    Series,
    Movies,
    Music,
}

/// `ClearBlocklist`: every row of one library's blocklist; how many.
pub async fn clear_blocklist(pool: &PgPool, library: BlocklistLibrary) -> Result<u64, sqlx::Error> {
    let done = match library {
        BlocklistLibrary::Series => sqlx::query!("DELETE FROM blocklist").execute(pool).await?,
        BlocklistLibrary::Movies => {
            sqlx::query!("DELETE FROM movie_blocklist")
                .execute(pool)
                .await?
        }
        BlocklistLibrary::Music => {
            sqlx::query!("DELETE FROM music_blocklist")
                .execute(pool)
                .await?
        }
    };
    Ok(done.rows_affected())
}

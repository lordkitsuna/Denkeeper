//! The movies' blocklist (Radarr's `Blocklist`; D135, D136): written when
//! a movie's download fails, read by decisions and the API.

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};

/// A stored blocklist row.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieBlocklistRow {
    pub id: i32,
    pub movie_id: i32,
    pub source_title: String,
    /// Radarr's quality id.
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    /// Radarr's language ids.
    pub languages: Vec<i32>,
    pub date: DateTime<Utc>,
    pub published_date: Option<DateTime<Utc>>,
    /// Bytes.
    pub size: Option<i64>,
    /// `usenet` or `torrent`.
    pub protocol: String,
    pub indexer: Option<String>,
    /// Radarr's `IndexerFlags` bits.
    pub indexer_flags: i32,
    pub message: Option<String>,
    pub torrent_info_hash: Option<String>,
}

/// A row to write; the date is now.
#[derive(Debug, Clone, PartialEq)]
pub struct NewMovieBlocklist {
    pub movie_id: i32,
    pub source_title: String,
    pub quality_id: i32,
    pub revision_version: i16,
    pub revision_real: i16,
    pub revision_is_repack: bool,
    pub languages: Vec<i32>,
    pub published_date: Option<DateTime<Utc>>,
    pub size: Option<i64>,
    pub protocol: String,
    pub indexer: Option<String>,
    pub indexer_flags: i32,
    pub message: Option<String>,
    pub torrent_info_hash: Option<String>,
}

impl NewMovieBlocklist {
    /// Writes the row in the caller's transaction; the hash upper case.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<i32, sqlx::Error> {
        sqlx::query_scalar!(
            r#"
            INSERT INTO movie_blocklist (movie_id, source_title, quality_id, revision_version,
                                         revision_real, revision_is_repack, languages,
                                         published_date, size, protocol, indexer, indexer_flags,
                                         message, torrent_info_hash)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, upper($14))
            RETURNING id
            "#,
            self.movie_id,
            self.source_title,
            self.quality_id,
            self.revision_version,
            self.revision_real,
            self.revision_is_repack,
            &self.languages,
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

/// One movie's rows, newest first (Radarr's `BlocklistedByMovie`); a
/// movie's blocklist is small enough for decisions to read whole.
pub async fn movie_blocklist_of(
    pool: &PgPool,
    movie_id: i32,
) -> Result<Vec<MovieBlocklistRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieBlocklistRow,
        r#"
        SELECT id, movie_id, source_title, quality_id, revision_version, revision_real,
               revision_is_repack, languages, date, published_date, size, protocol, indexer,
               indexer_flags, message, torrent_info_hash
        FROM movie_blocklist WHERE movie_id = $1 ORDER BY date DESC, id DESC
        "#,
        movie_id
    )
    .fetch_all(pool)
    .await
}

/// `movieIds` and `protocols`; empty doesn't filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovieBlocklistFilter {
    pub movie_ids: Vec<i32>,
    pub protocols: Vec<String>,
}

/// Radarr's sort keys for the blocklist.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MovieBlocklistSort {
    #[default]
    Date,
    Indexer,
    Languages,
    /// `movieMetadata.sortTitle`.
    SortTitle,
    Quality,
    SourceTitle,
}

impl MovieBlocklistSort {
    fn key(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Indexer => "indexer",
            Self::Languages => "languages",
            Self::SortTitle => "sortTitle",
            Self::Quality => "quality",
            Self::SourceTitle => "sourceTitle",
        }
    }
}

/// How many rows the filter keeps.
pub async fn movie_blocklist_count(
    pool: &PgPool,
    filter: &MovieBlocklistFilter,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!" FROM movie_blocklist
        WHERE (cardinality($1::int4[]) = 0 OR movie_id = ANY($1))
          AND (cardinality($2::text[]) = 0 OR protocol = ANY($2))
        "#,
        &filter.movie_ids,
        &filter.protocols,
    )
    .fetch_one(pool)
    .await
}

/// One page, sorted (then by id, for a stable order).
pub async fn movie_blocklist_page(
    pool: &PgPool,
    filter: &MovieBlocklistFilter,
    sort: MovieBlocklistSort,
    ascending: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<MovieBlocklistRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieBlocklistRow,
        r#"
        SELECT b.id, b.movie_id, b.source_title, b.quality_id, b.revision_version,
               b.revision_real, b.revision_is_repack, b.languages, b.date, b.published_date,
               b.size, b.protocol, b.indexer, b.indexer_flags, b.message, b.torrent_info_hash
        FROM movie_blocklist b JOIN movies m ON m.id = b.movie_id
        WHERE (cardinality($1::int4[]) = 0 OR b.movie_id = ANY($1))
          AND (cardinality($2::text[]) = 0 OR b.protocol = ANY($2))
        ORDER BY
            CASE WHEN $3 = 'date' AND $4 THEN b.date END ASC,
            CASE WHEN $3 = 'date' AND NOT $4 THEN b.date END DESC,
            CASE WHEN $3 = 'indexer' AND $4 THEN b.indexer END ASC,
            CASE WHEN $3 = 'indexer' AND NOT $4 THEN b.indexer END DESC,
            CASE WHEN $3 = 'languages' AND $4 THEN b.languages END ASC,
            CASE WHEN $3 = 'languages' AND NOT $4 THEN b.languages END DESC,
            CASE WHEN $3 = 'sortTitle' AND $4 THEN m.sort_title END ASC,
            CASE WHEN $3 = 'sortTitle' AND NOT $4 THEN m.sort_title END DESC,
            CASE WHEN $3 = 'quality' AND $4 THEN b.quality_id END ASC,
            CASE WHEN $3 = 'quality' AND NOT $4 THEN b.quality_id END DESC,
            CASE WHEN $3 = 'sourceTitle' AND $4 THEN b.source_title END ASC,
            CASE WHEN $3 = 'sourceTitle' AND NOT $4 THEN b.source_title END DESC,
            b.id
        LIMIT $5 OFFSET $6
        "#,
        &filter.movie_ids,
        &filter.protocols,
        sort.key(),
        ascending,
        limit,
        offset,
    )
    .fetch_all(pool)
    .await
}

/// Deletes the rows; unknown ids are ignored, as Radarr.
pub async fn delete_movie_blocklist(pool: &PgPool, ids: &[i32]) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM movie_blocklist WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(())
}

//! History rows: one per episode and event.

use chrono::DateTime;
use chrono::Utc;
use serde_json::Value;
use sqlx::PgConnection;
use sqlx::PgPool;

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    pub id: i32,
    pub series_id: i32,
    pub episode_id: i32,
    pub source_title: String,
    /// API v5 `QualityModel`.
    pub quality: Value,
    /// API v5 `Language` list.
    pub languages: Value,
    pub date: DateTime<Utc>,
    /// API v5's `EpisodeHistoryEventType`.
    pub event_type: String,
    pub download_id: Option<String>,
    /// Upstream's string dictionary, camelCase keys.
    pub data: Value,
}

/// One event for several episodes: a row per episode.
#[derive(Debug, Clone, PartialEq)]
pub struct NewHistory {
    pub series_id: i32,
    pub episode_ids: Vec<i32>,
    pub source_title: String,
    pub quality: Value,
    pub languages: Value,
    pub event_type: &'static str,
    pub download_id: Option<String>,
    pub data: Value,
}

impl NewHistory {
    /// Writes the rows in the caller's transaction.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            r#"
            INSERT INTO history (series_id, episode_id, source_title, quality, languages, event_type,
                                 download_id, data)
            SELECT $1, episode, $3, $4, $5, $6, $7, $8 FROM unnest($2::int4[]) AS episode
            "#,
            self.series_id,
            &self.episode_ids,
            self.source_title,
            self.quality,
            self.languages,
            self.event_type,
            self.download_id,
            self.data,
        )
        .execute(connection)
        .await?;
        Ok(())
    }
}

/// Which rows to read; empty or `None` fields don't filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryFilter {
    pub event_types: Vec<String>,
    pub episode_id: Option<i32>,
    pub download_id: Option<String>,
    pub series_ids: Vec<i32>,
}

/// A page of rows, newest first unless `oldest_first`.
pub async fn history(
    pool: &PgPool,
    filter: &HistoryFilter,
    oldest_first: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT id, series_id, episode_id, source_title, quality, languages, date, event_type,
               download_id, data
        FROM history
        WHERE (cardinality($1::text[]) = 0 OR event_type = ANY($1))
          AND ($2::int4 IS NULL OR episode_id = $2)
          AND ($3::text IS NULL OR download_id = $3)
          AND (cardinality($4::int4[]) = 0 OR series_id = ANY($4))
        ORDER BY CASE WHEN $5 THEN date END ASC, CASE WHEN NOT $5 THEN date END DESC, id DESC
        LIMIT $6 OFFSET $7
        "#,
        &filter.event_types,
        filter.episode_id,
        filter.download_id,
        &filter.series_ids,
        oldest_first,
        limit,
        offset,
    )
    .fetch_all(pool)
    .await
}

pub async fn history_count(pool: &PgPool, filter: &HistoryFilter) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!" FROM history
        WHERE (cardinality($1::text[]) = 0 OR event_type = ANY($1))
          AND ($2::int4 IS NULL OR episode_id = $2)
          AND ($3::text IS NULL OR download_id = $3)
          AND (cardinality($4::int4[]) = 0 OR series_id = ANY($4))
        "#,
        &filter.event_types,
        filter.episode_id,
        filter.download_id,
        &filter.series_ids,
    )
    .fetch_one(pool)
    .await
}

/// Rows since `date`, oldest first (upstream's `Since`).
pub async fn history_since(
    pool: &PgPool,
    date: DateTime<Utc>,
    event_type: Option<&str>,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT id, series_id, episode_id, source_title, quality, languages, date, event_type,
               download_id, data
        FROM history
        WHERE date >= $1 AND ($2::text IS NULL OR event_type = $2)
        ORDER BY date, id
        "#,
        date,
        event_type,
    )
    .fetch_all(pool)
    .await
}

/// An episode's most recent history event (upstream's `MostRecentForEpisode`).
#[derive(Debug, Clone, PartialEq)]
pub struct LatestEvent {
    pub episode_id: i32,
    pub event_type: String,
    pub date: DateTime<Utc>,
    /// API v5 `QualityModel` JSON.
    pub quality: Value,
    pub source_title: String,
    pub data: Value,
}

/// Each episode of the series with history, by its latest event.
pub async fn latest_events(pool: &PgPool, series_id: i32) -> Result<Vec<LatestEvent>, sqlx::Error> {
    sqlx::query_as!(
        LatestEvent,
        r#"
        SELECT DISTINCT ON (episode_id) episode_id, event_type, date, quality, source_title, data
        FROM history
        WHERE series_id = $1
        ORDER BY episode_id, date DESC, id DESC
        "#,
        series_id
    )
    .fetch_all(pool)
    .await
}

pub async fn history_entry(pool: &PgPool, id: i32) -> Result<Option<HistoryEntry>, sqlx::Error> {
    sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT id, series_id, episode_id, source_title, quality, languages, date, event_type,
               download_id, data
        FROM history WHERE id = $1
        "#,
        id
    )
    .fetch_optional(pool)
    .await
}

/// A download's `grabbed` rows, newest first (upstream's
/// `GetGrabbedHistory`).
pub async fn grabbed_history(
    pool: &PgPool,
    download_id: &str,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT id, series_id, episode_id, source_title, quality, languages, date, event_type,
               download_id, data
        FROM history WHERE download_id = $1 AND event_type = 'grabbed'
        ORDER BY date DESC, id DESC
        "#,
        download_id
    )
    .fetch_all(pool)
    .await
}

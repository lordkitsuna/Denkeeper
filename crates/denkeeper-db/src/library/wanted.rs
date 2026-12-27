//! Upstream's Wanted lists (`wanted/missing`, `wanted/cutoff`;
//! `EpisodeRepository.EpisodesWithoutFiles`, `EpisodeCutoffService`):
//! filtered, sorted and paged in SQL over episodes the display ordering
//! numbers (D16, D34). Which qualities are below a profile's cutoff is the
//! caller's to say (`CutoffQualities`).

use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// Upstream's filters other than missing/cutoff themselves; empty lists
/// don't filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WantedFilter {
    /// Episode and series both monitored (`true`), or not both.
    pub monitored: bool,
    /// Season 0 too.
    pub include_specials: bool,
    pub series_ids: Vec<i32>,
    pub quality_profile_ids: Vec<i32>,
    /// Stored series types (`standard`, `daily`, `anime`), lower case.
    pub series_types: Vec<String>,
    /// File quality ids (cutoff unmet only).
    pub qualities: Vec<i32>,
    /// Tag ids: series carrying any of them (upstream's `seriesTags`).
    pub series_tags: Vec<i32>,
}

/// Upstream's sort keys (`Quality` only for cutoff unmet). Ties go by
/// episode id, in the same direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WantedSort {
    /// `episodes.airDateUtc`.
    AiredAt,
    /// `episodes.lastSearchTime`.
    LastSearchTime,
    /// `series.sortTitle`, then air time.
    SeriesSortTitle,
    /// The file quality's rank in its profile.
    Quality,
}

impl WantedSort {
    fn key(self) -> &'static str {
        match self {
            WantedSort::AiredAt => "aired",
            WantedSort::LastSearchTime => "searched",
            WantedSort::SeriesSortTitle => "series",
            WantedSort::Quality => "quality",
        }
    }
}

/// The `(profile, quality)` pairs below the profile's cutoff, with the
/// quality's rank in that profile for the `Quality` sort: three columns of
/// one table, row by row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CutoffQualities {
    pub profile_ids: Vec<i32>,
    pub quality_ids: Vec<i32>,
    pub ranks: Vec<i32>,
}

/// Which page, in which order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WantedOrder {
    pub sort: WantedSort,
    pub descending: bool,
    pub limit: i64,
    pub offset: i64,
}

/// A page of episode ids, in order, and how many match in all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WantedPage {
    pub total: i64,
    pub episode_ids: Vec<i32>,
}

/// Missing: numbered episodes no file holds that finished airing by `now`
/// (upstream's `AirDateUtc + Series.Runtime <= now`).
///
/// Two statements: the count, and the page, which walks the
/// `episodes_missing` index in air order and stops at the page's end
/// (counting in the same statement would sort every match).
pub async fn missing_page(
    pool: &PgPool,
    filter: &WantedFilter,
    order: WantedOrder,
    now: DateTime<Utc>,
) -> Result<WantedPage, sqlx::Error> {
    let total = sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!"
        FROM episodes e
        JOIN series s ON s.id = e.series_id
        WHERE e.episode_file_id IS NULL AND e.display_season_number IS NOT NULL
          -- The first test can use the index; the second is upstream's rule.
          AND e.aired_at <= $1
          AND e.aired_at + make_interval(mins => coalesce(s.runtime, 0)) <= $1
          AND (e.monitored AND s.monitored) = $2
          AND ($3 OR e.display_season_number >= 1)
          AND (cardinality($4::int4[]) = 0 OR e.series_id = ANY($4))
          AND (cardinality($5::int4[]) = 0 OR s.quality_profile_id = ANY($5))
          AND (cardinality($6::text[]) = 0 OR s.series_type = ANY($6))
          AND (cardinality($7::int4[]) = 0 OR EXISTS (
              SELECT 1 FROM series_tags st WHERE st.series_id = s.id AND st.tag_id = ANY($7)))
        "#,
        now,
        filter.monitored,
        filter.include_specials,
        &filter.series_ids,
        &filter.quality_profile_ids,
        &filter.series_types,
        &filter.series_tags,
    )
    .fetch_one(pool)
    .await?;
    let episode_ids = sqlx::query_scalar!(
        r#"
        SELECT e.id
        FROM episodes e
        JOIN series s ON s.id = e.series_id
        WHERE e.episode_file_id IS NULL AND e.display_season_number IS NOT NULL
          -- The first test can use the index; the second is upstream's rule.
          AND e.aired_at <= $1
          AND e.aired_at + make_interval(mins => coalesce(s.runtime, 0)) <= $1
          AND (e.monitored AND s.monitored) = $2
          AND ($3 OR e.display_season_number >= 1)
          AND (cardinality($4::int4[]) = 0 OR e.series_id = ANY($4))
          AND (cardinality($5::int4[]) = 0 OR s.quality_profile_id = ANY($5))
          AND (cardinality($6::text[]) = 0 OR s.series_type = ANY($6))
          AND (cardinality($7::int4[]) = 0 OR EXISTS (
              SELECT 1 FROM series_tags st WHERE st.series_id = s.id AND st.tag_id = ANY($7)))
        ORDER BY
            CASE WHEN $8 = 'searched' AND NOT $9 THEN e.last_search_time END ASC NULLS FIRST,
            CASE WHEN $8 = 'searched' AND $9 THEN e.last_search_time END DESC NULLS LAST,
            CASE WHEN $8 = 'series' AND NOT $9 THEN s.sort_title COLLATE "C" END ASC,
            CASE WHEN $8 = 'series' AND $9 THEN s.sort_title COLLATE "C" END DESC,
            CASE WHEN $8 <> 'searched' AND NOT $9 THEN e.aired_at END ASC,
            CASE WHEN $8 <> 'searched' AND $9 THEN e.aired_at END DESC,
            CASE WHEN NOT $9 THEN e.id END ASC,
            CASE WHEN $9 THEN e.id END DESC
        LIMIT $10 OFFSET $11
        "#,
        now,
        filter.monitored,
        filter.include_specials,
        &filter.series_ids,
        &filter.quality_profile_ids,
        &filter.series_types,
        &filter.series_tags,
        order.sort.key(),
        order.descending,
        order.limit,
        order.offset,
    )
    .fetch_all(pool)
    .await?;
    Ok(WantedPage { total, episode_ids })
}

/// Cutoff unmet: numbered episodes whose file's quality is below its
/// series' profile cutoff (`below`). Upstream leaves specials out.
///
/// One statement, the total counted over the window: as two statements,
/// the planner multiplies rows through the `below` join and sorts them all
/// for the page (docs/db-performance.md, 10e).
pub async fn cutoff_page(
    pool: &PgPool,
    filter: &WantedFilter,
    below: &CutoffQualities,
    order: WantedOrder,
) -> Result<WantedPage, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT e.id, count(*) OVER () AS "total!"
        FROM episodes e
        JOIN series s ON s.id = e.series_id
        JOIN unnest($1::int4[], $2::int4[], $3::int4[]) AS below (profile_id, quality_id, rank)
          ON below.profile_id = s.quality_profile_id
         AND below.quality_id = e.episode_file_quality_id
        WHERE e.episode_file_quality_id IS NOT NULL AND e.display_season_number >= 1
          AND (e.monitored AND s.monitored) = $4
          AND (cardinality($5::int4[]) = 0 OR e.series_id = ANY($5))
          AND (cardinality($6::int4[]) = 0 OR s.quality_profile_id = ANY($6))
          AND (cardinality($7::text[]) = 0 OR s.series_type = ANY($7))
          AND (cardinality($8::int4[]) = 0 OR e.episode_file_quality_id = ANY($8))
          AND (cardinality($9::int4[]) = 0 OR EXISTS (
              SELECT 1 FROM series_tags st WHERE st.series_id = s.id AND st.tag_id = ANY($9)))
        ORDER BY
            CASE WHEN $10 = 'searched' AND NOT $11 THEN e.last_search_time END ASC NULLS FIRST,
            CASE WHEN $10 = 'searched' AND $11 THEN e.last_search_time END DESC NULLS LAST,
            CASE WHEN $10 = 'series' AND NOT $11 THEN s.sort_title COLLATE "C" END ASC,
            CASE WHEN $10 = 'series' AND $11 THEN s.sort_title COLLATE "C" END DESC,
            CASE WHEN $10 = 'quality' AND NOT $11 THEN below.rank END ASC,
            CASE WHEN $10 = 'quality' AND $11 THEN below.rank END DESC,
            CASE WHEN $10 IN ('aired', 'series') AND NOT $11 THEN e.aired_at END ASC NULLS FIRST,
            CASE WHEN $10 IN ('aired', 'series') AND $11 THEN e.aired_at END DESC NULLS LAST,
            CASE WHEN NOT $11 THEN e.id END ASC,
            CASE WHEN $11 THEN e.id END DESC
        LIMIT $12 OFFSET $13
        "#,
        &below.profile_ids,
        &below.quality_ids,
        &below.ranks,
        filter.monitored,
        &filter.series_ids,
        &filter.quality_profile_ids,
        &filter.series_types,
        &filter.qualities,
        &filter.series_tags,
        order.sort.key(),
        order.descending,
        order.limit,
        order.offset,
    )
    .fetch_all(pool)
    .await?;
    let mut total = rows.first().map_or(0, |row| row.total);
    if rows.is_empty() && order.offset > 0 {
        // Past the end: no row carries the total, so count.
        total = Box::pin(cutoff_page(
            pool,
            filter,
            below,
            WantedOrder {
                limit: 1,
                offset: 0,
                ..order
            },
        ))
        .await?
        .total;
    }
    Ok(WantedPage {
        total,
        episode_ids: rows.into_iter().map(|row| row.id).collect(),
    })
}

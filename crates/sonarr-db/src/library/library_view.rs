//! Read views for the API: series, seasons, statistics, season types and
//! episodes as API v5 shows them (numbers from the display ordering, D14).
//!
//! Every query takes an optional list of series ids and answers for all of them
//! at once, so listing the whole library is a fixed number of queries.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use sqlx::PgPool;

use crate::library::series::{SeriesStatus, SeriesType};

/// A series with everything `SeriesResource` needs from its own row.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesView {
    pub id: i32,
    pub title: String,
    pub sort_title: String,
    pub clean_title: String,
    pub original_title: Option<String>,
    pub title_slug: String,
    pub status: SeriesStatus,
    pub overview: Option<String>,
    pub network: Option<String>,
    pub air_time: Option<String>,
    pub year: Option<i32>,
    pub runtime: Option<i32>,
    pub first_aired: Option<NaiveDate>,
    pub last_aired: Option<NaiveDate>,
    pub certification: Option<String>,
    pub genres: Vec<String>,
    pub original_country: Option<String>,
    pub original_language: Option<String>,
    /// API v5 `MediaCover` objects, stored in that shape.
    pub images: Value,
    pub ratings: Option<Value>,
    pub path: String,
    /// The longest root folder holding `path`; see [`SeriesView::root_folder_path`].
    pub root_folder: Option<String>,
    pub series_type: SeriesType,
    pub season_folder: bool,
    pub monitored: bool,
    /// `all` or `none`.
    pub monitor_new_items: String,
    pub use_scene_numbering: bool,
    pub quality_profile_id: i32,
    pub added: DateTime<Utc>,
    pub tags: Vec<i32>,
    /// The display ordering's kind (v5 `seasonType`), if one is set.
    pub season_type: Option<String>,
    pub tmdb_id: Option<String>,
    pub tvdb_id: Option<String>,
    pub imdb_id: Option<String>,
    pub tvrage_id: Option<String>,
    pub tvmaze_id: Option<String>,
    pub mal_ids: Vec<String>,
    pub anilist_ids: Vec<String>,
}

/// A season of a series' display ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeasonView {
    pub series_id: i32,
    pub season_number: i32,
    pub title: Option<String>,
    pub monitored: bool,
}

/// Upstream's per-season statistics (`SeriesStatisticsRepository`), over the
/// episodes the display ordering numbers. Air dates stand in for upstream's
/// air times, which TMDB doesn't have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeasonStatistics {
    pub series_id: i32,
    pub season_number: i32,
    pub total_episode_count: i64,
    /// Monitored and aired, or with a file.
    pub episode_count: i64,
    /// Episodes that have a file (not files).
    pub episode_file_count: i64,
    pub monitored_episode_count: i64,
    /// Bytes, each file counted once even when it holds several episodes.
    pub size_on_disk: i64,
    pub next_airing: Option<NaiveDate>,
    pub previous_airing: Option<NaiveDate>,
    pub last_aired: Option<NaiveDate>,
    pub release_groups: Vec<String>,
}

/// One of a series' orderings, as v5's `SeasonTypeResource`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeasonTypeView {
    pub series_id: i32,
    pub name: String,
    pub kind: String,
    pub season_numbers: Vec<i32>,
    pub episode_count: i64,
}

/// An episode as v5's `EpisodeResource` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeView {
    pub id: i32,
    pub series_id: i32,
    pub title: Option<String>,
    pub overview: Option<String>,
    pub air_date: Option<NaiveDate>,
    pub air_date_utc: Option<DateTime<Utc>>,
    pub runtime: Option<i32>,
    pub finale_type: Option<String>,
    pub monitored: bool,
    pub last_search_time: Option<DateTime<Utc>>,
    pub season_number: i32,
    pub episode_number: i32,
    /// From an absolute ordering when the series has one, else the display one.
    pub absolute_number: Option<i32>,
    pub tvdb_id: Option<String>,
    pub episode_file_id: Option<i32>,
}

impl EpisodeView {
    /// When the episode airs: the UTC air time, else the start of its air
    /// date in UTC. TMDB gives dates without times, so most episodes only
    /// have the date; decisions about airing use this (D25).
    #[must_use]
    pub fn aired_at(&self) -> Option<DateTime<Utc>> {
        self.air_date_utc.or_else(|| {
            self.air_date
                .and_then(|date| date.and_hms_opt(0, 0, 0))
                .map(|start| start.and_utc())
        })
    }
}

/// Which episodes to show; `None` fields don't filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeFilter {
    pub series_ids: Option<Vec<i32>>,
    /// In the display ordering.
    pub season_number: Option<i32>,
    pub episode_ids: Option<Vec<i32>>,
    pub episode_file_id: Option<i32>,
}

/// Series in sort-title order; all of them when `series_ids` is `None`.
pub async fn series_views(
    pool: &PgPool,
    series_ids: Option<&[i32]>,
) -> Result<Vec<SeriesView>, sqlx::Error> {
    sqlx::query_as!(
        SeriesView,
        r#"
        SELECT s.id, s.title, s.sort_title, s.clean_title, s.original_title, s.title_slug,
               s.status AS "status: SeriesStatus", s.overview, s.network, s.air_time, s.year, s.runtime,
               s.first_aired, s.last_aired, s.certification, s.genres, s.original_country,
               s.original_language, s.images, s.ratings, s.path,
               (SELECT r.path FROM root_folders r WHERE starts_with(s.path, r.path || '/')
                ORDER BY length(r.path) DESC LIMIT 1) AS root_folder,
               s.series_type AS "series_type: SeriesType", s.season_folder, s.monitored,
               s.monitor_new_items, s.use_scene_numbering, s.quality_profile_id, s.added,
               array(SELECT t.tag_id FROM series_tags t WHERE t.series_id = s.id ORDER BY t.tag_id)
                   AS "tags!",
               (SELECT o.kind FROM orderings o WHERE o.series_id = s.id AND o.is_display) AS season_type,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tmdb') AS tmdb_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tvdb') AS tvdb_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'imdb') AS imdb_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tvrage') AS tvrage_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tvmaze') AS tvmaze_id,
               array(SELECT x.external_id FROM series_external_ids x
                     WHERE x.series_id = s.id AND x.provider = 'mal' ORDER BY x.external_id) AS "mal_ids!",
               array(SELECT x.external_id FROM series_external_ids x
                     WHERE x.series_id = s.id AND x.provider = 'anilist' ORDER BY x.external_id) AS "anilist_ids!"
        FROM series s
        WHERE $1::int4[] IS NULL OR s.id = ANY($1)
        ORDER BY s.sort_title, s.id
        "#,
        series_ids as Option<&[i32]>,
    )
    .fetch_all(pool)
    .await
}

impl SeriesView {
    /// Upstream's `GetBestRootFolderPath`: the root folder holding the series,
    /// else the folder the series folder is in.
    #[must_use]
    pub fn root_folder_path(&self) -> String {
        if let Some(root) = &self.root_folder {
            return root.clone();
        }
        let trimmed = self.path.trim_end_matches('/');
        match trimmed.rfind('/') {
            Some(0) => "/".to_owned(),
            Some(index) => trimmed[..index].to_owned(),
            None => String::new(),
        }
    }
}

/// Seasons of each series' display ordering.
pub async fn season_views(
    pool: &PgPool,
    series_ids: Option<&[i32]>,
) -> Result<Vec<SeasonView>, sqlx::Error> {
    sqlx::query_as!(
        SeasonView,
        r#"
        SELECT o.series_id, s.season_number, s.title, s.monitored
        FROM ordering_seasons s
        JOIN orderings o ON o.id = s.ordering_id AND o.is_display
        WHERE $1::int4[] IS NULL OR o.series_id = ANY($1)
        ORDER BY o.series_id, s.season_number
        "#,
        series_ids as Option<&[i32]>,
    )
    .fetch_all(pool)
    .await
}

/// Per-season statistics; `today` decides what has aired.
pub async fn season_statistics(
    pool: &PgPool,
    series_ids: Option<&[i32]>,
    today: NaiveDate,
) -> Result<Vec<SeasonStatistics>, sqlx::Error> {
    sqlx::query_as!(
        SeasonStatistics,
        r#"
        WITH shown AS (
            SELECT e.series_id, e.monitored, e.air_date, entry.season_number,
                   file.id AS file_id, file.size, file.release_group,
                   row_number() OVER (PARTITION BY e.series_id, entry.season_number, file.id) = 1
                       AS first_of_file
            FROM episodes e
            JOIN LATERAL (
                SELECT oe.season_number FROM ordering_entries oe
                JOIN orderings o ON o.id = oe.ordering_id AND o.is_display
                WHERE oe.episode_id = e.id
                ORDER BY oe.part LIMIT 1
            ) entry ON true
            LEFT JOIN LATERAL (
                SELECT f.id, f.size, f.release_group FROM episode_file_coverage c
                JOIN episode_files f ON f.id = c.episode_file_id
                WHERE c.episode_id = e.id
                ORDER BY c.part LIMIT 1
            ) file ON true
            WHERE $1::int4[] IS NULL OR e.series_id = ANY($1)
        )
        SELECT series_id AS "series_id!", season_number AS "season_number!",
               count(*) AS "total_episode_count!",
               count(*) FILTER (WHERE (monitored AND air_date <= $2) OR file_id IS NOT NULL)
                   AS "episode_count!",
               count(*) FILTER (WHERE file_id IS NOT NULL) AS "episode_file_count!",
               count(*) FILTER (WHERE monitored) AS "monitored_episode_count!",
               coalesce(sum(size) FILTER (WHERE file_id IS NOT NULL AND first_of_file), 0)::int8
                   AS "size_on_disk!",
               min(air_date) FILTER (WHERE monitored AND air_date >= $2) AS next_airing,
               max(air_date) FILTER (WHERE monitored AND air_date < $2) AS previous_airing,
               max(air_date) AS last_aired,
               coalesce(array_agg(DISTINCT release_group) FILTER (WHERE release_group IS NOT NULL),
                        '{}') AS "release_groups!"
        FROM shown
        GROUP BY series_id, season_number
        ORDER BY series_id, season_number
        "#,
        series_ids as Option<&[i32]>,
        today,
    )
    .fetch_all(pool)
    .await
}

/// Every ordering of each series, as v5 season types.
pub async fn season_type_views(
    pool: &PgPool,
    series_ids: Option<&[i32]>,
) -> Result<Vec<SeasonTypeView>, sqlx::Error> {
    sqlx::query_as!(
        SeasonTypeView,
        r#"
        SELECT o.series_id, o.name, o.kind,
               coalesce(array_agg(DISTINCT oe.season_number ORDER BY oe.season_number)
                        FILTER (WHERE oe.season_number IS NOT NULL), '{}') AS "season_numbers!",
               count(DISTINCT oe.episode_id) AS "episode_count!"
        FROM orderings o
        LEFT JOIN ordering_entries oe ON oe.ordering_id = o.id
        WHERE $1::int4[] IS NULL OR o.series_id = ANY($1)
        GROUP BY o.series_id, o.id
        ORDER BY o.series_id, o.id
        "#,
        series_ids as Option<&[i32]>,
    )
    .fetch_all(pool)
    .await
}

/// Episodes matching `filter`, in display order. Episodes the display ordering
/// doesn't number are left out: v5's season and episode numbers can't be empty
/// (D16).
pub async fn episode_views(
    pool: &PgPool,
    filter: &EpisodeFilter,
) -> Result<Vec<EpisodeView>, sqlx::Error> {
    sqlx::query_as!(
        EpisodeView,
        r#"
        SELECT e.id, e.series_id, e.title, e.overview, e.air_date, e.air_date_utc, e.runtime,
               e.finale_type, e.monitored, e.last_search_time,
               shown.season_number, shown.episode_number,
               coalesce(absolute.absolute_number, shown.absolute_number) AS absolute_number,
               (SELECT x.external_id FROM episode_external_ids x
                WHERE x.episode_id = e.id AND x.provider = 'tvdb') AS tvdb_id,
               file.episode_file_id AS "episode_file_id?"
        FROM episodes e
        JOIN LATERAL (
            SELECT oe.season_number, oe.episode_number, oe.absolute_number
            FROM ordering_entries oe
            JOIN orderings o ON o.id = oe.ordering_id AND o.is_display
            WHERE oe.episode_id = e.id
            ORDER BY oe.part LIMIT 1
        ) shown ON true
        LEFT JOIN LATERAL (
            SELECT oe.absolute_number FROM ordering_entries oe
            JOIN orderings o ON o.id = oe.ordering_id AND o.kind = 'absolute'
            WHERE oe.episode_id = e.id AND oe.absolute_number IS NOT NULL
            ORDER BY o.id, oe.part LIMIT 1
        ) absolute ON true
        LEFT JOIN LATERAL (
            SELECT c.episode_file_id FROM episode_file_coverage c
            WHERE c.episode_id = e.id
            ORDER BY c.part LIMIT 1
        ) file ON true
        WHERE ($1::int4[] IS NULL OR e.series_id = ANY($1))
          AND ($2::int4 IS NULL OR shown.season_number = $2)
          AND ($3::int4[] IS NULL OR e.id = ANY($3))
          AND ($4::int4 IS NULL OR file.episode_file_id = $4)
        ORDER BY e.series_id, shown.season_number, shown.episode_number, e.id
        "#,
        filter.series_ids.as_deref() as Option<&[i32]>,
        filter.season_number,
        filter.episode_ids.as_deref() as Option<&[i32]>,
        filter.episode_file_id,
    )
    .fetch_all(pool)
    .await
}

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
    /// Where a `MoveSeries` command is moving the series (D49).
    pub pending_path: Option<String>,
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
    /// Upstream's `Actor`s: `name`, `character`, `images` (D73).
    pub actors: Value,
    /// Upstream's `AlternateTitleResource`s: `title`, `sceneSeasonNumber`
    /// (XEM's names, D79).
    pub alternate_titles: Value,
}

/// A season of a series' display ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeasonView {
    pub series_id: i32,
    pub season_number: i32,
    pub title: Option<String>,
    pub monitored: bool,
    /// API v5 `MediaCover`s: the season's poster (D73).
    pub images: Value,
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
    pub tmdb_id: Option<String>,
    pub episode_file_id: Option<i32>,
    /// API v5 `MediaCover`s: TMDB's still as a `screenshot` (D73).
    pub images: Value,
    /// API v5 `Ratings` (`votes`, `value`).
    pub ratings: Option<Value>,
    /// XEM's scene numbers, mapped or extrapolated (D77).
    pub scene_season_number: Option<i32>,
    pub scene_episode_number: Option<i32>,
    pub scene_absolute_number: Option<i32>,
    /// Upstream's `UnverifiedSceneNumbering`: extrapolated.
    pub unverified_scene_numbering: bool,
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
               s.original_language, s.images, s.ratings, s.path, s.pending_path,
               (SELECT r.path FROM root_folders r
                WHERE r.library = 'series' AND starts_with(s.path, r.path || '/')
                ORDER BY length(r.path) DESC LIMIT 1) AS root_folder,
               s.series_type AS "series_type: SeriesType", s.season_folder, s.monitored,
               s.monitor_new_items, s.use_scene_numbering, s.quality_profile_id, s.added,
               coalesce(t.tags, '{}') AS "tags!",
               o.kind AS "season_type?",
               x.tmdb_id, x.tvdb_id, x.imdb_id, x.tvrage_id, x.tvmaze_id,
               coalesce(x.mal_ids, '{}') AS "mal_ids!",
               coalesce(x.anilist_ids, '{}') AS "anilist_ids!",
               s.actors,
               coalesce((SELECT jsonb_agg(jsonb_build_object(
                             'title', a.title, 'sceneSeasonNumber', a.scene_season_number)
                             ORDER BY a.id)
                         FROM alternate_titles a WHERE a.series_id = s.id), '[]'::jsonb)
                   AS "alternate_titles!"
        FROM series s
        -- Grouped once each rather than looked up per series (D34).
        LEFT JOIN (
            SELECT series_id, array_agg(tag_id ORDER BY tag_id) AS tags
            FROM series_tags
            WHERE $1::int4[] IS NULL OR series_id = ANY($1)
            GROUP BY series_id
        ) t ON t.series_id = s.id
        LEFT JOIN orderings o ON o.series_id = s.id AND o.is_display
        LEFT JOIN (
            SELECT series_id,
                   min(external_id) FILTER (WHERE provider = 'tmdb') AS tmdb_id,
                   min(external_id) FILTER (WHERE provider = 'tvdb') AS tvdb_id,
                   min(external_id) FILTER (WHERE provider = 'imdb') AS imdb_id,
                   min(external_id) FILTER (WHERE provider = 'tvrage') AS tvrage_id,
                   min(external_id) FILTER (WHERE provider = 'tvmaze') AS tvmaze_id,
                   array_agg(external_id ORDER BY external_id) FILTER (WHERE provider = 'mal')
                       AS mal_ids,
                   array_agg(external_id ORDER BY external_id) FILTER (WHERE provider = 'anilist')
                       AS anilist_ids
            FROM series_external_ids
            WHERE $1::int4[] IS NULL OR series_id = ANY($1)
            GROUP BY series_id
        ) x ON x.series_id = s.id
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
        SELECT o.series_id, s.season_number, s.title, s.monitored, s.images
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
        SELECT st.series_id, st.season_number,
               st.total_episode_count::int8 AS "total_episode_count!",
               -- Monitored and aired by today, or with a file.
               (st.episode_file_count + st.monitored_unfiled_dated
                - coalesce(later.monitored_unfiled, 0))::int8 AS "episode_count!",
               st.episode_file_count::int8 AS "episode_file_count!",
               st.monitored_episode_count::int8 AS "monitored_episode_count!",
               st.size_on_disk AS "size_on_disk!",
               later.next_airing,
               CASE WHEN st.last_monitored_air_date < $2 THEN st.last_monitored_air_date
                    ELSE (SELECT max(e.air_date) FROM episodes e
                          WHERE e.series_id = st.series_id
                            AND e.display_season_number = st.season_number
                            AND e.monitored AND e.air_date < $2)
               END AS previous_airing,
               st.last_aired,
               st.release_groups
        FROM season_statistics st
        -- What depends on today comes from the episodes airing after it,
        -- which the air date index finds (migration 21).
        LEFT JOIN (
            SELECT e.series_id, e.display_season_number AS season_number,
                   count(*) FILTER (WHERE e.monitored AND e.episode_file_id IS NULL
                                    AND e.air_date > $2) AS monitored_unfiled,
                   min(e.air_date) FILTER (WHERE e.monitored) AS next_airing
            FROM episodes e
            WHERE e.air_date >= $2 AND e.display_season_number IS NOT NULL
              AND ($1::int4[] IS NULL OR e.series_id = ANY($1))
            GROUP BY e.series_id, e.display_season_number
        ) later ON later.series_id = st.series_id AND later.season_number = st.season_number
        WHERE $1::int4[] IS NULL OR st.series_id = ANY($1)
        ORDER BY st.series_id, st.season_number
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
               coalesce(st.season_numbers, '{}') AS "season_numbers!",
               coalesce(st.episode_count, 0)::int8 AS "episode_count!"
        FROM orderings o
        LEFT JOIN ordering_statistics st ON st.ordering_id = o.id
        WHERE $1::int4[] IS NULL OR o.series_id = ANY($1)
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
               e.display_season_number AS "season_number!",
               e.display_episode_number AS "episode_number!",
               e.display_absolute_number AS absolute_number,
               (SELECT x.external_id FROM episode_external_ids x
                WHERE x.episode_id = e.id AND x.provider = 'tvdb') AS tvdb_id,
               (SELECT x.external_id FROM episode_external_ids x
                WHERE x.episode_id = e.id AND x.provider = 'tmdb') AS tmdb_id,
               e.episode_file_id, e.images, e.ratings,
               scene.season_number AS "scene_season_number?",
               scene.episode_number AS "scene_episode_number?",
               scene.absolute_number AS "scene_absolute_number?",
               coalesce(scene.scene_source = 'extrapolated', false)
                   AS "unverified_scene_numbering!"
        FROM episodes e
        LEFT JOIN LATERAL (
            SELECT x.season_number, x.episode_number, x.absolute_number, x.scene_source
            FROM ordering_entries x JOIN orderings o ON o.id = x.ordering_id
            WHERE x.episode_id = e.id AND o.provider = 'scene' AND x.part = 0
              AND x.scene_source IN ('mapped', 'extrapolated')
            ORDER BY o.id LIMIT 1
        ) scene ON true
        WHERE e.display_season_number IS NOT NULL
          AND ($1::int4[] IS NULL OR e.series_id = ANY($1))
          AND ($2::int4 IS NULL OR e.display_season_number = $2)
          AND ($3::int4[] IS NULL OR e.id = ANY($3))
          AND ($4::int4 IS NULL OR e.episode_file_id = $4)
        ORDER BY e.series_id, e.display_season_number, e.display_episode_number, e.id
        "#,
        filter.series_ids.as_deref() as Option<&[i32]>,
        filter.season_number,
        filter.episode_ids.as_deref() as Option<&[i32]>,
        filter.episode_file_id,
    )
    .fetch_all(pool)
    .await
}

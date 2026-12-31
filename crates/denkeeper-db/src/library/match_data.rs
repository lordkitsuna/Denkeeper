//! Loads what matching needs (D21): every series' identity, and one series'
//! episodes with every ordering of them.

use denkeeper_matching::library::{
    Entry, EpisodeContent, OrderingData, SeriesIdentity, SeriesKind, SeriesLibrary,
};
use denkeeper_parser::title_parser::clean_series_title;
use sqlx::PgPool;

use crate::library::series::SeriesType;

fn kind(series_type: SeriesType) -> SeriesKind {
    match series_type {
        SeriesType::Standard => SeriesKind::Standard,
        SeriesType::Daily => SeriesKind::Daily,
        SeriesType::Anime => SeriesKind::Anime,
    }
}

/// Every series as matching recognizes it, in one query.
pub async fn series_identities(pool: &PgPool) -> Result<Vec<SeriesIdentity>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT s.id, s.title, s.clean_title, s.original_title, s.year,
               s.series_type AS "series_type: SeriesType",
               x.tvdb_id, x.tmdb_id, x.tvrage_id, x.imdb_id,
               coalesce(a.titles, '{}') AS "alternate_titles!"
        FROM series s
        -- Grouped once each rather than looked up per series: the RSS sync
        -- and the download poll read this every run (D34).
        LEFT JOIN (
            SELECT series_id,
                   min(external_id) FILTER (WHERE provider = 'tvdb') AS tvdb_id,
                   min(external_id) FILTER (WHERE provider = 'tmdb') AS tmdb_id,
                   min(external_id) FILTER (WHERE provider = 'tvrage') AS tvrage_id,
                   min(external_id) FILTER (WHERE provider = 'imdb') AS imdb_id
            FROM series_external_ids
            WHERE provider IN ('tvdb', 'tmdb', 'tvrage', 'imdb')
            GROUP BY series_id
        ) x ON x.series_id = s.id
        LEFT JOIN (
            SELECT series_id, array_agg(clean_title ORDER BY id) AS titles
            FROM alternate_titles GROUP BY series_id
        ) a ON a.series_id = s.id
        ORDER BY s.id
        "#
    )
    .fetch_all(pool)
    .await?;
    let number = |id: Option<String>| id.and_then(|id| id.parse::<i32>().ok());
    Ok(rows
        .into_iter()
        .map(|row| SeriesIdentity {
            id: row.id,
            title: row.title,
            clean_title: row.clean_title,
            clean_original_title: row
                .original_title
                .as_deref()
                .map(clean_series_title)
                .filter(|t| !t.is_empty()),
            year: row.year,
            kind: kind(row.series_type),
            tvdb_id: number(row.tvdb_id),
            tmdb_id: number(row.tmdb_id),
            tvrage_id: number(row.tvrage_id),
            imdb_id: row.imdb_id,
            alternate_titles: row.alternate_titles,
        })
        .collect())
}

/// One series' episodes and orderings; `None` if there is no such series.
pub async fn series_library(
    pool: &PgPool,
    series_id: i32,
) -> Result<Option<SeriesLibrary>, sqlx::Error> {
    let Some(series) = sqlx::query!(
        r#"SELECT series_type AS "series_type: SeriesType", numbering_chosen FROM series WHERE id = $1"#,
        series_id
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
    let series_type = series.series_type;
    let episodes = sqlx::query_as!(
        EpisodeContent,
        "SELECT id, title, air_date FROM episodes WHERE series_id = $1 ORDER BY id",
        series_id
    )
    .fetch_all(pool)
    .await?;
    let orderings = sqlx::query!(
        "SELECT id, provider, kind, name, is_display FROM orderings WHERE series_id = $1 ORDER BY id",
        series_id
    )
    .fetch_all(pool)
    .await?;
    let seasons = sqlx::query!(
        r#"
        SELECT s.ordering_id, s.season_number, s.title FROM ordering_seasons s
        JOIN orderings o ON o.id = s.ordering_id
        WHERE o.series_id = $1 ORDER BY s.ordering_id, s.season_number
        "#,
        series_id
    )
    .fetch_all(pool)
    .await?;
    let entries = sqlx::query!(
        r#"
        SELECT ordering_id, episode_id, part, season_number, episode_number, absolute_number
        FROM ordering_entries WHERE series_id = $1
        ORDER BY ordering_id, season_number, episode_number, part
        "#,
        series_id
    )
    .fetch_all(pool)
    .await?;
    let orderings = orderings
        .into_iter()
        .map(|ordering| {
            let is_chosen =
                ordering.is_display && (ordering.kind != "official" || series.numbering_chosen);
            OrderingData {
                seasons: seasons
                    .iter()
                    .filter(|season| season.ordering_id == ordering.id)
                    .map(|season| (season.season_number, season.title.clone()))
                    .collect(),
                entries: entries
                    .iter()
                    .filter(|entry| entry.ordering_id == ordering.id)
                    .map(|entry| Entry {
                        episode_id: entry.episode_id,
                        part: entry.part,
                        season: entry.season_number,
                        episode: entry.episode_number,
                        absolute: entry.absolute_number,
                    })
                    .collect(),
                id: ordering.id,
                kind: ordering.kind,
                provider: ordering.provider,
                name: ordering.name,
                is_chosen,
                is_display: ordering.is_display,
            }
        })
        .collect();
    Ok(Some(SeriesLibrary {
        series_id,
        kind: kind(series_type),
        episodes,
        orderings,
    }))
}

/// What searching for a series' releases needs (upstream builds it from
/// the series and its scene mappings; alternate titles stand in for those).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesSearchInfo {
    pub id: i32,
    pub title: String,
    pub series_type: SeriesType,
    pub tags: Vec<i32>,
    /// Alternate titles for every season, in the order stored.
    pub alternate_titles: Vec<String>,
    /// Titles the scene uses for one season (XEM's, D79): the scene
    /// season and the title.
    pub season_titles: Vec<(i32, String)>,
    pub tvdb_id: Option<i32>,
    pub tmdb_id: Option<i32>,
    pub tvrage_id: Option<i32>,
    pub tvmaze_id: Option<i32>,
    pub imdb_id: Option<String>,
    pub quality_profile_id: i32,
    /// Minutes; 0 when unknown.
    pub runtime: i32,
    pub monitored: bool,
    /// TMDB's ISO 639-1 code (`ja`).
    pub original_language: Option<String>,
    pub year: Option<i32>,
}

/// One series' search info; `None` if there is no such series.
pub async fn series_search_info(
    pool: &PgPool,
    series_id: i32,
) -> Result<Option<SeriesSearchInfo>, sqlx::Error> {
    let row = sqlx::query!(
        r#"
        SELECT s.id, s.title, s.series_type AS "series_type: SeriesType",
               s.quality_profile_id, COALESCE(s.runtime, 0) AS "runtime!", s.monitored,
               s.original_language, s.year,
               array(SELECT t.tag_id FROM series_tags t WHERE t.series_id = s.id ORDER BY t.tag_id) AS "tags!",
               array(SELECT a.title FROM alternate_titles a
                     WHERE a.series_id = s.id AND a.scene_season_number IS NULL ORDER BY a.id) AS "alternate_titles!",
               array(SELECT a.scene_season_number FROM alternate_titles a
                     WHERE a.series_id = s.id AND a.scene_season_number IS NOT NULL ORDER BY a.id) AS "season_title_seasons!: Vec<i32>",
               array(SELECT a.title FROM alternate_titles a
                     WHERE a.series_id = s.id AND a.scene_season_number IS NOT NULL ORDER BY a.id) AS "season_titles!",
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tvdb') AS tvdb_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tmdb') AS tmdb_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tvrage') AS tvrage_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tvmaze') AS tvmaze_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'imdb') AS imdb_id
        FROM series s
        WHERE s.id = $1
        "#,
        series_id
    )
    .fetch_optional(pool)
    .await?;
    let number = |id: Option<String>| id.and_then(|id| id.parse::<i32>().ok());
    Ok(row.map(|row| SeriesSearchInfo {
        id: row.id,
        title: row.title,
        series_type: row.series_type,
        tags: row.tags,
        alternate_titles: row.alternate_titles,
        season_titles: row
            .season_title_seasons
            .into_iter()
            .zip(row.season_titles)
            .collect(),
        tvdb_id: number(row.tvdb_id),
        tmdb_id: number(row.tmdb_id),
        tvrage_id: number(row.tvrage_id),
        tvmaze_id: number(row.tvmaze_id),
        imdb_id: row.imdb_id,
        quality_profile_id: row.quality_profile_id,
        runtime: row.runtime,
        monitored: row.monitored,
        original_language: row.original_language,
        year: row.year,
    }))
}

/// Where a series' files go: its folder and whether it uses season folders.
pub async fn series_location(
    pool: &PgPool,
    series_id: i32,
) -> Result<Option<(String, bool)>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT path, season_folder FROM series WHERE id = $1",
        series_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| (row.path, row.season_folder)))
}

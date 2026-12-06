//! Loads what matching needs (D21): every series' identity, and one series'
//! episodes with every ordering of them.

use sonarr_matching::library::{
    Entry, EpisodeContent, OrderingData, SeriesIdentity, SeriesKind, SeriesLibrary,
};
use sonarr_parser::title_parser::clean_series_title;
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
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tvdb') AS tvdb_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tmdb') AS tmdb_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'tvrage') AS tvrage_id,
               (SELECT x.external_id FROM series_external_ids x WHERE x.series_id = s.id AND x.provider = 'imdb') AS imdb_id,
               array(SELECT a.clean_title FROM alternate_titles a WHERE a.series_id = s.id ORDER BY a.id) AS "alternate_titles!"
        FROM series s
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
    let Some(series_type) = sqlx::query_scalar!(
        r#"SELECT series_type AS "series_type: SeriesType" FROM series WHERE id = $1"#,
        series_id
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };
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
        .map(|ordering| OrderingData {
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
            is_display: ordering.is_display,
        })
        .collect();
    Ok(Some(SeriesLibrary {
        series_id,
        kind: kind(series_type),
        episodes,
        orderings,
    }))
}

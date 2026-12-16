//! What `denkeeper-organizer` names from (D42, D43): the stored series,
//! episodes and quality titles as its inputs.

use std::collections::HashMap;

use denkeeper_db::library::{EpisodeView, SeriesSearchInfo, SeriesType};
use denkeeper_db::profiles;
use denkeeper_db::sqlx::PgPool;
use denkeeper_organizer::file_name_builder;
use denkeeper_organizer::{NamingEpisode, NamingSeries, NamingSeriesType};

#[must_use]
pub fn naming_series_type(series_type: SeriesType) -> NamingSeriesType {
    match series_type {
        SeriesType::Standard => NamingSeriesType::Standard,
        SeriesType::Daily => NamingSeriesType::Daily,
        SeriesType::Anime => NamingSeriesType::Anime,
    }
}

/// A stored series.
#[must_use]
pub fn naming_series(info: &SeriesSearchInfo) -> NamingSeries {
    NamingSeries {
        title: info.title.clone(),
        year: info.year.unwrap_or(0),
        series_type: naming_series_type(info.series_type),
        imdb_id: info.imdb_id.clone(),
        tvdb_id: info.tvdb_id.map_or(0, i64::from),
        tvmaze_id: info.tvmaze_id.map_or(0, i64::from),
        tmdb_id: info.tmdb_id.map_or(0, i64::from),
        season_titles: Vec::new(),
    }
}

/// A series' folder name in a root folder, by the naming settings
/// (upstream's `GetSeriesFolder`; D43).
///
/// # Errors
/// The database's.
pub async fn series_folder(
    pool: &PgPool,
    series: &NamingSeries,
) -> Result<String, denkeeper_db::sqlx::Error> {
    let config = denkeeper_db::naming_settings::naming_config(pool).await?;
    Ok(file_name_builder::series_folder(&config, series))
}

/// A series not added yet.
#[must_use]
pub fn new_series(
    title: &str,
    year: Option<i32>,
    series_type: SeriesType,
    tvdb_id: i64,
    tmdb_id: i64,
) -> NamingSeries {
    NamingSeries {
        title: title.to_owned(),
        year: year.unwrap_or(0),
        series_type: naming_series_type(series_type),
        tvdb_id,
        tmdb_id,
        ..NamingSeries::default()
    }
}

/// A stored episode, in the series' display numbering.
#[must_use]
pub fn naming_episode(episode: &EpisodeView) -> NamingEpisode {
    NamingEpisode {
        season_number: episode.season_number,
        episode_number: episode.episode_number,
        absolute_episode_number: episode.absolute_number,
        title: episode.title.clone().unwrap_or_default(),
        air_date: episode
            .air_date
            .map(|date| date.format("%Y-%m-%d").to_string()),
    }
}

/// Each quality's definition title (`{Quality Title}`), by quality id.
///
/// # Errors
/// The database's.
pub async fn quality_titles(
    pool: &PgPool,
) -> Result<HashMap<i32, String>, denkeeper_db::sqlx::Error> {
    Ok(profiles::quality_definitions(pool)
        .await?
        .into_iter()
        .map(|definition| (definition.quality.id, definition.title))
        .collect())
}

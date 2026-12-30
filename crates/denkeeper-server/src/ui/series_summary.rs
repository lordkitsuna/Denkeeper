//! [`SeriesSummary`]: the parts of the API's series resource the series
//! pages read, and finding a series by its title slug.

use axum::http::StatusCode;
use denkeeper_db::library;
use serde::Deserialize;
use serde_json::Value;

use crate::ui::api_client::ApiCallError;
use crate::ui::ui_state::UiState;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesSummary {
    pub id: i32,
    pub title: String,
    pub title_slug: String,
    pub year: i32,
    pub status: String,
    pub overview: Option<String>,
    pub network: Option<String>,
    pub path: Option<String>,
    pub quality_profile_id: i32,
    pub monitored: bool,
    pub monitor_new_items: String,
    pub season_folder: bool,
    pub series_type: String,
    pub runtime: i32,
    pub genres: Vec<String>,
    pub remote_poster: Option<String>,
    #[serde(default)]
    pub images: Vec<CoverImage>,
    pub seasons: Vec<SeasonSummary>,
    pub statistics: SeriesStatistics,
    /// `{title, seasonNumber, ...}` objects, as the resource sends them.
    #[serde(default)]
    pub alternate_titles: Vec<serde_json::Value>,
    #[serde(default)]
    pub certification: Option<String>,
    /// `{votes, value}`; absent when TMDB has none.
    #[serde(default)]
    pub ratings: Option<serde_json::Value>,
    #[serde(default)]
    pub tags: Vec<i32>,
    #[serde(default)]
    pub tvdb_id: i32,
    #[serde(default)]
    pub tv_maze_id: i32,
    #[serde(default)]
    pub tmdb_id: i32,
    #[serde(default)]
    pub imdb_id: Option<String>,
    /// The display ordering's kind (v5's `seasonType`).
    #[serde(default)]
    pub season_type: Option<String>,
    /// Every ordering the series has, as v5's `seasonTypes`.
    #[serde(default)]
    pub season_types: Vec<SeasonTypeSummary>,
}

/// One of v5's `seasonTypes`: an ordering of the series' episodes.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeasonTypeSummary {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub season_numbers: Vec<i32>,
    #[serde(default)]
    pub episode_count: i32,
}

/// A series image; `url` is the local copy's address (D67).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverImage {
    pub cover_type: String,
    pub url: Option<String>,
}

/// The local poster at list size (`poster-250.jpg`), when one is kept.
#[must_use]
pub fn local_poster(images: &[CoverImage]) -> Option<String> {
    images
        .iter()
        .find(|image| image.cover_type == "poster")
        .and_then(|image| image.url.as_deref())
        .map(|url| url.replacen("/poster.jpg", "/poster-250.jpg", 1))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeasonSummary {
    pub season_number: i32,
    pub monitored: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesStatistics {
    pub season_count: i32,
    pub episode_file_count: i32,
    pub episode_count: i32,
    pub size_on_disk: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeSummary {
    pub id: i32,
    pub season_number: i32,
    pub episode_number: i32,
    pub title: Option<String>,
    pub air_date: Option<String>,
    pub air_date_utc: Option<chrono::DateTime<chrono::Utc>>,
    pub has_file: bool,
    pub monitored: bool,
    pub absolute_episode_number: Option<i32>,
    /// 0 without a file.
    #[serde(default)]
    pub episode_file_id: i32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NamedItem {
    pub id: i32,
    pub name: String,
}

/// The series whose `titleSlug` is `slug`, with its raw resource (to send
/// back changed in a `PUT`). `Ok(None)` when no series has it. The id comes
/// from the database by the unique slug, then the one series from the API,
/// rather than the whole library from `/api/v5/series`.
///
/// # Errors
/// The database or the API failing.
pub async fn series_by_slug(
    ui: &UiState,
    slug: &str,
) -> Result<Option<(SeriesSummary, Value)>, ApiCallError> {
    let id = library::series_id_by_slug(&ui.pool, slug)
        .await
        .map_err(|error| ApiCallError::Refused {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: format!("Database error: {error}"),
        })?;
    let Some(id) = id else {
        return Ok(None);
    };
    let raw: Value = match ui.api().get(&format!("/api/v5/series/{id}")).await {
        Ok(raw) => raw,
        // Deleted between the two reads.
        Err(ApiCallError::NotFound) => return Ok(None),
        Err(error) => return Err(error),
    };
    let summary: SeriesSummary = serde_json::from_value(raw.clone())
        .map_err(|error| ApiCallError::Unreadable(error.to_string()))?;
    Ok(Some((summary, raw)))
}

/// A TMDB poster at a list-sized width (`w185`) instead of the original.
pub fn small_poster(url: Option<&str>) -> Option<String> {
    url.map(|url| url.replacen("/t/p/original/", "/t/p/w185/", 1))
}

/// Upstream's `SeriesStatus` labels.
pub fn status_label(status: &str) -> &'static str {
    match status {
        "continuing" => "Continuing",
        "upcoming" => "Upcoming",
        "deleted" => "Deleted",
        _ => "Ended",
    }
}

/// Upstream's `SeriesType` labels.
pub fn series_type_label(series_type: &str) -> &'static str {
    match series_type {
        "anime" => "Anime / Absolute",
        "daily" => "Daily / Date",
        _ => "Standard",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posters_shrink_to_list_size() {
        assert_eq!(
            small_poster(Some("https://image.tmdb.org/t/p/original/p.jpg")).as_deref(),
            Some("https://image.tmdb.org/t/p/w185/p.jpg")
        );
        assert_eq!(small_poster(None), None);
        let images = vec![CoverImage {
            cover_type: "poster".to_owned(),
            url: Some("/b/MediaCover/3/poster.jpg?lastWrite=9".to_owned()),
        }];
        assert_eq!(
            local_poster(&images).as_deref(),
            Some("/b/MediaCover/3/poster-250.jpg?lastWrite=9")
        );
    }
}

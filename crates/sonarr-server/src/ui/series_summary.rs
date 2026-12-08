//! [`SeriesSummary`]: the parts of the API's series resource the series
//! pages read, and finding a series by its title slug.

use serde::Deserialize;
use serde_json::Value;

use crate::ui::api_client::{ApiCallError, ApiClient};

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
    pub seasons: Vec<SeasonSummary>,
    pub statistics: SeriesStatistics,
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
}

#[derive(Debug, Clone, Deserialize)]
pub struct NamedItem {
    pub id: i32,
    pub name: String,
}

/// The series whose `titleSlug` is `slug`, with its raw resource (to send
/// back changed in a `PUT`). `Ok(None)` when no series has it.
///
/// # Errors
/// The API failing.
pub async fn series_by_slug(
    api: &ApiClient,
    slug: &str,
) -> Result<Option<(SeriesSummary, Value)>, ApiCallError> {
    let all: Vec<Value> = api.get("/api/v5/series").await?;
    for raw in all {
        if raw["titleSlug"].as_str() == Some(slug) {
            let summary: SeriesSummary = serde_json::from_value(raw.clone())
                .map_err(|error| ApiCallError::Unreadable(error.to_string()))?;
            return Ok(Some((summary, raw)));
        }
    }
    Ok(None)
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
    }
}

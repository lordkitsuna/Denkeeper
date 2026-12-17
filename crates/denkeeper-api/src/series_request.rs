//! [`SeriesRequest`]: the `SeriesResource` fields `POST /api/v5/series` reads.

use denkeeper_db::library::{MonitorType, SeriesType};
use serde::Deserialize;

/// Absent fields take C#'s defaults, as upstream's binder gives them
/// (`monitored` and `seasonFolder` false, ids 0).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SeriesRequest {
    pub title: Option<String>,
    pub tvdb_id: i32,
    pub tmdb_id: i32,
    /// 0 when absent; the series folder format may name it (D43).
    pub year: i32,
    pub path: Option<String>,
    pub root_folder_path: Option<String>,
    pub quality_profile_id: i32,
    pub season_folder: bool,
    pub monitored: bool,
    pub monitor_new_items: Option<String>,
    pub series_type: Option<String>,
    pub season_type: Option<String>,
    pub use_scene_numbering: bool,
    pub tags: Vec<i32>,
    pub seasons: Vec<SeasonRequest>,
    pub add_options: Option<AddOptionsRequest>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SeasonRequest {
    pub season_number: i32,
    pub monitored: bool,
}

/// Upstream's `AddSeriesOptions`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AddOptionsRequest {
    pub monitor: Option<String>,
    pub ignore_episodes_with_files: bool,
    pub ignore_episodes_without_files: bool,
    pub search_for_missing_episodes: bool,
    pub search_for_cutoff_unmet_episodes: bool,
}

/// v5 `MonitorTypes`, ignoring case as upstream's enum converter does.
#[must_use]
pub fn parse_monitor(text: &str) -> Option<MonitorType> {
    use MonitorType as M;
    let all = [
        ("unknown", M::Unknown),
        ("all", M::All),
        ("future", M::Future),
        ("missing", M::Missing),
        ("existing", M::Existing),
        ("firstSeason", M::FirstSeason),
        ("lastSeason", M::LastSeason),
        ("latestSeason", M::LatestSeason),
        ("pilot", M::Pilot),
        ("recent", M::Recent),
        ("monitorSpecials", M::MonitorSpecials),
        ("unmonitorSpecials", M::UnmonitorSpecials),
        ("none", M::None),
        ("skip", M::Skip),
    ];
    all.iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(text.trim()))
        .map(|(_, monitor)| *monitor)
}

/// v5 `SeriesTypes`, ignoring case.
#[must_use]
pub fn parse_series_type(text: &str) -> Option<SeriesType> {
    match text.trim().to_ascii_lowercase().as_str() {
        "standard" => Some(SeriesType::Standard),
        "daily" => Some(SeriesType::Daily),
        "anime" => Some(SeriesType::Anime),
        _ => None,
    }
}

/// v5 `NewItemMonitorTypes` as stored (`all`, `none`), ignoring case.
#[must_use]
pub fn parse_new_item_monitor(text: &str) -> Option<&'static str> {
    match text.trim().to_ascii_lowercase().as_str() {
        "all" => Some("all"),
        "none" => Some("none"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_case_insensitively_with_upstream_defaults() {
        let request: SeriesRequest = crate::case_insensitive::from_value(json!({
            "TITLE": "X", "tvdbid": 5, "addOptions": {"Monitor": "FirstSeason"},
            "seasons": [{"seasonNumber": 1, "monitored": true}]
        }))
        .unwrap();
        assert_eq!(request.title.as_deref(), Some("X"));
        assert_eq!(request.tvdb_id, 5);
        assert!(!request.monitored, "C# default");
        assert_eq!(
            request.seasons,
            vec![SeasonRequest {
                season_number: 1,
                monitored: true
            }]
        );
        let monitor = request.add_options.unwrap().monitor.unwrap();
        assert_eq!(parse_monitor(&monitor), Some(MonitorType::FirstSeason));
        assert_eq!(parse_monitor("nope"), None);
        assert_eq!(parse_series_type("Anime"), Some(SeriesType::Anime));
        assert_eq!(parse_new_item_monitor("NONE"), Some("none"));
    }
}

/// Upstream's `SeasonPassResource` (`POST /api/v5/seasonpass`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SeasonPassRequest {
    pub series: Vec<SeasonPassSeriesRequest>,
    pub monitoring_options: Option<MonitoringOptionsRequest>,
}

/// Upstream's `SeasonPassSeriesResource`: flags to set, when sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SeasonPassSeriesRequest {
    pub id: i32,
    pub monitored: Option<bool>,
    pub seasons: Vec<SeasonRequest>,
}

/// Upstream's `MonitoringOptionsResource`; `monitor` is a `MonitorTypes`
/// name, checked where it is used.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MonitoringOptionsRequest {
    pub monitor: Option<String>,
}

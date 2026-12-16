//! [`HistoryResource`]: one history row (`Sonarr.Api.V5/History`).

use chrono::DateTime;
use chrono::Utc;
use serde::Serialize;
use serde_json::Value;

use crate::EpisodeResource;
use crate::SeriesResource;

/// Upstream's v5 `HistoryResource`. Custom formats don't exist yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryResource {
    pub id: i32,
    pub episode_id: i32,
    pub series_id: i32,
    pub source_title: String,
    pub languages: Value,
    pub quality: Value,
    pub custom_formats: Vec<Value>,
    pub custom_format_score: i32,
    pub quality_cutoff_not_met: bool,
    pub date: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_id: Option<String>,
    pub event_type: String,
    pub data: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<EpisodeResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<SeriesResource>,
}

/// Upstream's `EpisodeHistoryEventType` by number (the `eventType` query
/// parameter of `/history` takes numbers).
#[must_use]
pub fn history_event_type(value: i32) -> Option<&'static str> {
    Some(match value {
        1 => "grabbed",
        2 => "seriesFolderImported",
        3 => "downloadFolderImported",
        4 => "downloadFailed",
        5 => "episodeFileDeleted",
        6 => "episodeFileRenamed",
        7 => "downloadIgnored",
        _ => return None,
    })
}

//! [`HistoryResource`]: one history row (`Sonarr.Api.V5/History`).

use chrono::DateTime;
use chrono::Utc;
use denkeeper_db::history::HistoryEventType;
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
pub fn history_event_type(value: i32) -> Option<HistoryEventType> {
    Some(match value {
        1 => HistoryEventType::Grabbed,
        2 => HistoryEventType::SeriesFolderImported,
        3 => HistoryEventType::DownloadFolderImported,
        4 => HistoryEventType::DownloadFailed,
        5 => HistoryEventType::EpisodeFileDeleted,
        6 => HistoryEventType::EpisodeFileRenamed,
        7 => HistoryEventType::DownloadIgnored,
        _ => return None,
    })
}

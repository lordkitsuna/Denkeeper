//! Radarr's v3 `HistoryResource` and `BlocklistResource`
//! (`Radarr.Api.V3/History`, `/Blocklist`; D136).

use chrono::{DateTime, Utc};
use denkeeper_db::movies::MovieHistoryEvent;
use serde::Serialize;
use serde_json::Value;

use crate::MovieResource;

/// Radarr's `MovieHistoryEventType` by number; `None` for 0 (unknown) and
/// numbers it doesn't use.
#[must_use]
pub fn movie_history_event_type(value: i32) -> Option<MovieHistoryEvent> {
    Some(match value {
        1 => MovieHistoryEvent::Grabbed,
        3 => MovieHistoryEvent::DownloadFolderImported,
        4 => MovieHistoryEvent::DownloadFailed,
        6 => MovieHistoryEvent::MovieFileDeleted,
        7 => MovieHistoryEvent::MovieFolderImported,
        8 => MovieHistoryEvent::MovieFileRenamed,
        9 => MovieHistoryEvent::DownloadIgnored,
        _ => return None,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieHistoryResource {
    pub id: i32,
    pub movie_id: i32,
    pub source_title: String,
    /// `{id, name}` per language.
    pub languages: Vec<Value>,
    /// `QualityModel`.
    pub quality: Value,
    /// `{id, name}` per format.
    pub custom_formats: Vec<Value>,
    pub custom_format_score: i32,
    pub quality_cutoff_not_met: bool,
    pub date: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_id: Option<String>,
    pub event_type: String,
    /// An object of strings.
    pub data: Value,
    /// With `includeMovie`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie: Option<MovieResource>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieBlocklistResource {
    pub id: i32,
    pub movie_id: i32,
    pub source_title: String,
    pub languages: Vec<Value>,
    pub quality: Value,
    pub custom_formats: Vec<Value>,
    pub date: DateTime<Utc>,
    /// `usenet` or `torrent`.
    pub protocol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub movie: MovieResource,
}

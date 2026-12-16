//! [`EpisodeFileResource`] and [`EpisodeFileRequest`]: upstream's v5
//! episode file and what clients send to change one.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeFileResource {
    pub id: i32,
    pub series_id: i32,
    pub season_number: i32,
    pub relative_path: String,
    pub path: String,
    /// Bytes.
    pub size: i64,
    pub date_added: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_group: Option<String>,
    pub languages: Value,
    pub quality: Value,
    /// `{id, name}` each, as upstream's `ToResource(false)`.
    pub custom_formats: Vec<Value>,
    pub custom_format_score: i32,
    pub indexer_flags: i32,
    pub release_type: String,
    /// Upstream's media info; not read from files here (no probing), so
    /// absent unless stored by an import.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_info: Option<Value>,
    pub quality_cutoff_not_met: bool,
}

/// A `PUT` body (one file) or one entry of a bulk `PUT`; anything `None`
/// stays as stored.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EpisodeFileRequest {
    pub id: i32,
    pub quality: Option<Value>,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    pub languages: Option<Vec<Value>>,
    pub indexer_flags: Option<i32>,
    pub release_type: Option<String>,
}

/// `DELETE /api/v5/episodefile/bulk`'s body.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EpisodeFileListResource {
    pub episode_file_ids: Vec<i32>,
}

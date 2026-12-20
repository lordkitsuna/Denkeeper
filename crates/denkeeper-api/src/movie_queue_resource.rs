//! Radarr's v3 `QueueResource` (`Radarr.Api.V3/Queue`; D138). Radarr's
//! serializer leaves nulls out, so absent values are skipped.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::{MovieResource, StatusMessageResource};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieQueueResource {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie_id: Option<i32>,
    /// With `includeMovie`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie: Option<MovieResource>,
    /// `{id, name}` per language.
    pub languages: Vec<Value>,
    /// `QualityModel`.
    pub quality: Value,
    /// `{id, name}` per format.
    pub custom_formats: Vec<Value>,
    pub custom_format_score: i32,
    /// Bytes.
    pub size: f64,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_completion_time: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<DateTime<Utc>>,
    /// `QueueStatus`.
    pub status: String,
    /// `TrackedDownloadStatus`; `ok` for a pending release (Radarr's
    /// default).
    pub tracked_download_status: String,
    /// `TrackedDownloadState`; `downloading` for a pending release.
    pub tracked_download_state: String,
    /// None for a pending release.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_messages: Option<Vec<StatusMessageResource>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_id: Option<String>,
    /// `usenet` or `torrent`.
    pub protocol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_client: Option<String>,
    pub download_client_has_post_import_category: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    /// Bytes; deprecated in Radarr, still written.
    pub sizeleft: f64,
    /// A .NET `TimeSpan`; deprecated in Radarr, still written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeleft: Option<String>,
}

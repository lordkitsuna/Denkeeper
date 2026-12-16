//! [`BlocklistResource`]: one blocklisted release (`Sonarr.Api.V5/Blocklist`).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::SeriesResource;

/// Upstream's v5 `BlocklistResource`. Custom formats don't exist yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlocklistResource {
    pub id: i32,
    pub series_id: i32,
    pub episode_ids: Vec<i32>,
    pub source_title: String,
    pub languages: Value,
    pub quality: Value,
    pub custom_formats: Vec<Value>,
    pub date: DateTime<Utc>,
    /// API v5 `DownloadProtocol`: `usenet` or `torrent`.
    pub protocol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub series: SeriesResource,
}

/// `DELETE /api/v5/blocklist/bulk`'s body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BlocklistBulkResource {
    pub ids: Vec<i32>,
}

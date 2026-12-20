//! [`LogFileResource`]: `/api/v5/log/file`.

use chrono::{DateTime, Utc};
use serde::Serialize;

/// Sonarr's `LogFileResource`. Archived days (D33) are listed under their
/// original names, like live files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogFileResource {
    /// Position in the list, from 1 (upstream's ids aren't stable either).
    pub id: i32,
    pub filename: String,
    pub last_write_time: DateTime<Utc>,
    pub contents_url: String,
    pub download_url: String,
}

/// Upstream's `LogResource`: one event of the database log (D124).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogResource {
    pub id: i64,
    pub time: DateTime<Utc>,
    pub exception: Option<String>,
    pub exception_type: Option<String>,
    pub level: String,
    pub logger: String,
    pub message: String,
}

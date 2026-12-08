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

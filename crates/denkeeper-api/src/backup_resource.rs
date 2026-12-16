//! [`BackupResource`]: upstream's v5 backup listing entry.

use chrono::{DateTime, Utc};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupResource {
    /// Upstream's hash of the type and name.
    pub id: i32,
    pub name: String,
    /// `/backup/{type}/{name}`, under the URL base.
    pub path: String,
    /// `scheduled`, `manual` or `update`.
    #[serde(rename = "type")]
    pub kind: String,
    pub size: i64,
    pub time: DateTime<Utc>,
}

/// A restore's answer: always a restart, as upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRestoreResource {
    pub restart_required: bool,
}

/// Why a restore was refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupRestoreErrorResource {
    pub error: String,
}

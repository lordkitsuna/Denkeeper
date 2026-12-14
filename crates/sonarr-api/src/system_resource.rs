//! [`SystemResource`] and [`TaskResource`]: `/api/v5/system/status` and
//! `/api/v5/system/task`.

use chrono::{DateTime, Utc};
use serde::Serialize;

/// Sonarr's `SystemResource` (v5). What a .NET host reports that sonarr-rs
/// has no counterpart for is answered as a Linux console app would (D32).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemResource {
    pub app_name: String,
    pub instance_name: String,
    pub version: String,
    pub build_time: DateTime<Utc>,
    pub is_debug: bool,
    pub is_production: bool,
    pub is_admin: bool,
    pub is_user_interactive: bool,
    pub startup_path: String,
    pub app_data: String,
    pub os_name: String,
    pub os_version: String,
    pub is_net_core: bool,
    pub is_linux: bool,
    pub is_osx: bool,
    pub is_windows: bool,
    pub is_docker: bool,
    pub mode: String,
    pub branch: String,
    pub authentication: String,
    pub migration_version: i32,
    pub url_base: String,
    pub runtime_version: String,
    pub runtime_name: String,
    pub start_time: DateTime<Utc>,
    pub package_version: String,
    pub package_author: String,
    pub package_update_mechanism: String,
    pub package_update_mechanism_message: String,
    pub database_version: String,
    pub database_type: String,
}

/// Sonarr's `TaskResource`: a scheduled task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskResource {
    pub id: i32,
    /// Upstream's display name (`RSS Sync`).
    pub name: String,
    /// The command it pushes (`RssSync`).
    pub task_name: String,
    /// Minutes.
    pub interval: i32,
    pub last_execution: Option<DateTime<Utc>>,
    pub last_start_time: Option<DateTime<Utc>>,
    pub next_execution: Option<DateTime<Utc>>,
    /// .NET `TimeSpan` text (`00:00:01.5000000`).
    pub last_duration: String,
}

/// `POST /api/v5/system/restart`'s answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SystemRestartResource {
    pub restarting: bool,
}

/// `POST /api/v5/system/shutdown`'s answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemShutdownResource {
    pub shutting_down: bool,
}

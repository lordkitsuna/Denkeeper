//! [`IndexerSettingsResource`] and [`DownloadClientSettingsResource`]:
//! upstream's v5 indexer and download client options;
//! [`IndexerConfigResource`]: Radarr's v3 indexer options.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IndexerSettingsResource {
    pub id: i32,
    /// Minutes.
    pub minimum_age: i32,
    /// Days.
    pub retention: i32,
    /// MB.
    pub maximum_size: i32,
    /// Minutes; 0 for off.
    pub rss_sync_interval: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadClientSettingsResource {
    pub id: i32,
    /// `|`-separated folder names.
    pub download_client_working_folders: Option<String>,
    pub enable_completed_download_handling: bool,
    pub auto_redownload_failed: bool,
    pub auto_redownload_failed_from_interactive_search: bool,
}

/// Radarr's `IndexerConfigResource` (`/api/v3/config/indexer`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IndexerConfigResource {
    pub id: i32,
    /// Minutes.
    pub minimum_age: i32,
    /// MB.
    pub maximum_size: i32,
    /// Days.
    pub retention: i32,
    /// Minutes; 0 for off.
    pub rss_sync_interval: i32,
    pub prefer_indexer_flags: bool,
    /// Days.
    pub availability_delay: i32,
    pub allow_hardcoded_subs: bool,
    pub whitelisted_hardcoded_subs: Option<String>,
}

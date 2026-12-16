//! [`MediaManagementSettingsResource`]: upstream's v5 media management
//! options, with upstream's defaults for anything not sent or stored.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaManagementSettingsResource {
    pub id: i32,
    pub auto_unmonitor_previously_downloaded_episodes: bool,
    /// A folder deleted files go to; empty deletes them permanently.
    pub recycle_bin: String,
    /// Days; 0 keeps files in the recycle bin.
    pub recycle_bin_cleanup_days: i32,
    /// `preferAndUpgrade`, `doNotUpgrade` or `doNotPrefer`.
    pub download_propers_and_repacks: String,
    pub create_empty_series_folders: bool,
    pub delete_empty_folders: bool,
    /// `none`, `localAirDate` or `utcAirDate`.
    pub file_date: String,
    /// `always`, `afterManual` or `never`.
    pub rescan_after_refresh: String,
    pub set_permissions_linux: bool,
    pub chmod_folder: String,
    pub chown_group: String,
    /// `always`, `bulkSeasonReleases` or `never`.
    pub episode_title_required: String,
    pub skip_free_space_check_when_grabbing: bool,
    pub skip_free_space_check_when_importing: bool,
    /// MB.
    pub minimum_free_space_when_importing: i32,
    pub copy_using_hardlinks: bool,
    pub use_script_import: bool,
    pub script_import_path: Option<String>,
    pub import_extra_files: bool,
    pub extra_file_extensions: String,
    pub enable_media_info: bool,
    pub user_rejected_extensions: String,
    /// `all`, `threshold` or `any`.
    pub season_pack_upgrade: String,
    /// Percent.
    pub season_pack_upgrade_threshold: f64,
}

impl Default for MediaManagementSettingsResource {
    /// Upstream's `ConfigService` defaults.
    fn default() -> Self {
        Self {
            id: 1,
            auto_unmonitor_previously_downloaded_episodes: false,
            recycle_bin: String::new(),
            recycle_bin_cleanup_days: 7,
            download_propers_and_repacks: "preferAndUpgrade".to_owned(),
            create_empty_series_folders: false,
            delete_empty_folders: false,
            file_date: "none".to_owned(),
            rescan_after_refresh: "always".to_owned(),
            set_permissions_linux: false,
            chmod_folder: "755".to_owned(),
            chown_group: String::new(),
            episode_title_required: "always".to_owned(),
            skip_free_space_check_when_grabbing: false,
            skip_free_space_check_when_importing: false,
            minimum_free_space_when_importing: 100,
            copy_using_hardlinks: true,
            use_script_import: false,
            script_import_path: None,
            import_extra_files: false,
            extra_file_extensions: "srt".to_owned(),
            enable_media_info: true,
            user_rejected_extensions: String::new(),
            season_pack_upgrade: "all".to_owned(),
            season_pack_upgrade_threshold: 100.0,
        }
    }
}

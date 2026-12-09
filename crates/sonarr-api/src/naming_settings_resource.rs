//! [`NamingSettingsResource`] and [`NamingExampleResource`]: upstream's v5
//! naming settings and their examples.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NamingSettingsResource {
    pub id: i32,
    pub rename_episodes: bool,
    pub replace_illegal_characters: bool,
    pub colon_replacement_format: i32,
    pub custom_colon_replacement_format: Option<String>,
    pub multi_episode_style: i32,
    pub standard_episode_format: Option<String>,
    pub daily_episode_format: Option<String>,
    pub anime_episode_format: Option<String>,
    pub series_folder_format: Option<String>,
    pub season_folder_format: Option<String>,
    pub specials_folder_format: Option<String>,
}

/// Example names; `None` where the format produces none that parses back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamingExampleResource {
    pub single_episode_example: Option<String>,
    pub multi_episode_example: Option<String>,
    pub daily_episode_example: Option<String>,
    pub anime_episode_example: Option<String>,
    pub anime_multi_episode_example: Option<String>,
    pub series_folder_example: Option<String>,
    pub season_folder_example: Option<String>,
    pub specials_folder_example: Option<String>,
}

//! [`RenameEpisodeResource`]: upstream's v5 `RenameEpisodeResource`.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameEpisodeResource {
    /// The episode file's id, as upstream.
    pub id: i32,
    pub series_id: i32,
    pub season_number: i32,
    pub episode_numbers: Vec<i32>,
    pub episode_file_id: i32,
    pub existing_path: String,
    pub new_path: String,
}

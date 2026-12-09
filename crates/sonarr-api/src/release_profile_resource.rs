//! [`ReleaseProfileResource`]: upstream's v5 `ReleaseProfileResource`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseProfileResource {
    pub id: i32,
    pub name: Option<String>,
    pub enabled: bool,
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    pub air_date_restriction: bool,
    pub air_date_grace_period: i32,
    pub allow_season_pack_without_all_episodes_aired: bool,
    pub indexer_ids: Vec<i32>,
    pub tags: Vec<i32>,
    pub excluded_tags: Vec<i32>,
}

/// What a client sends; missing values take upstream's defaults. The grace
/// period has none: upstream requires it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReleaseProfileRequest {
    pub id: i32,
    pub name: Option<String>,
    pub enabled: bool,
    pub required: Option<Vec<String>>,
    pub ignored: Option<Vec<String>>,
    pub air_date_restriction: bool,
    pub air_date_grace_period: Option<i32>,
    pub allow_season_pack_without_all_episodes_aired: bool,
    pub indexer_ids: Option<Vec<i32>>,
    pub tags: Option<Vec<i32>>,
    pub excluded_tags: Option<Vec<i32>>,
}

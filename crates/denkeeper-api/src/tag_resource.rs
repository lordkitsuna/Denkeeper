//! Tag resources (`Sonarr.Api.V5/Tags`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagResource {
    pub id: i32,
    pub label: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TagRequest {
    pub id: i32,
    pub label: Option<String>,
}

/// Upstream's `TagDetailsResource`; import lists, release profiles and
/// auto tagging don't exist here, so their lists are empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagDetailsResource {
    pub id: i32,
    pub label: String,
    pub delay_profile_ids: Vec<i32>,
    pub import_list_ids: Vec<i32>,
    pub notification_ids: Vec<i32>,
    pub restriction_ids: Vec<i32>,
    pub excluded_release_profile_ids: Vec<i32>,
    pub indexer_ids: Vec<i32>,
    pub download_client_ids: Vec<i32>,
    pub auto_tag_ids: Vec<i32>,
    pub series_ids: Vec<i32>,
}

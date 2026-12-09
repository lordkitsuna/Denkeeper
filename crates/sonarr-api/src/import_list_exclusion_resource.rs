//! [`ImportListExclusionResource`]: upstream's v5 resource, with `tmdbId`
//! beside `tvdbId` (D46).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportListExclusionResource {
    pub id: i32,
    /// 0 when unknown.
    pub tvdb_id: i32,
    /// 0 when unknown.
    pub tmdb_id: i32,
    pub title: Option<String>,
}

/// `DELETE /api/v5/importlistexclusion/bulk`'s body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportListExclusionBulkResource {
    pub ids: Vec<i32>,
}

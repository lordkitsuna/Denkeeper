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

/// Radarr's `ImportListExclusionResource` (D159); its provider fields are
/// always null, so never written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MovieExclusionResource {
    pub id: i32,
    pub tmdb_id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie_title: Option<String>,
    pub movie_year: i32,
}

/// `DELETE /api/v5/importlistexclusion/bulk`'s body, and Radarr's
/// `DELETE /api/v3/exclusions/bulk`'s.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportListExclusionBulkResource {
    pub ids: Vec<i32>,
}

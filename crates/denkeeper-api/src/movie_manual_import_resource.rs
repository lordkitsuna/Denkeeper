//! Radarr's v3 manual import resources (D151).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::MovieResource;

/// Radarr's `ImportRejectionResource`: the message and its kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MovieImportRejectionResource {
    pub reason: String,
    /// `permanent` or `temporary`.
    #[serde(rename = "type")]
    pub kind: &'static str,
}

/// One file: Radarr's `ManualImportResource`. Nulls are left out, as
/// Radarr's API leaves them out.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieManualImportResource {
    /// Radarr's hash of the path.
    pub id: i32,
    pub path: String,
    pub relative_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder_name: Option<String>,
    /// The file name without its extension.
    pub name: String,
    pub size: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie: Option<MovieResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie_file_id: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_group: Option<String>,
    pub quality: Value,
    pub languages: Vec<Value>,
    /// Only on `GET`: the quality's default weight, with its revision.
    pub quality_weight: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_id: Option<String>,
    /// `{id, name}` of each format.
    pub custom_formats: Vec<Value>,
    pub custom_format_score: i32,
    pub indexer_flags: i32,
    pub rejections: Vec<MovieImportRejectionResource>,
}

/// One item of `POST /api/v3/manualimport`, as asked and as answered:
/// Radarr's `ManualImportReprocessResource`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MovieManualImportReprocessResource {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub movie_id: i32,
    #[serde(skip_serializing_if = "Option::is_none", skip_deserializing)]
    pub movie: Option<MovieResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub languages: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_id: Option<String>,
    #[serde(skip_deserializing)]
    pub custom_formats: Vec<Value>,
    #[serde(skip_deserializing)]
    pub custom_format_score: i32,
    pub indexer_flags: i32,
    #[serde(skip_deserializing)]
    pub rejections: Vec<MovieImportRejectionResource>,
}

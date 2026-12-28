//! Upstream's v5 manual import resources (D62).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{EpisodeResource, SeriesResource};

/// Upstream's `ImportRejectionResource`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportRejectionResource {
    /// An `ImportRejectionReason` value.
    pub reason: &'static str,
    pub message: String,
    /// `permanent` or `temporary`.
    #[serde(rename = "type")]
    pub kind: &'static str,
}

/// One file: upstream's `ManualImportResource`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualImportResource {
    /// Upstream's hash of the path.
    pub id: i32,
    pub path: String,
    pub relative_path: String,
    pub folder_name: Option<String>,
    /// The file name without its extension.
    pub name: String,
    pub size: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<SeriesResource>,
    pub season_number: Option<i32>,
    pub episodes: Vec<EpisodeResource>,
    pub episode_file_id: Option<i32>,
    pub release_group: Option<String>,
    pub quality: Value,
    pub languages: Value,
    /// Only on `GET`: the quality's default weight, with its revision.
    pub quality_weight: i32,
    pub download_id: Option<String>,
    /// `{id, name}` of each format.
    pub custom_formats: Vec<Value>,
    pub custom_format_score: i32,
    pub indexer_flags: i32,
    pub release_type: &'static str,
    pub rejections: Vec<ImportRejectionResource>,
}

/// One item of `POST /manualimport`: upstream's
/// `ManualImportReprocessResource`, the fields reprocessing reads.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ManualImportReprocessRequest {
    pub path: Option<String>,
    pub relative_path: Option<String>,
    pub series_id: i32,
    pub season_number: Option<i32>,
    pub episode_ids: Option<Vec<i32>>,
    pub quality: Option<Value>,
    pub languages: Option<Vec<Value>>,
    pub release_group: Option<String>,
    pub download_id: Option<String>,
    pub indexer_flags: i32,
    pub release_type: Option<String>,
    /// Denkeeper's own (D213): the series version the row is meant for,
    /// judged against that version's files; `0` or none is the main one.
    pub version_id: Option<i32>,
}

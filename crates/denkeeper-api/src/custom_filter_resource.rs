//! Custom filter resources (`Sonarr.Api.V5/CustomFilters`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Upstream's `CustomFilterResource`. `filters` holds the frontend's
/// `{key, value, type}` objects as sent (upstream's `ExpandoObject`s).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomFilterResource {
    pub id: i32,
    #[serde(rename = "type")]
    pub kind: String,
    pub label: String,
    pub filters: Vec<Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomFilterRequest {
    pub id: i32,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub label: Option<String>,
    pub filters: Option<Vec<Value>>,
}

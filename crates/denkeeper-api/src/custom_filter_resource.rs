//! Custom filter resources (`Sonarr.Api.V5/CustomFilters`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most rows a custom filter takes, in the builder and through
/// `/customfilter` (D192). The list pages test every row against every
/// item, so an unbounded list would make one slow page; upstream has no
/// limit, but its builder adds a row at a time.
pub const MAX_FILTER_ROWS: usize = 100;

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

//! [`PagingResource`]: upstream's paged list response.

use serde::Serialize;

/// Upstream's `PagingResource<T>`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PagingResource<T> {
    pub page: i32,
    pub page_size: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_key: Option<String>,
    /// `default`, `ascending` or `descending`.
    pub sort_direction: String,
    pub total_records: i32,
    pub records: Vec<T>,
}

//! [`HealthResource`]: `GET /api/v5/health`.

use serde::Serialize;

/// Sonarr's `HealthResource`. `id` is always 0, as upstream's results are
/// never stored; `reason` is one of v5's `HealthCheckReason` values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResource {
    pub id: i32,
    /// The check's name, as upstream's class (`RootFolderCheck`).
    pub source: String,
    /// `notice`, `warning` or `error`.
    #[serde(rename = "type")]
    pub kind: String,
    pub reason: String,
    pub message: String,
    pub wiki_url: String,
}

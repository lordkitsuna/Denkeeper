//! [`ApiInfoResource`]: `GET /api`.

use serde::Serialize;

/// Which API versions this server offers. Sonarr answers `current: "v5"`,
/// `deprecated: ["v3"]`; v3 isn't served here (D2), so `deprecated` is empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiInfoResource {
    pub current: String,
    pub deprecated: Vec<String>,
}

impl ApiInfoResource {
    #[must_use]
    pub fn current() -> Self {
        Self {
            current: "v5".to_owned(),
            deprecated: Vec::new(),
        }
    }
}

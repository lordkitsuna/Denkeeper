//! [`ErrorModel`]: the body of Sonarr's error responses.

use serde::Serialize;
use serde_json::Value;

/// Sonarr's `ErrorModel`. Upstream puts the full exception text, stack trace
/// included, in `description` for unexpected errors (FINDINGS.md); here
/// `description` only ever carries text written for the client.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorModel {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
}

impl ErrorModel {
    #[must_use]
    pub fn new(message: String) -> Self {
        Self {
            message,
            description: None,
            content: None,
        }
    }
}

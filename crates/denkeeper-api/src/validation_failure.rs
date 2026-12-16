//! [`ValidationFailure`]: one entry of a 400 validation response.

use serde::Serialize;
use serde_json::Value;

/// FluentValidation's `ValidationFailure` as Sonarr serializes it. A 400 for
/// invalid input is a JSON array of these.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationFailure {
    /// The resource property, in Sonarr's PascalCase (`Name`).
    pub property_name: String,
    pub error_message: String,
    pub attempted_value: Value,
    pub severity: Severity,
    /// FluentValidation's validator name, such as `NotEmptyValidator`.
    pub error_code: String,
}

/// FluentValidation's `Severity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl ValidationFailure {
    /// Sonarr's `NotBlank()` rule failing on `property_name`.
    #[must_use]
    pub fn not_blank(property_name: &str, attempted_value: Value) -> Self {
        Self {
            property_name: property_name.to_owned(),
            error_message: format!("'{property_name}' must not be empty."),
            attempted_value,
            severity: Severity::Error,
            error_code: "NotEmptyValidator".to_owned(),
        }
    }

    /// A custom property validator failing: `error_code` is its class name
    /// (`PathExistsValidator`), as FluentValidation reports it.
    #[must_use]
    pub fn rule(
        property_name: &str,
        error_code: &str,
        error_message: String,
        attempted_value: Value,
    ) -> Self {
        Self {
            property_name: property_name.to_owned(),
            error_message,
            attempted_value,
            severity: Severity::Error,
            error_code: error_code.to_owned(),
        }
    }
}

//! [`SettingsFailure`]: a settings value that fails validation.

/// One failed rule on a provider's settings, as upstream's settings
/// validators report it.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsFailure {
    /// The setting in upstream's PascalCase (`Host`, `TvCategory`); empty for
    /// failures not tied to one setting.
    pub property_name: String,
    pub message: String,
    pub attempted_value: serde_json::Value,
    /// FluentValidation's validator name.
    pub error_code: &'static str,
    /// Upstream's `DetailedDescription`, shown under the message.
    pub detailed_description: Option<String>,
    /// Upstream's `IsWarning`: a warning doesn't block saving.
    pub is_warning: bool,
}

impl SettingsFailure {
    #[must_use]
    pub fn new(
        property_name: &str,
        message: String,
        attempted_value: serde_json::Value,
        error_code: &'static str,
    ) -> Self {
        Self {
            property_name: property_name.to_owned(),
            message,
            attempted_value,
            error_code,
            detailed_description: None,
            is_warning: false,
        }
    }

    /// Marks it as upstream's `IsWarning`.
    #[must_use]
    pub fn warning(mut self) -> Self {
        self.is_warning = true;
        self
    }

    #[must_use]
    pub fn with_detail(mut self, detail: String) -> Self {
        self.detailed_description = Some(detail);
        self
    }
}

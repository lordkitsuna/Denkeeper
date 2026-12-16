//! SABnzbd's settings, their fields and upstream's validator.

use denkeeper_provider::FieldDefinition;
use denkeeper_provider::FieldType;
use denkeeper_provider::Privacy;
use denkeeper_provider::SelectOption;
use denkeeper_provider::SettingsFailure;
use denkeeper_provider::ValueKind;
use serde::Deserialize;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

use denkeeper_provider::settings_rules::{is_valid_host, starts_with_http_url};

/// Upstream's `SabnzbdSettings`, read from the stored field values.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SabnzbdSettings {
    pub host: String,
    pub port: i64,
    #[serde(default)]
    pub use_ssl: bool,
    pub url_base: Option<String>,
    pub api_key: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub tv_category: Option<String>,
    #[serde(default)]
    pub recent_tv_priority: i64,
    #[serde(default)]
    pub older_tv_priority: i64,
}

impl std::fmt::Debug for SabnzbdSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SabnzbdSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("use_ssl", &self.use_ssl)
            .field("url_base", &self.url_base)
            .field("tv_category", &self.tv_category)
            .finish_non_exhaustive()
    }
}

/// `SabnzbdPriority`.
pub(crate) const PRIORITY_DEFAULT: i64 = -100;

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.trim().is_empty())
}

impl SabnzbdSettings {
    pub(crate) fn from_stored(stored: &Map<String, Value>) -> Result<Self, serde_json::Error> {
        let mut full = Map::new();
        for definition in fields() {
            let value = stored
                .get(definition.name)
                .cloned()
                .unwrap_or(definition.default);
            full.insert(definition.name.to_owned(), value);
        }
        serde_json::from_value(Value::Object(full))
    }

    pub(crate) fn category(&self) -> Option<&str> {
        non_blank(self.tv_category.as_deref())
    }

    pub(crate) fn api_key(&self) -> Option<&str> {
        non_blank(self.api_key.as_deref())
    }
}

/// The fields in upstream's order, labels and help text in upstream's
/// English (`{appName}` is Denkeeper).
pub(crate) fn fields() -> Vec<FieldDefinition> {
    let priorities = || {
        vec![
            SelectOption::new(-100, "Default"),
            SelectOption::new(-2, "Paused"),
            SelectOption::new(-1, "Low"),
            SelectOption::new(0, "Normal"),
            SelectOption::new(1, "High"),
            SelectOption::new(2, "Force"),
        ]
    };
    vec![
        FieldDefinition::new("host", "Host", FieldType::Textbox, ValueKind::Text, json!("localhost")),
        FieldDefinition::new("port", "Port", FieldType::Textbox, ValueKind::Integer, json!(8080)),
        FieldDefinition::new("useSsl", "Use SSL", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Use secure connection when connection to Sabnzbd"),
        FieldDefinition::new("urlBase", "URL Base", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Adds a prefix to the Sabnzbd url, such as http://[host]:[port]/[urlBase]/api"),
        FieldDefinition::new("apiKey", "API Key", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::ApiKey),
        FieldDefinition::new("username", "Username", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::UserName),
        FieldDefinition::new("password", "Password", FieldType::Password, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::Password),
        FieldDefinition::new("tvCategory", "Category", FieldType::Textbox, ValueKind::Text, json!("tv"))
            .with_help_text("Adding a category specific to Denkeeper avoids conflicts with unrelated non-Denkeeper downloads. Using a category is optional, but strongly recommended."),
        FieldDefinition::new("recentTvPriority", "Recent Priority", FieldType::Select, ValueKind::Integer, json!(PRIORITY_DEFAULT))
            .with_help_text("Priority to use when grabbing episodes that aired within the last 14 days")
            .with_select_options(priorities()),
        FieldDefinition::new("olderTvPriority", "Older Priority", FieldType::Select, ValueKind::Integer, json!(PRIORITY_DEFAULT))
            .with_help_text("Priority to use when grabbing episodes that aired over 14 days ago")
            .with_select_options(priorities()),
    ]
}

/// Upstream's `SabnzbdSettingsValidator`, with FluentValidation's messages
/// and validator names.
pub(crate) fn validate(stored: &Map<String, Value>) -> Vec<SettingsFailure> {
    let mut failures = Vec::new();
    let text = |name: &str| stored.get(name).and_then(Value::as_str);
    let blank = |name: &str| text(name).is_none_or(|value| value.trim().is_empty());
    let value = |name: &str| stored.get(name).cloned().unwrap_or(Value::Null);

    let host = text("host");
    if host.is_none_or(|host| host.trim().is_empty()) {
        failures.push(SettingsFailure::new(
            "Host",
            "'Host' must not be empty.".to_owned(),
            value("host"),
            "NotEmptyValidator",
        ));
    }
    if !host.is_some_and(is_valid_host) {
        failures.push(SettingsFailure::new(
            "Host",
            "must be valid Host without http://".to_owned(),
            value("host"),
            "PredicateValidator",
        ));
    }
    let port = stored.get("port").and_then(Value::as_i64).unwrap_or(0);
    if !(1..=65535).contains(&port) {
        failures.push(SettingsFailure::new(
            "Port",
            format!("'Port' must be between 1 and 65535. You entered {port}."),
            json!(port),
            "InclusiveBetweenValidator",
        ));
    }
    if let Some(url_base) = text("urlBase").filter(|url_base| !url_base.trim().is_empty())
        && starts_with_http_url(url_base)
    {
        failures.push(SettingsFailure::new(
            "UrlBase",
            "Must be a valid URL path (ie: '/sonarr')".to_owned(),
            json!(url_base),
            "RegularExpressionValidator",
        ));
    }
    if blank("username") && blank("apiKey") {
        failures.push(SettingsFailure::new(
            "ApiKey",
            "API Key is required when username/password are not configured".to_owned(),
            value("apiKey"),
            "NotEmptyValidator",
        ));
    }
    if blank("apiKey") {
        for (name, property, message) in [
            (
                "username",
                "Username",
                "Username is required when API key is not configured",
            ),
            (
                "password",
                "Password",
                "Password is required when API key is not configured",
            ),
        ] {
            if blank(name) {
                failures.push(SettingsFailure::new(
                    property,
                    message.to_owned(),
                    value(name),
                    "NotEmptyValidator",
                ));
            }
        }
    }
    if blank("tvCategory") {
        failures.push(
            SettingsFailure::new(
                "TvCategory",
                "A category is recommended".to_owned(),
                value("tvCategory"),
                "NotEmptyValidator",
            )
            .warning(),
        );
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(value: Value) -> Map<String, Value> {
        value.as_object().expect("an object").clone()
    }

    #[test]
    fn validator_matches_upstream() {
        let ok = stored(json!({"host": "sab", "port": 8080, "apiKey": "k", "tvCategory": "tv"}));
        assert!(validate(&ok).is_empty(), "{:?}", validate(&ok));
        let bare = stored(json!({"host": "sab", "port": 8080}));
        let failures: Vec<(String, bool)> = validate(&bare)
            .into_iter()
            .map(|failure| (failure.property_name, failure.is_warning))
            .collect();
        assert_eq!(
            failures,
            [
                ("ApiKey".to_owned(), false),
                ("Username".to_owned(), false),
                ("Password".to_owned(), false),
                ("TvCategory".to_owned(), true),
            ]
        );
    }
}

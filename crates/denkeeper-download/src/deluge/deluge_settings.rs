//! Deluge's settings, their fields and upstream's validator.
// Ported from Sonarr's DelugeSettings.cs (Copyright (c) Team Sonarr, GPLv3).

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

use denkeeper_provider::settings_rules::is_valid_host;

/// Upstream's `DelugeSettings`, read from the stored field values.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DelugeSettings {
    pub host: String,
    pub port: i64,
    #[serde(default)]
    pub use_ssl: bool,
    pub url_base: Option<String>,
    pub password: Option<String>,
    pub tv_category: Option<String>,
    pub tv_imported_category: Option<String>,
    #[serde(default)]
    pub recent_tv_priority: i64,
    #[serde(default)]
    pub older_tv_priority: i64,
    #[serde(default)]
    pub add_paused: bool,
    pub download_directory: Option<String>,
    pub completed_directory: Option<String>,
}

impl std::fmt::Debug for DelugeSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DelugeSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("use_ssl", &self.use_ssl)
            .field("url_base", &self.url_base)
            .field("tv_category", &self.tv_category)
            .finish_non_exhaustive()
    }
}

/// `DelugePriority.First`: move a new torrent to the top of the queue.
pub(crate) const PRIORITY_FIRST: i64 = 1;

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.trim().is_empty())
}

impl DelugeSettings {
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

    pub(crate) fn imported_category(&self) -> Option<&str> {
        non_blank(self.tv_imported_category.as_deref())
    }

    pub(crate) fn download_directory(&self) -> Option<&str> {
        non_blank(self.download_directory.as_deref())
    }

    pub(crate) fn completed_directory(&self) -> Option<&str> {
        non_blank(self.completed_directory.as_deref())
    }
}

/// The fields in upstream's order, labels and help text in upstream's
/// English (`{appName}` is Denkeeper).
pub(crate) fn fields() -> Vec<FieldDefinition> {
    let priorities = || vec![SelectOption::new(0, "Last"), SelectOption::new(1, "First")];
    vec![
        FieldDefinition::new("host", "Host", FieldType::Textbox, ValueKind::Text, json!("localhost")),
        FieldDefinition::new("port", "Port", FieldType::Textbox, ValueKind::Integer, json!(8112)),
        FieldDefinition::new("useSsl", "Use SSL", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Use secure connection when connection to Deluge"),
        FieldDefinition::new("urlBase", "URL Base", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Adds a prefix to the deluge json url, see http://[host]:[port]/[urlBase]/json"),
        FieldDefinition::new("password", "Password", FieldType::Password, ValueKind::Text, json!("deluge"))
            .with_privacy(Privacy::Password),
        FieldDefinition::new("tvCategory", "Category", FieldType::Textbox, ValueKind::Text, json!("tv-sonarr"))
            .with_help_text("Adding a category specific to Denkeeper avoids conflicts with unrelated non-Denkeeper downloads. Using a category is optional, but strongly recommended."),
        FieldDefinition::new("tvImportedCategory", "Post-Import Category", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Category for Denkeeper to set after it has imported the download. Denkeeper will not remove torrents in that category even if seeding finished. Leave blank to keep same category."),
        FieldDefinition::new("recentTvPriority", "Recent Priority", FieldType::Select, ValueKind::Integer, json!(0))
            .with_help_text("Priority to use when grabbing episodes that aired within the last 14 days")
            .with_select_options(priorities()),
        FieldDefinition::new("olderTvPriority", "Older Priority", FieldType::Select, ValueKind::Integer, json!(0))
            .with_help_text("Priority to use when grabbing episodes that aired over 14 days ago")
            .with_select_options(priorities()),
        FieldDefinition::new("addPaused", "Add Paused", FieldType::Checkbox, ValueKind::Bool, json!(false)),
        FieldDefinition::new("downloadDirectory", "Download Directory", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Optional location to put downloads in, leave blank to use the default Deluge location"),
        FieldDefinition::new("completedDirectory", "Move When Completed Directory", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Optional location to move completed downloads to, leave blank to use the default Deluge location"),
    ]
}

/// Upstream's label rule `^[-a-z0-9]*$`.
fn valid_label(label: &str) -> bool {
    label
        .chars()
        .all(|c| c == '-' || c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Upstream's `DelugeSettingsValidator`, with FluentValidation's messages
/// and validator names.
pub(crate) fn validate(stored: &Map<String, Value>) -> Vec<SettingsFailure> {
    let mut failures = Vec::new();
    let text = |name: &str| stored.get(name).and_then(Value::as_str);

    let host = text("host");
    let host_value = stored.get("host").cloned().unwrap_or(Value::Null);
    if host.is_none_or(|host| host.trim().is_empty()) {
        failures.push(SettingsFailure::new(
            "Host",
            "'Host' must not be empty.".to_owned(),
            host_value.clone(),
            "NotEmptyValidator",
        ));
    }
    if !host.is_some_and(is_valid_host) {
        failures.push(SettingsFailure::new(
            "Host",
            "must be valid Host without http://".to_owned(),
            host_value,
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
    for (field, property) in [
        ("tvCategory", "TvCategory"),
        ("tvImportedCategory", "TvImportedCategory"),
    ] {
        if let Some(label) = text(field)
            && !valid_label(label)
        {
            failures.push(SettingsFailure::new(
                property,
                "Allowed characters a-z, 0-9 and -".to_owned(),
                json!(label),
                "RegularExpressionValidator",
            ));
        }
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
    fn defaults_fill_missing_settings() {
        let settings = DelugeSettings::from_stored(&Map::new()).expect("defaults are valid");
        assert_eq!(settings.port, 8112, "{settings:?}");
        assert_eq!(settings.password.as_deref(), Some("deluge"));
        assert_eq!(settings.category(), Some("tv-sonarr"));
        assert_eq!(settings.completed_directory(), None);
    }

    #[test]
    fn validator_matches_upstream() {
        let ok = stored(json!({"host": "box", "port": 8112, "tvCategory": "tv-sonarr2"}));
        assert!(validate(&ok).is_empty(), "{:?}", validate(&ok));
        let bad = stored(json!({
            "host": "http://box", "port": 70000,
            "tvCategory": "TV", "tvImportedCategory": "done_ok"
        }));
        let names: Vec<String> = validate(&bad)
            .into_iter()
            .map(|failure| failure.property_name)
            .collect();
        assert_eq!(names, ["Host", "Port", "TvCategory", "TvImportedCategory"]);
    }
}

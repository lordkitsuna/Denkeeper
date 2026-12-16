//! rTorrent's settings, their fields and upstream's validator.
// Ported from Sonarr's RTorrentSettings.cs (Copyright (c) Team Sonarr, GPLv3).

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

/// Upstream's `RTorrentSettings`, read from the stored field values.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RTorrentSettings {
    pub host: String,
    pub port: i64,
    #[serde(default)]
    pub use_ssl: bool,
    pub url_base: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub tv_category: Option<String>,
    pub tv_imported_category: Option<String>,
    pub tv_directory: Option<String>,
    #[serde(default)]
    pub recent_tv_priority: i64,
    #[serde(default)]
    pub older_tv_priority: i64,
    #[serde(default)]
    pub add_stopped: bool,
}

impl std::fmt::Debug for RTorrentSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RTorrentSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("use_ssl", &self.use_ssl)
            .field("url_base", &self.url_base)
            .field("tv_category", &self.tv_category)
            .finish_non_exhaustive()
    }
}

/// Upstream's `RTorrentPriority.Normal`: no priority command.
pub(crate) const PRIORITY_NORMAL: i64 = 2;

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.trim().is_empty())
}

impl RTorrentSettings {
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

    pub(crate) fn directory(&self) -> Option<&str> {
        non_blank(self.tv_directory.as_deref())
    }
}

/// The fields in upstream's order, labels and help text in upstream's
/// English (`{appName}` is Denkeeper).
pub(crate) fn fields() -> Vec<FieldDefinition> {
    let priorities = || {
        vec![
            SelectOption::new(0, "VeryLow"),
            SelectOption::new(1, "Low"),
            SelectOption::new(2, "Normal"),
            SelectOption::new(3, "High"),
        ]
    };
    vec![
        FieldDefinition::new("host", "Host", FieldType::Textbox, ValueKind::Text, json!("localhost")),
        FieldDefinition::new("port", "Port", FieldType::Textbox, ValueKind::Integer, json!(8080)),
        FieldDefinition::new("useSsl", "Use SSL", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Use secure connection when connection to rTorrent"),
        FieldDefinition::new("urlBase", "Url Path", FieldType::Textbox, ValueKind::Text, json!("RPC2"))
            .with_help_text("Path to the XMLRPC endpoint, see http(s)://[host]:[port]/[urlPath]. This is usually RPC2 or [path to ruTorrent]/plugins/rpc/rpc.php when using ruTorrent."),
        FieldDefinition::new("username", "Username", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::UserName),
        FieldDefinition::new("password", "Password", FieldType::Password, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::Password),
        FieldDefinition::new("tvCategory", "Category", FieldType::Textbox, ValueKind::Text, json!("tv-sonarr"))
            .with_help_text("Adding a category specific to Denkeeper avoids conflicts with unrelated non-Denkeeper downloads. Using a category is optional, but strongly recommended."),
        FieldDefinition::new("tvImportedCategory", "Post-Import Category", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Category for Denkeeper to set after it has imported the download. Denkeeper will not remove torrents in that category even if seeding finished. Leave blank to keep same category."),
        FieldDefinition::new("tvDirectory", "Directory", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Optional location to put downloads in, leave blank to use the default rTorrent location"),
        FieldDefinition::new("recentTvPriority", "Recent Priority", FieldType::Select, ValueKind::Integer, json!(PRIORITY_NORMAL))
            .with_help_text("Priority to use when grabbing episodes that aired within the last 14 days")
            .with_select_options(priorities()),
        FieldDefinition::new("olderTvPriority", "Older Priority", FieldType::Select, ValueKind::Integer, json!(PRIORITY_NORMAL))
            .with_help_text("Priority to use when grabbing episodes that aired over 14 days ago")
            .with_select_options(priorities()),
        FieldDefinition::new("addStopped", "Add Stopped", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Enabling will add torrents and magnets to rTorrent in a stopped state. This may break magnet files."),
    ]
}

/// Upstream's `RTorrentSettingsValidator`: host, port, and a warning
/// without a category.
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
    if text("tvCategory").is_none_or(|category| category.trim().is_empty()) {
        failures.push(
            SettingsFailure::new(
                "TvCategory",
                "A category is recommended".to_owned(),
                stored.get("tvCategory").cloned().unwrap_or(Value::Null),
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

    #[test]
    fn defaults_and_validator_follow_upstream() {
        let settings = RTorrentSettings::from_stored(&Map::new()).expect("defaults");
        assert_eq!(settings.port, 8080);
        assert_eq!(settings.url_base.as_deref(), Some("RPC2"));
        assert_eq!(settings.recent_tv_priority, PRIORITY_NORMAL);
        let blank = json!({"host": "box", "port": 8080, "tvCategory": ""});
        let failures = validate(blank.as_object().expect("an object"));
        assert_eq!(failures.len(), 1);
        assert!(failures[0].is_warning, "{failures:?}");
    }
}

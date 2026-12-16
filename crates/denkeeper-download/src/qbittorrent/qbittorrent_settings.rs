//! qBittorrent's settings, their fields and upstream's validator.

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

/// Upstream's `QBittorrentSettings`, read from the stored field values.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QBittorrentSettings {
    pub host: String,
    pub port: i64,
    #[serde(default)]
    pub use_ssl: bool,
    pub url_base: Option<String>,
    pub api_key: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub tv_category: Option<String>,
    pub tv_imported_category: Option<String>,
    #[serde(default)]
    pub recent_tv_priority: i64,
    #[serde(default)]
    pub older_tv_priority: i64,
    #[serde(default)]
    pub initial_state: i64,
    #[serde(default)]
    pub sequential_order: bool,
    #[serde(default)]
    pub first_and_last: bool,
    #[serde(default)]
    pub content_layout: i64,
    #[serde(default)]
    pub add_series_tags: bool,
    #[serde(default)]
    pub seed_time_type: i64,
}

impl std::fmt::Debug for QBittorrentSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("QBittorrentSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("use_ssl", &self.use_ssl)
            .field("url_base", &self.url_base)
            .field("tv_category", &self.tv_category)
            .finish_non_exhaustive()
    }
}

/// `QBittorrentPriority.First`.
pub(crate) const PRIORITY_FIRST: i64 = 1;
/// `QBittorrentState`.
pub(crate) const STATE_START: i64 = 0;
pub(crate) const STATE_FORCE_START: i64 = 1;
pub(crate) const STATE_STOP: i64 = 2;
/// `QBittorrentContentLayout`.
pub(crate) const LAYOUT_ORIGINAL: i64 = 1;
pub(crate) const LAYOUT_SUBFOLDER: i64 = 2;
/// `QBittorrentSeedTimeType.Inactive`.
pub(crate) const SEED_TIME_INACTIVE: i64 = 1;

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.trim().is_empty())
}

impl QBittorrentSettings {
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

    pub(crate) fn api_key(&self) -> Option<&str> {
        non_blank(self.api_key.as_deref())
    }

    pub(crate) fn username(&self) -> Option<&str> {
        non_blank(self.username.as_deref())
    }

    pub(crate) fn password(&self) -> Option<&str> {
        non_blank(self.password.as_deref())
    }
}

/// The fields in upstream's order, labels and help text in upstream's
/// English (`{appName}` is Denkeeper).
pub(crate) fn fields() -> Vec<FieldDefinition> {
    let priorities = || vec![SelectOption::new(0, "Last"), SelectOption::new(1, "First")];
    vec![
        FieldDefinition::new("host", "Host", FieldType::Textbox, ValueKind::Text, json!("localhost")),
        FieldDefinition::new("port", "Port", FieldType::Textbox, ValueKind::Integer, json!(8080)),
        FieldDefinition::new("useSsl", "Use SSL", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Use a secure connection. See Options -> Web UI -> 'Use HTTPS instead of HTTP' in qBittorrent."),
        FieldDefinition::new("urlBase", "URL Base", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Adds a prefix to the qBittorrent url, such as http://[host]:[port]/[urlBase]/api"),
        FieldDefinition::new("apiKey", "API Key", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::ApiKey),
        FieldDefinition::new("username", "Username", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::UserName),
        FieldDefinition::new("password", "Password", FieldType::Password, ValueKind::Text, Value::Null)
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
        FieldDefinition::new("initialState", "Initial State", FieldType::Select, ValueKind::Integer, json!(0))
            .with_help_text("Initial state for torrents added to qBittorrent. Note that Forced Torrents do not abide by seed restrictions")
            .with_select_options(vec![
                SelectOption::new(0, "Started"),
                SelectOption::new(1, "Force Started"),
                SelectOption::new(2, "Stopped"),
            ]),
        FieldDefinition::new("sequentialOrder", "Sequential Order", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Download in sequential order (qBittorrent 4.1.0+)"),
        FieldDefinition::new("firstAndLast", "First and Last First", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Download first and last pieces first (qBittorrent 4.1.0+)"),
        FieldDefinition::new("contentLayout", "Content Layout", FieldType::Select, ValueKind::Integer, json!(0))
            .with_help_text("Whether to use qBittorrent's configured content layout, the original layout from the torrent or always create a subfolder (qBittorrent 4.3.2+)")
            .with_select_options(vec![
                SelectOption::new(0, "Default"),
                SelectOption::new(1, "Original"),
                SelectOption::new(2, "Subfolder"),
            ]),
        FieldDefinition::new("addSeriesTags", "Add Series Tags", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Add series tags to new torrents added to the download client (qBittorrent 4.1.0+)"),
        FieldDefinition::new("seedTimeType", "Seed Time Type", FieldType::Select, ValueKind::Integer, json!(0))
            .with_help_text("Send the indexer's Seed Time to qBittorrent as a total or an inactive seeding time limit (Inactive requires qBittorrent 4.6.0+)")
            .with_select_options(vec![SelectOption::new(0, "Total"), SelectOption::new(1, "Inactive")]),
    ]
}

/// Upstream's category rule `^([^\\\/](\/?[^\\\/])*)?$`: no backslash, no
/// `//`, not starting or ending with `/`.
fn valid_category(category: &str) -> bool {
    category.is_empty()
        || (!category.contains('\\')
            && !category.contains("//")
            && !category.starts_with('/')
            && !category.ends_with('/'))
}

/// Upstream's `QBittorrentSettingsValidator`, with FluentValidation's
/// messages and validator names.
pub(crate) fn validate(stored: &Map<String, Value>) -> Vec<SettingsFailure> {
    let mut failures = Vec::new();
    let text = |name: &str| stored.get(name).and_then(Value::as_str);
    let filled = |name: &str| text(name).is_some_and(|value| !value.trim().is_empty());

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
    if filled("apiKey") {
        for (name, property, label) in [
            ("username", "Username", "Username"),
            ("password", "Password", "Password"),
        ] {
            if filled(name) {
                failures.push(SettingsFailure::new(
                    property,
                    format!("{label} must be empty when using API Key."),
                    stored.get(name).cloned().unwrap_or(Value::Null),
                    "EmptyValidator",
                ));
            }
        }
    }
    for (name, property) in [
        ("tvCategory", "TvCategory"),
        ("tvImportedCategory", "TvImportedCategory"),
    ] {
        if let Some(category) = text(name)
            && !valid_category(category)
        {
            failures.push(SettingsFailure::new(
                property,
                r"Can not contain '\', '//', or start/end with '/'".to_owned(),
                json!(category),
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
        let settings = QBittorrentSettings::from_stored(&Map::new()).expect("defaults are valid");
        assert_eq!((settings.host.as_str(), settings.port), ("localhost", 8080));
        assert_eq!(settings.category(), Some("tv-sonarr"));
        assert_eq!(settings.api_key(), None);
    }

    #[test]
    fn validator_matches_upstream() {
        let ok = stored(json!({"host": "qbit", "port": 8080, "tvCategory": "tv/sonarr"}));
        assert!(validate(&ok).is_empty(), "{:?}", validate(&ok));
        let bad = stored(json!({
            "host": "qbit", "port": 8080, "apiKey": "key", "username": "me", "password": "pw",
            "tvCategory": "/tv", "tvImportedCategory": "a//b"
        }));
        let failures: Vec<(String, String)> = validate(&bad)
            .into_iter()
            .map(|failure| (failure.property_name, failure.message))
            .collect();
        assert_eq!(
            failures,
            [
                (
                    "Username".to_owned(),
                    "Username must be empty when using API Key.".to_owned()
                ),
                (
                    "Password".to_owned(),
                    "Password must be empty when using API Key.".to_owned()
                ),
                (
                    "TvCategory".to_owned(),
                    r"Can not contain '\', '//', or start/end with '/'".to_owned()
                ),
                (
                    "TvImportedCategory".to_owned(),
                    r"Can not contain '\', '//', or start/end with '/'".to_owned()
                ),
            ]
        );
    }
}

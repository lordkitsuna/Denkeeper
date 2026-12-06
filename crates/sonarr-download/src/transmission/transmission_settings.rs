//! Transmission's settings, their fields and upstream's validator.

use serde::Deserialize;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use sonarr_provider::FieldDefinition;
use sonarr_provider::FieldType;
use sonarr_provider::Privacy;
use sonarr_provider::SelectOption;
use sonarr_provider::SettingsFailure;
use sonarr_provider::ValueKind;

/// Upstream's `TransmissionSettings`, read from the stored field values.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TransmissionSettings {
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
    pub add_paused: bool,
}

impl std::fmt::Debug for TransmissionSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TransmissionSettings")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("use_ssl", &self.use_ssl)
            .field("url_base", &self.url_base)
            .field("tv_category", &self.tv_category)
            .field("tv_directory", &self.tv_directory)
            .finish_non_exhaustive()
    }
}

/// `TransmissionPriority.First`: move a new torrent to the top of the queue.
pub(crate) const PRIORITY_FIRST: i64 = 1;

impl TransmissionSettings {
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

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.trim().is_empty())
}

/// The fields in upstream's order, labels and help text in upstream's
/// English (`{appName}` is sonarr-rs).
pub(crate) fn fields() -> Vec<FieldDefinition> {
    let priorities = || vec![SelectOption::new(0, "Last"), SelectOption::new(1, "First")];
    vec![
        FieldDefinition::new("host", "Host", FieldType::Textbox, ValueKind::Text, json!("localhost")),
        FieldDefinition::new("port", "Port", FieldType::Textbox, ValueKind::Integer, json!(9091)),
        FieldDefinition::new("useSsl", "Use SSL", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Use secure connection when connection to Transmission"),
        FieldDefinition::new("urlBase", "URL Base", FieldType::Textbox, ValueKind::Text, json!("/transmission/"))
            .with_help_text("Adds a prefix to the Transmission rpc url, eg http://[host]:[port]/[urlBase]/rpc, defaults to '/transmission/'"),
        FieldDefinition::new("username", "Username", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::UserName),
        FieldDefinition::new("password", "Password", FieldType::Password, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::Password),
        FieldDefinition::new("tvCategory", "Category", FieldType::Textbox, ValueKind::Text, json!("tv-sonarr"))
            .with_help_text("Adding a category specific to sonarr-rs avoids conflicts with unrelated non-sonarr-rs downloads. Using a category is optional, but strongly recommended. Transmission 4.0 and newer applies the category as a label; earlier versions create a [category] subdirectory in the output directory."),
        FieldDefinition::new("tvImportedCategory", "Post-Import Category", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Category for sonarr-rs to set after it has imported the download. sonarr-rs will not remove torrents in that category even if seeding finished. Leave blank to keep same category."),
        FieldDefinition::new("tvDirectory", "Directory", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Optional location to put downloads in, leave blank to use the default Transmission location"),
        FieldDefinition::new("recentTvPriority", "Recent Priority", FieldType::Select, ValueKind::Integer, json!(0))
            .with_help_text("Priority to use when grabbing episodes that aired within the last 14 days")
            .with_select_options(priorities()),
        FieldDefinition::new("olderTvPriority", "Older Priority", FieldType::Select, ValueKind::Integer, json!(0))
            .with_help_text("Priority to use when grabbing episodes that aired over 14 days ago")
            .with_select_options(priorities()),
        FieldDefinition::new("addPaused", "Add Paused", FieldType::Checkbox, ValueKind::Bool, json!(false)),
    ]
}

/// Upstream's `TransmissionSettingsValidator`, with FluentValidation's
/// messages and validator names.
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

    if let Some(url_base) = text("urlBase") {
        if starts_with_http_url(url_base) {
            failures.push(SettingsFailure::new(
                "UrlBase",
                "Must be a valid URL path (ie: '/sonarr')".to_owned(),
                json!(url_base),
                "RegularExpressionValidator",
            ));
        }
    }

    if let Some(category) = text("tvCategory") {
        let body = category.strip_prefix('.').unwrap_or(category);
        if !body.chars().all(|c| c == '-' || c.is_ascii_alphabetic()) {
            failures.push(SettingsFailure::new(
                "TvCategory",
                "Allowed characters a-z and -".to_owned(),
                json!(category),
                "RegularExpressionValidator",
            ));
        }
    }
    failures
}

/// Upstream's `IsValidHost`: a name of `[-_a-z0-9.]`, or an IP address
/// (IPv6 in brackets or bare).
fn is_valid_host(host: &str) -> bool {
    if !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return true;
    }
    let address = host
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host);
    address.parse::<std::net::IpAddr>().is_ok() && (address == host || address.contains(':'))
}

/// Upstream's URL base rule `^(?!\/?https?://[-_a-z0-9.]+)`, case-insensitive.
fn starts_with_http_url(url_base: &str) -> bool {
    let lower = url_base.to_ascii_lowercase();
    let rest = lower.strip_prefix('/').unwrap_or(&lower);
    let after = rest
        .strip_prefix("https://")
        .or_else(|| rest.strip_prefix("http://"));
    after.is_some_and(|after| {
        after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(value: Value) -> Map<String, Value> {
        value.as_object().expect("an object").clone()
    }

    #[test]
    fn defaults_fill_missing_settings() {
        let settings = TransmissionSettings::from_stored(&Map::new()).expect("defaults are valid");
        assert_eq!(settings.host, "localhost", "{settings:?}");
        assert_eq!(settings.port, 9091, "{settings:?}");
        assert_eq!(settings.category(), Some("tv-sonarr"), "{settings:?}");
    }

    #[test]
    fn validator_matches_upstream() {
        let ok = stored(
            json!({"host": "192.168.1.5", "port": 9091, "urlBase": "/transmission/", "tvCategory": "tv-sonarr"}),
        );
        assert!(validate(&ok).is_empty(), "{:?}", validate(&ok));
        let ipv6 = stored(json!({"host": "[::1]", "port": 1}));
        assert!(validate(&ipv6).is_empty(), "{:?}", validate(&ipv6));

        let bad = stored(
            json!({"host": "http://box", "port": 0, "urlBase": "https://box/x", "tvCategory": "tv_sonarr"}),
        );
        let failures = validate(&bad);
        let names: Vec<&str> = failures.iter().map(|f| f.property_name.as_str()).collect();
        assert_eq!(
            names,
            ["Host", "Port", "UrlBase", "TvCategory"],
            "{:?}",
            validate(&bad)
        );

        let blank = stored(json!({"host": "", "port": 9091}));
        let codes: Vec<&str> = validate(&blank).iter().map(|f| f.error_code).collect();
        assert_eq!(
            codes,
            ["NotEmptyValidator", "PredicateValidator"],
            "both host rules fail, as upstream"
        );
    }
}

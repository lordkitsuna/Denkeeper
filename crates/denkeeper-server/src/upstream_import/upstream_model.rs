//! The upstream tables' rows that the Sonarr, Radarr and Lidarr readers
//! (D35, D176, D177) read alike, typed: tags, quality definitions,
//! custom formats, delay profiles, remote path mappings, providers and
//! auto tagging rules.

use denkeeper_profiles::custom_format::StoredSpecification;
use serde_json::{Map, Value};

use super::row_values::{flag, ids, int, json, optional_int, text};
use super::sqlite_reader::Row;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamDelayProfile {
    pub id: i32,
    pub enable_usenet: bool,
    pub enable_torrent: bool,
    /// `usenet` or `torrent` (Sonarr stores 1 or 2).
    pub preferred_protocol: &'static str,
    pub usenet_delay: i32,
    pub torrent_delay: i32,
    pub bypass_if_highest_quality: bool,
    pub bypass_if_above_custom_format_score: bool,
    pub minimum_custom_format_score: i32,
    pub tags: Vec<i32>,
}

/// A remote path mapping (D41), as Sonarr saved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamRemotePathMapping {
    pub host: String,
    pub remote_path: String,
    pub local_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamTag {
    pub id: i32,
    pub label: String,
}

/// Sizes in MB per minute, as upstream's.
#[derive(Debug, Clone, PartialEq)]
pub struct UpstreamQualityDefinition {
    pub quality_id: i32,
    pub title: String,
    pub min_size: Option<f64>,
    pub max_size: Option<f64>,
    pub preferred_size: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UpstreamCustomFormat {
    pub id: i32,
    pub name: String,
    pub include_when_renaming: bool,
    /// In Denkeeper's stored shape (`implementation`, `fields` by name).
    pub specifications: Vec<StoredSpecification>,
    /// Conditions upstream stored without a type or body, as stored:
    /// left out, and warned of.
    pub dropped_conditions: Vec<String>,
}

/// An indexer or download client: upstream's provider definition.
#[derive(Debug, Clone, PartialEq)]
pub struct UpstreamProvider {
    pub id: i32,
    pub name: String,
    pub implementation: String,
    pub config_contract: String,
    /// Upstream's settings with nested objects flattened to the API's
    /// field names (`seedCriteria.seedRatio`); enums as Sonarr stored them.
    pub settings: Map<String, Value>,
    pub tags: Vec<i32>,
    pub priority: i32,
    /// Download clients.
    pub enable: bool,
    pub remove_completed_downloads: bool,
    pub remove_failed_downloads: bool,
    /// Indexers.
    pub enable_rss: bool,
    pub enable_automatic_search: bool,
    pub enable_interactive_search: bool,
    pub download_client_id: Option<i32>,
    pub season_search_maximum_single_episode_age: i32,
    /// Connections: the events whose `On…` column is set (`Grab`,
    /// `SeriesAdd`), and whether health warnings are sent too.
    pub events: Vec<String>,
    pub include_health_warnings: bool,
}

/// An auto tagging rule; conditions in the stored `{type, body}` form
/// read as custom format conditions are, ids still Radarr's.
#[derive(Debug, Clone, PartialEq)]
pub struct UpstreamAutoTag {
    pub name: String,
    pub remove_tags_automatically: bool,
    pub tags: Vec<i32>,
    pub conditions: Vec<StoredSpecification>,
    /// Conditions upstream stored without a type or body, as stored:
    /// left out, and warned of.
    pub dropped_conditions: Vec<String>,
}

/// Radarr's and Lidarr's provider columns: their indexers have no season
/// search age.
pub(crate) const PROVIDER_COLUMNS: [&str; 14] = [
    "Id",
    "Name",
    "Implementation",
    "ConfigContract",
    "Settings",
    "Tags",
    "Priority",
    "Enable",
    "RemoveCompletedDownloads",
    "RemoveFailedDownloads",
    "EnableRss",
    "EnableAutomaticSearch",
    "EnableInteractiveSearch",
    "DownloadClientId",
];

pub(crate) fn provider(row: &Row) -> UpstreamProvider {
    let mut settings = Map::new();
    if let Value::Object(stored) = json(row, "Settings") {
        flatten("", stored, &mut settings);
    }
    UpstreamProvider {
        id: int(row, "Id"),
        name: text(row, "Name").unwrap_or_default(),
        implementation: text(row, "Implementation").unwrap_or_default(),
        config_contract: text(row, "ConfigContract").unwrap_or_default(),
        settings,
        tags: ids(&json(row, "Tags")),
        priority: optional_int(row, "Priority").unwrap_or(25),
        enable: row.get("Enable").is_none_or(Value::is_null) || flag(row, "Enable"),
        remove_completed_downloads: optional_int(row, "RemoveCompletedDownloads")
            .is_none_or(|v| v != 0),
        remove_failed_downloads: optional_int(row, "RemoveFailedDownloads").is_none_or(|v| v != 0),
        enable_rss: flag(row, "EnableRss"),
        enable_automatic_search: flag(row, "EnableAutomaticSearch"),
        enable_interactive_search: flag(row, "EnableInteractiveSearch"),
        download_client_id: optional_int(row, "DownloadClientId").filter(|id| *id > 0),
        season_search_maximum_single_episode_age: int(row, "SeasonSearchMaximumSingleEpisodeAge"),
        events: Vec::new(),
        include_health_warnings: false,
    }
}

/// Nested settings objects to the API's dotted field names; lists and
/// values stay as they are.
fn flatten(prefix: &str, object: Map<String, Value>, into: &mut Map<String, Value>) {
    for (key, value) in object {
        let name = if prefix.is_empty() {
            key
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            Value::Object(inner) => flatten(&name, inner, into),
            other => {
                into.insert(name, other);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json as js;

    #[test]
    fn settings_flatten_to_field_names() {
        let mut flat = Map::new();
        let Value::Object(stored) = js!({
            "baseUrl": "http://jackett:9117/api/v2.0/indexers/all/results/torznab",
            "categories": [5030, 5040],
            "seedCriteria": {"seedRatio": 1.5, "seedTime": 60}
        }) else {
            unreachable!()
        };
        flatten("", stored, &mut flat);
        assert_eq!(flat["seedCriteria.seedRatio"], 1.5);
        assert_eq!(flat["seedCriteria.seedTime"], 60);
        assert_eq!(flat["categories"], js!([5030, 5040]));
        assert!(
            !flat.contains_key("seedCriteria"),
            "a nested object flattens into its fields, not itself: {flat:?}"
        );
    }
}

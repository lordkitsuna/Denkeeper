//! Another Sonarr (upstream's `ImportLists/Sonarr`: `SonarrImport`,
//! `SonarrSettings`, `SonarrV3Proxy`): its series through `/api/v3`,
//! filtered by its quality profiles, tags and root folders.

use denkeeper_provider::{FieldDefinition, FieldType, Privacy, SettingsFailure, ValueKind};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::list_http;
use crate::{ImportListError, ImportListItem, SeasonMonitoring};

pub(crate) fn fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new(
            "baseUrl",
            "Full URL",
            FieldType::Textbox,
            ValueKind::Text,
            json!(""),
        )
        .with_help_text("URL, including port, of the Sonarr instance to import from"),
        FieldDefinition::new(
            "apiKey",
            "API Key",
            FieldType::Textbox,
            ValueKind::Text,
            json!(""),
        )
        .with_help_text("API Key of the Sonarr instance to import from")
        .with_privacy(Privacy::ApiKey),
        FieldDefinition::new(
            "syncSeasonMonitoring",
            "Sync Season Monitoring",
            FieldType::Checkbox,
            ValueKind::Bool,
            json!(false),
        )
        .with_help_text(
            "Sync season monitoring from Sonarr instance, if enabled 'Monitor' will be ignored",
        ),
        FieldDefinition::new(
            "profileIds",
            "Quality Profiles",
            FieldType::Select,
            ValueKind::IntegerList,
            json!([]),
        )
        .with_help_text("Quality Profiles from the source instance to import from")
        .with_options_action("getProfiles"),
        FieldDefinition::new(
            "tagIds",
            "Tags",
            FieldType::Select,
            ValueKind::IntegerList,
            json!([]),
        )
        .with_help_text("Tags from the source instance to import from")
        .with_options_action("getTags"),
        FieldDefinition::new(
            "rootFolderPaths",
            "Root Folders",
            FieldType::Select,
            ValueKind::TextList,
            json!([]),
        )
        .with_help_text("Root Folders from the source instance to import from")
        .with_options_action("getRootFolders"),
        FieldDefinition::new(
            "languageProfileIds",
            "Language Profiles",
            FieldType::Select,
            ValueKind::IntegerList,
            json!([]),
        )
        .with_help_text("Language Profiles from the source instance to import from")
        .with_options_action("getLanguageProfiles"),
    ]
}

/// `SonarrSettingsValidator`: a root URL and an API key.
pub(crate) fn validate(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let url = settings.get("baseUrl").cloned().unwrap_or(Value::Null);
    let mut failures = list_http::root_url_failures("BaseUrl", "Base Url", &url);
    let key = settings.get("apiKey").cloned().unwrap_or(Value::Null);
    if key.as_str().is_none_or(|key| key.trim().is_empty()) {
        failures.push(SettingsFailure::new(
            "ApiKey",
            "'Api Key' must not be empty.".to_owned(),
            key,
            "NotEmptyValidator",
        ));
    }
    failures
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RemoteSeason {
    season_number: i32,
    monitored: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RemoteSeries {
    title: String,
    tvdb_id: i32,
    quality_profile_id: i32,
    language_profile_id: i32,
    root_folder_path: Option<String>,
    seasons: Vec<RemoteSeason>,
    tags: Vec<i32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Named {
    id: i32,
    name: Option<String>,
    label: Option<String>,
    path: Option<String>,
}

/// The settings a fetch reads.
#[derive(Debug, Clone)]
pub(crate) struct SonarrList {
    base_url: String,
    api_key: String,
    sync_season_monitoring: bool,
    profile_ids: Vec<i32>,
    tag_ids: Vec<i32>,
    root_folder_paths: Vec<String>,
    language_profile_ids: Vec<i32>,
}

fn ints(settings: &Map<String, Value>, name: &str) -> Vec<i32> {
    settings
        .get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_i64().and_then(|id| i32::try_from(id).ok()))
        .collect()
}

impl SonarrList {
    pub(crate) fn new(settings: &Map<String, Value>) -> Self {
        let text = |name: &str| {
            settings
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Self {
            base_url: text("baseUrl"),
            api_key: text("apiKey"),
            sync_season_monitoring: settings
                .get("syncSeasonMonitoring")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            profile_ids: ints(settings, "profileIds"),
            tag_ids: ints(settings, "tagIds"),
            root_folder_paths: settings
                .get("rootFolderPaths")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            language_profile_ids: ints(settings, "languageProfileIds"),
        }
    }

    /// Upstream's `Execute`: nothing without a URL and key.
    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        resource: &str,
    ) -> Result<Vec<T>, ImportListError> {
        if self.base_url.trim().is_empty() || self.api_key.trim().is_empty() {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            resource.trim_start_matches('/')
        );
        let response = list_http::client(false)?
            .get(url)
            .header("Accept", "application/json")
            .header("X-Api-Key", &self.api_key)
            .send()
            .await?;
        let body = list_http::body(response).await?;
        serde_json::from_str(&body).map_err(|error| ImportListError::Parse(error.to_string()))
    }

    pub(crate) async fn fetch(&self) -> Result<Vec<ImportListItem>, ImportListError> {
        let series: Vec<RemoteSeries> = self.get("/api/v3/series").await?;
        let mut items = Vec::new();
        for remote in series {
            if !self.profile_ids.is_empty()
                && !self.profile_ids.contains(&remote.quality_profile_id)
            {
                continue;
            }
            if !self.language_profile_ids.is_empty()
                && !self
                    .language_profile_ids
                    .contains(&remote.language_profile_id)
            {
                continue;
            }
            if !self.tag_ids.is_empty() && !self.tag_ids.iter().any(|tag| remote.tags.contains(tag))
            {
                continue;
            }
            let root = remote
                .root_folder_path
                .clone()
                .unwrap_or_default()
                .to_lowercase();
            if !self.root_folder_paths.is_empty()
                && !self
                    .root_folder_paths
                    .iter()
                    .any(|path| root.contains(&path.to_lowercase()))
            {
                continue;
            }
            items.push(ImportListItem {
                title: remote.title,
                tvdb_id: remote.tvdb_id,
                seasons: if self.sync_season_monitoring {
                    remote
                        .seasons
                        .iter()
                        .map(|season| SeasonMonitoring {
                            season_number: season.season_number,
                            monitored: season.monitored,
                        })
                        .collect()
                } else {
                    Vec::new()
                },
                ..ImportListItem::default()
            });
        }
        Ok(items)
    }

    /// `SonarrV3Proxy.Test`.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        match self.get::<Value>("/api/v3/series").await {
            Ok(_) => Vec::new(),
            Err(ImportListError::Status { status: 401, .. }) => vec![SettingsFailure::new(
                "ApiKey",
                "API Key is invalid".to_owned(),
                Value::Null,
                "",
            )],
            Err(ImportListError::Status { redirect: true, .. }) => vec![SettingsFailure::new(
                "BaseUrl",
                "Sonarr URL is invalid, are you missing a URL base?".to_owned(),
                Value::Null,
                "",
            )],
            Err(error) => vec![unable_to_connect(&error)],
        }
    }

    /// Upstream's `RequestAction`: the remote's profiles, tags and root
    /// folders as select options.
    pub(crate) async fn action(&self, name: &str) -> Value {
        if self.api_key.trim().is_empty() {
            return json!({"devices": []});
        }
        let (resource, label): (&str, fn(&Named) -> Option<String>) = match name {
            "getProfiles" => ("/api/v3/qualityprofile", |named| named.name.clone()),
            "getLanguageProfiles" => ("/api/v3/languageprofile", |named| named.name.clone()),
            "getTags" => ("/api/v3/tag", |named| named.label.clone()),
            "getRootFolders" => ("api/v3/rootfolder", |named| named.path.clone()),
            _ => return json!({}),
        };
        let mut found: Vec<Named> = self.get(resource).await.unwrap_or_default();
        found.sort_by_key(|named| label(named).unwrap_or_default().to_lowercase());
        let options: Vec<Value> = found
            .iter()
            .map(|named| {
                let name = label(named).unwrap_or_default();
                let value = if resource.ends_with("rootfolder") {
                    json!(name)
                } else {
                    json!(named.id)
                };
                json!({"value": value, "name": name})
            })
            .collect();
        json!({"options": options})
    }
}

/// Upstream's `ImportListsValidationUnableToConnectException`.
pub(crate) fn unable_to_connect(error: &ImportListError) -> SettingsFailure {
    SettingsFailure::new(
        "",
        format!(
            "Unable to connect to import list: {error}. Check the log surrounding this error for details."
        ),
        Value::Null,
        "",
    )
}

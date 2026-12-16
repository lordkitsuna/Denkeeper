//! A custom list (upstream's `ImportLists/Custom`): a JSON array of
//! `{title, tvdbId, tmdbId, imdbId}` at a URL.

use denkeeper_provider::{FieldDefinition, FieldType, SettingsFailure, ValueKind};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::list_http;
use crate::sonarr_list::unable_to_connect;
use crate::{ImportListError, ImportListItem};

pub(crate) fn fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new(
            "baseUrl",
            "List URL",
            FieldType::Textbox,
            ValueKind::Text,
            json!(""),
        )
        .with_help_text("The URL for the series list"),
    ]
}

/// `CustomSettingsValidator`: a root URL.
pub(crate) fn validate(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let url = settings.get("baseUrl").cloned().unwrap_or(Value::Null);
    list_http::root_url_failures("BaseUrl", "Base Url", &url)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CustomSeries {
    title: Option<String>,
    tvdb_id: i32,
    tmdb_id: i32,
    imdb_id: Option<String>,
}

pub(crate) struct CustomList {
    url: String,
}

impl CustomList {
    pub(crate) fn new(settings: &Map<String, Value>) -> Self {
        Self {
            url: settings
                .get("baseUrl")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }
    }

    async fn series(&self) -> Result<Vec<CustomSeries>, ImportListError> {
        if self.url.trim().is_empty() {
            return Ok(Vec::new());
        }
        let response = list_http::client(true)?
            .get(self.url.trim_end_matches('/'))
            .header("Accept", "application/json")
            .send()
            .await?;
        let body = list_http::body(response).await?;
        serde_json::from_str(&body).map_err(|error| ImportListError::Parse(error.to_string()))
    }

    pub(crate) async fn fetch(&self) -> Result<Vec<ImportListItem>, ImportListError> {
        Ok(self
            .series()
            .await?
            .into_iter()
            .map(|series| ImportListItem {
                title: series
                    .title
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| format!("TvdbId: {}", series.tvdb_id)),
                tvdb_id: series.tvdb_id,
                tmdb_id: series.tmdb_id,
                imdb_id: series.imdb_id.filter(|id| !id.trim().is_empty()),
                ..ImportListItem::default()
            })
            .collect())
    }

    /// `CustomImportProxy.Test`.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        match self.series().await {
            Ok(_) => Vec::new(),
            Err(ImportListError::Status { status: 401, .. }) => vec![SettingsFailure::new(
                "BaseUrl",
                "Authentication Failure".to_owned(),
                Value::Null,
                "",
            )],
            Err(ImportListError::Status { status, .. }) => vec![SettingsFailure::new(
                "BaseUrl",
                format!("Unable to make the request to that URL. StatusCode: {status}"),
                Value::Null,
                "",
            )],
            Err(error) => vec![unable_to_connect(&error)],
        }
    }
}

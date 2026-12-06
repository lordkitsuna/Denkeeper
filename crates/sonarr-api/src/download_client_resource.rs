//! Download client resources (`Sonarr.Api.V5/DownloadClient`, `Provider`)
//! and the field lists they carry (`Sonarr.Http/ClientSchema/Field`).

use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use sonarr_provider::FieldValue;

use crate::ValidationFailure;

/// Upstream's `Field`. Nulls are left out, as everywhere in v5.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldResource {
    pub order: i32,
    pub name: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help_text_warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help_link: Option<String>,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub value: Value,
    #[serde(rename = "type")]
    pub kind: String,
    pub advanced: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select_options: Option<Vec<SelectOptionResource>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select_options_provider_action: Option<String>,
    pub privacy: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    pub is_float: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectOptionResource {
    pub value: i32,
    pub name: String,
    pub order: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl FieldResource {
    /// The field at position `order` (upstream renumbers from 0).
    #[must_use]
    pub fn from_value(order: i32, field: &FieldValue<'_>) -> Self {
        let definition = field.definition;
        let select_options = if definition.select_options.is_empty() {
            None
        } else {
            let mut options = Vec::with_capacity(definition.select_options.len());
            for option in &definition.select_options {
                options.push(SelectOptionResource {
                    value: option.value,
                    name: option.name.clone(),
                    order: option.order,
                    hint: option.hint.clone(),
                });
            }
            Some(options)
        };
        Self {
            order,
            name: definition.name.to_owned(),
            label: definition.label.clone(),
            unit: definition.unit.map(str::to_owned),
            help_text: definition.help_text.clone(),
            help_text_warning: definition.help_text_warning.clone(),
            help_link: definition.help_link.map(str::to_owned),
            value: field.value.clone(),
            kind: definition.kind.as_str().to_owned(),
            advanced: definition.advanced,
            select_options,
            select_options_provider_action: definition
                .select_options_provider_action
                .map(str::to_owned),
            privacy: definition.privacy.as_str().to_owned(),
            placeholder: definition.placeholder.map(str::to_owned),
            is_float: matches!(
                definition.value_kind,
                sonarr_provider::ValueKind::Float | sonarr_provider::ValueKind::OptionalFloat
            ),
        }
    }
}

/// Upstream's `DownloadClientResource`. `message` is never set by the
/// clients here, so it is left out.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadClientResource {
    pub id: i32,
    pub name: String,
    pub fields: Vec<FieldResource>,
    pub implementation_name: String,
    pub implementation: String,
    pub config_contract: String,
    pub info_link: String,
    pub tags: Vec<i32>,
    pub presets: Vec<DownloadClientResource>,
    pub enable: bool,
    pub protocol: String,
    pub priority: i32,
    pub remove_completed_downloads: bool,
    pub remove_failed_downloads: bool,
}

/// A download client as sent to create, update or test one. Missing values
/// take C#'s defaults, as upstream's binder gives them.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadClientRequest {
    pub id: i32,
    pub name: Option<String>,
    pub fields: Option<Vec<FieldRequest>>,
    pub implementation: Option<String>,
    pub config_contract: Option<String>,
    pub tags: Option<Vec<i32>>,
    pub enable: bool,
    pub priority: i32,
    pub remove_completed_downloads: bool,
    pub remove_failed_downloads: bool,
}

/// A field as sent: only `name` and `value` are read.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FieldRequest {
    pub name: String,
    pub value: Value,
}

/// Upstream's `DownloadClientBulkResource`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadClientBulkRequest {
    pub ids: Vec<i32>,
    pub tags: Option<Vec<i32>>,
    pub apply_tags: Option<String>,
    pub enable: Option<bool>,
    pub priority: Option<i32>,
    pub remove_completed_downloads: Option<bool>,
    pub remove_failed_downloads: Option<bool>,
}

/// Upstream's `ProviderTestAllResult`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTestAllResult {
    pub id: i32,
    pub is_valid: bool,
    pub validation_failures: Vec<ValidationFailure>,
}

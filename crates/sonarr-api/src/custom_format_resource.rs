//! Custom format resources (`Sonarr.Api.V5/CustomFormats`; D27).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::FieldResource;

/// Upstream's `CustomFormatSpecificationSchema`: a condition with its
/// fields; `presets` only in `schema`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomFormatSpecificationSchema {
    pub name: String,
    pub implementation: String,
    pub implementation_name: String,
    pub info_link: String,
    pub negate: bool,
    pub required: bool,
    pub fields: Vec<FieldResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presets: Option<Vec<CustomFormatSpecificationSchema>>,
}

/// Upstream's `CustomFormatResource` as served.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomFormatResource {
    pub id: i32,
    pub name: String,
    pub include_custom_format_when_renaming: bool,
    pub specifications: Vec<CustomFormatSpecificationSchema>,
}

/// A field as a request sends it: only the name and value count.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FieldInput {
    pub name: String,
    pub value: Value,
}

/// A condition as a request sends it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SpecificationInput {
    pub name: Option<String>,
    pub implementation: String,
    pub negate: bool,
    pub required: bool,
    pub fields: Vec<FieldInput>,
}

/// The create and update body.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomFormatRequest {
    pub id: i32,
    pub name: Option<String>,
    pub include_custom_format_when_renaming: Option<bool>,
    pub specifications: Option<Vec<SpecificationInput>>,
}

/// Upstream's `CustomFormatBulkResource`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CustomFormatBulkResource {
    pub ids: Vec<i32>,
    pub include_custom_format_when_renaming: Option<bool>,
}

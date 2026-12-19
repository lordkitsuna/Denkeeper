//! Auto tagging resources (`Sonarr.Api.V5/AutoTagging`; D122).

use serde::{Deserialize, Serialize};

use crate::{FieldResource, SpecificationInput};

/// Upstream's `AutoTaggingSpecificationSchema`: a condition with its
/// fields.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoTaggingSpecificationSchema {
    pub name: String,
    pub implementation: String,
    pub implementation_name: String,
    pub negate: bool,
    pub required: bool,
    pub fields: Vec<FieldResource>,
}

/// Upstream's `AutoTaggingResource` as served.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoTaggingResource {
    pub id: i32,
    pub name: String,
    pub remove_tags_automatically: bool,
    pub tags: Vec<i32>,
    pub specifications: Vec<AutoTaggingSpecificationSchema>,
}

/// The create and update body; conditions as custom formats send theirs.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AutoTaggingRequest {
    pub id: i32,
    pub name: Option<String>,
    pub remove_tags_automatically: bool,
    pub tags: Option<Vec<i32>>,
    pub specifications: Option<Vec<SpecificationInput>>,
}

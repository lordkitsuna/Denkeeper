//! Quality profile and quality definition resources
//! (`Sonarr.Api.V5/Profiles/Quality`, `Sonarr.Api.V5/Qualities`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sonarr_parser::quality::Quality;
use sonarr_profiles::{ProfileItem, QualityProfile};

/// Upstream's `Quality` as the API shows it. On input only `id` counts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QualityResource {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub source: Value,
    pub resolution: i32,
}

impl From<Quality> for QualityResource {
    fn from(quality: Quality) -> Self {
        Self {
            id: quality.id,
            name: Some(quality.name.to_owned()),
            source: serde_json::to_value(quality.source).unwrap_or(Value::Null),
            resolution: quality.resolution,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QualityProfileQualityItemResource {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<QualityResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<QualityProfileQualityItemResource>>,
    pub allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preferred_size: Option<f64>,
}

/// Custom formats don't exist yet (D24): always an empty list out, ignored in.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProfileFormatItemResource {
    pub id: i32,
    pub format: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub score: i32,
}

/// Upstream's v5 `QualityProfileResource`; also the create and update body.
/// Absent fields take C#'s defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QualityProfileResource {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub upgrade_allowed: bool,
    pub cutoff: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<QualityProfileQualityItemResource>>,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub min_upgrade_format_score: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_items: Option<Vec<ProfileFormatItemResource>>,
}

impl From<&ProfileItem> for QualityProfileQualityItemResource {
    fn from(item: &ProfileItem) -> Self {
        Self {
            id: item.id,
            name: item.name.clone(),
            quality: item.quality.map(QualityResource::from),
            items: Some(item.items.iter().map(Self::from).collect()),
            allowed: item.allowed,
            min_size: item.min_size,
            max_size: item.max_size,
            preferred_size: item.preferred_size,
        }
    }
}

impl From<&QualityProfile> for QualityProfileResource {
    fn from(profile: &QualityProfile) -> Self {
        Self {
            id: profile.id,
            name: Some(profile.name.clone()),
            upgrade_allowed: profile.upgrade_allowed,
            cutoff: profile.cutoff,
            items: Some(
                profile
                    .items
                    .iter()
                    .map(QualityProfileQualityItemResource::from)
                    .collect(),
            ),
            min_format_score: profile.min_format_score,
            cutoff_format_score: profile.cutoff_format_score,
            min_upgrade_format_score: profile.min_upgrade_format_score,
            format_items: Some(Vec::new()),
        }
    }
}

impl QualityProfileQualityItemResource {
    fn to_model(&self) -> Result<ProfileItem, i32> {
        let quality = match &self.quality {
            Some(quality) => Some(Quality::by_id(quality.id).ok_or(quality.id)?),
            None => None,
        };
        Ok(ProfileItem {
            id: self.id,
            name: self.name.clone(),
            quality,
            items: self
                .items
                .iter()
                .flatten()
                .map(Self::to_model)
                .collect::<Result<_, _>>()?,
            allowed: self.allowed,
            min_size: self.min_size,
            max_size: self.max_size,
            preferred_size: self.preferred_size,
        })
    }
}

impl QualityProfileResource {
    /// The model the request describes, before validation.
    ///
    /// # Errors
    /// The first quality id upstream doesn't have.
    pub fn to_model(&self) -> Result<QualityProfile, i32> {
        Ok(QualityProfile {
            id: self.id,
            name: self.name.clone().unwrap_or_default(),
            upgrade_allowed: self.upgrade_allowed,
            cutoff: self.cutoff,
            items: self
                .items
                .iter()
                .flatten()
                .map(QualityProfileQualityItemResource::to_model)
                .collect::<Result<_, _>>()?,
            min_format_score: self.min_format_score,
            cutoff_format_score: self.cutoff_format_score,
            min_upgrade_format_score: self.min_upgrade_format_score,
        })
    }
}

/// Upstream's v5 `QualityDefinitionResource`. On input only `id` and
/// `title` count: weights are upstream's (D24).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QualityDefinitionResource {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<QualityResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub weight: i32,
}

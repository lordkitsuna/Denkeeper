//! Quality profile and quality definition resources
//! (`Sonarr.Api.V5/Profiles/Quality`, `Sonarr.Api.V5/Qualities`).

use denkeeper_parser::quality::Quality;
use denkeeper_profiles::{FormatItem, ProfileItem, QualityProfile};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// A custom format's score in a profile (D27).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProfileFormatItemResource {
    #[serde(skip_serializing_if = "is_zero")]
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

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if"
)]
fn is_zero(value: &i32) -> bool {
    *value == 0
}

impl QualityProfileResource {
    /// The profile with every custom format (`formats`: id and name, newest
    /// first) and its score, 0 when the profile has none for it.
    #[must_use]
    pub fn from_profile(profile: &QualityProfile, formats: &[(i32, String)]) -> Self {
        let format_items = formats
            .iter()
            .map(|(id, name)| ProfileFormatItemResource {
                id: 0,
                format: *id,
                name: Some(name.clone()),
                score: profile
                    .format_items
                    .iter()
                    .find(|item| item.format_id == *id)
                    .map_or(0, |item| item.score),
            })
            .collect();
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
            format_items: Some(format_items),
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
            format_items: self
                .format_items
                .iter()
                .flatten()
                .map(|item| FormatItem {
                    format_id: item.format,
                    score: item.score,
                })
                .collect(),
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

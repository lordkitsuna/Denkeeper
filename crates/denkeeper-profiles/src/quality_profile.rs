//! Quality profiles (upstream's `QualityProfile`, `QualityProfileQualityItem`,
//! `QualityIndex`, `QualityModelComparer` and the defaults of
//! `QualityProfileService`).

use std::cmp::Ordering;

use denkeeper_parser::quality::{Quality, QualityModel};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::quality_definition::default_definitions;

/// The first id upstream gives a group in a default profile.
const FIRST_GROUP_ID: i32 = 1000;

/// One entry of a profile: a quality (`quality` set, `id` 0) or a named
/// group of qualities (`quality` unset, `id` from 1000). Sizes are MB per
/// minute; groups carry none, their qualities do. This is also the jsonb
/// shape stored in `quality_profiles.items`, with the quality as its id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileItem {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, with = "quality_id")]
    pub quality: Option<Quality>,
    #[serde(default)]
    pub items: Vec<ProfileItem>,
    pub allowed: bool,
    #[serde(default)]
    pub min_size: Option<f64>,
    #[serde(default)]
    pub max_size: Option<f64>,
    #[serde(default)]
    pub preferred_size: Option<f64>,
}

impl ProfileItem {
    /// The qualities this entry stands for.
    #[must_use]
    pub fn qualities(&self) -> Vec<Quality> {
        match self.quality {
            Some(quality) => vec![quality],
            None => self.items.iter().filter_map(|item| item.quality).collect(),
        }
    }

    /// Upstream's `ToString`: `Name (A, B)` for a group, else the qualities.
    #[must_use]
    pub fn label(&self) -> String {
        let qualities = self
            .qualities()
            .iter()
            .map(|quality| quality.name)
            .collect::<Vec<_>>()
            .join(", ");
        match self.name.as_deref().filter(|name| !name.trim().is_empty()) {
            Some(name) => format!("{name} ({qualities})"),
            None => qualities,
        }
    }
}

/// Where a quality sits in a profile: its entry and, inside a group, its
/// place there. Ordered by entry, then place.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct QualityIndex {
    pub index: usize,
    pub group_index: usize,
}

impl QualityIndex {
    /// Upstream's `CompareTo(right, respectGroupOrder)`.
    #[must_use]
    pub fn compare(self, other: Self, respect_group_order: bool) -> Ordering {
        if respect_group_order {
            self.cmp(&other)
        } else {
            self.index.cmp(&other.index)
        }
    }
}

/// A custom format's score in a profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatItem {
    pub format_id: i32,
    pub score: i32,
}

/// A quality profile. `cutoff` is a quality id or a group id; `format_items`
/// scores custom formats (a format without an item scores 0; D27).
#[derive(Debug, Clone, PartialEq)]
pub struct QualityProfile {
    pub id: i32,
    pub name: String,
    pub upgrade_allowed: bool,
    pub cutoff: i32,
    pub items: Vec<ProfileItem>,
    pub min_format_score: i32,
    pub cutoff_format_score: i32,
    pub min_upgrade_format_score: i32,
    pub format_items: Vec<FormatItem>,
}

impl QualityProfile {
    /// Upstream's `GetIndex`: the entry holding the quality or group id, and
    /// with `respect_group_order` its place in the group. Index 0 when the
    /// profile doesn't have it, as upstream (validation keeps every quality
    /// in every profile).
    #[must_use]
    pub fn index_of(&self, id: i32, respect_group_order: bool) -> QualityIndex {
        for (index, item) in self.items.iter().enumerate() {
            if item.quality.is_some_and(|quality| quality.id == id)
                || (item.id > 0 && item.id == id)
            {
                return QualityIndex {
                    index,
                    group_index: 0,
                };
            }
            if let Some(group_index) = item
                .items
                .iter()
                .position(|inner| inner.quality.is_some_and(|quality| quality.id == id))
            {
                return QualityIndex {
                    index,
                    group_index: if respect_group_order { group_index } else { 0 },
                };
            }
        }
        QualityIndex::default()
    }

    /// The entry a quality is judged by: its own or its group's.
    ///
    /// # Panics
    /// When the profile has no entries, which validation forbids.
    #[must_use]
    pub fn entry_for(&self, quality: Quality) -> &ProfileItem {
        &self.items[self.index_of(quality.id, false).index]
    }

    /// The quality's own entry, inside its group if it has one: where its
    /// sizes are.
    ///
    /// # Panics
    /// When the profile has no entries, which validation forbids.
    #[must_use]
    pub fn sizes_for(&self, quality: Quality) -> &ProfileItem {
        let at = self.index_of(quality.id, true);
        let entry = &self.items[at.index];
        if entry.quality.is_none() {
            entry.items.get(at.group_index).unwrap_or(entry)
        } else {
            entry
        }
    }

    /// The entry the cutoff names.
    ///
    /// # Panics
    /// When the profile has no entries, which validation forbids.
    #[must_use]
    pub fn cutoff_entry(&self) -> &ProfileItem {
        &self.items[self.index_of(self.cutoff, false).index]
    }

    /// Upstream's `FirststAllowedQuality`.
    #[must_use]
    pub fn first_allowed_quality(&self) -> Option<Quality> {
        let entry = self.items.iter().find(|item| item.allowed)?;
        entry
            .quality
            .or_else(|| entry.items.first().and_then(|item| item.quality))
    }

    /// Upstream's `LastAllowedQuality`: the last allowed entry's quality,
    /// or its group's last.
    #[must_use]
    pub fn last_allowed_quality(&self) -> Option<Quality> {
        let entry = self.items.iter().rev().find(|item| item.allowed)?;
        entry
            .quality
            .or_else(|| entry.items.last().and_then(|item| item.quality))
    }

    /// Upstream's `QualityModelComparer.Compare(Quality, Quality)`.
    #[must_use]
    pub fn compare_qualities(&self, left: i32, right: i32, respect_group_order: bool) -> Ordering {
        self.index_of(left, respect_group_order).compare(
            self.index_of(right, respect_group_order),
            respect_group_order,
        )
    }

    /// Upstream's `QualityModelComparer.Compare(QualityModel, QualityModel)`:
    /// the profile's order, then the revision.
    #[must_use]
    pub fn compare_models(&self, left: &QualityModel, right: &QualityModel) -> Ordering {
        self.compare_qualities(left.quality.id, right.quality.id, false)
            .then_with(|| left.revision.cmp(&right.revision))
    }

    /// Upstream's `CalculateCustomFormatScore`: the matched formats'
    /// scores added up.
    #[must_use]
    pub fn format_score(&self, matched_format_ids: &[i32]) -> i32 {
        self.format_items
            .iter()
            .filter(|item| matched_format_ids.contains(&item.format_id))
            .map(|item| item.score)
            .sum()
    }
}

/// Upstream's `GetDefaultProfile`: every quality in weight order, qualities
/// sharing a weight grouped (ids from 1000), the listed ones allowed, sizes
/// from the default definitions. With no cutoff, the cutoff is Unknown.
#[must_use]
pub fn default_profile(name: &str, cutoff: Option<Quality>, allowed: &[Quality]) -> QualityProfile {
    let mut items = Vec::new();
    let mut group_id = FIRST_GROUP_ID;
    let mut profile_cutoff = cutoff.unwrap_or(Quality::UNKNOWN).id;
    let definitions = default_definitions();
    let mut start = 0;
    while start < definitions.len() {
        let weight = definitions[start].weight;
        let end = definitions[start..]
            .iter()
            .position(|definition| definition.weight != weight)
            .map_or(definitions.len(), |offset| start + offset);
        let group = &definitions[start..end];
        let item = |definition: &crate::DefaultDefinition, allowed: bool| ProfileItem {
            id: 0,
            name: None,
            quality: Some(definition.quality),
            items: Vec::new(),
            allowed,
            min_size: definition.min_size,
            max_size: definition.max_size,
            preferred_size: definition.preferred_size,
        };
        if let [single] = group {
            items.push(item(single, allowed.contains(&single.quality)));
        } else {
            let group_allowed = group
                .iter()
                .any(|definition| allowed.contains(&definition.quality));
            items.push(ProfileItem {
                id: group_id,
                name: group[0].group_name.map(str::to_owned),
                quality: None,
                items: group
                    .iter()
                    .map(|definition| item(definition, group_allowed))
                    .collect(),
                allowed: group_allowed,
                min_size: None,
                max_size: None,
                preferred_size: None,
            });
            if group
                .iter()
                .any(|definition| definition.quality.id == profile_cutoff)
            {
                profile_cutoff = group_id;
            }
            group_id += 1;
        }
        start = end;
    }
    QualityProfile {
        id: 0,
        name: name.to_owned(),
        upgrade_allowed: false,
        cutoff: profile_cutoff,
        items,
        min_format_score: 0,
        cutoff_format_score: 0,
        min_upgrade_format_score: 1,
        format_items: Vec::new(),
    }
}

/// The six profiles upstream creates on a new database, in its order.
#[must_use]
pub fn default_profiles() -> Vec<QualityProfile> {
    use Quality as Q;
    vec![
        default_profile(
            "Any",
            Some(Q::SDTV),
            &[
                Q::SDTV,
                Q::WEBRIP_480P,
                Q::WEBDL_480P,
                Q::DVD,
                Q::BLURAY_480P,
                Q::BLURAY_576P,
                Q::HDTV_720P,
                Q::HDTV_1080P,
                Q::WEBRIP_720P,
                Q::WEBDL_720P,
                Q::WEBRIP_1080P,
                Q::WEBDL_1080P,
                Q::BLURAY_720P,
                Q::BLURAY_1080P,
            ],
        ),
        default_profile(
            "SD",
            Some(Q::SDTV),
            &[
                Q::SDTV,
                Q::WEBRIP_480P,
                Q::WEBDL_480P,
                Q::DVD,
                Q::BLURAY_480P,
                Q::BLURAY_576P,
            ],
        ),
        default_profile(
            "HD-720p",
            Some(Q::HDTV_720P),
            &[Q::HDTV_720P, Q::WEBRIP_720P, Q::WEBDL_720P, Q::BLURAY_720P],
        ),
        default_profile(
            "HD-1080p",
            Some(Q::HDTV_1080P),
            &[
                Q::HDTV_1080P,
                Q::WEBRIP_1080P,
                Q::WEBDL_1080P,
                Q::BLURAY_1080P,
            ],
        ),
        default_profile(
            "Ultra-HD",
            Some(Q::HDTV_2160P),
            &[
                Q::HDTV_2160P,
                Q::WEBRIP_2160P,
                Q::WEBDL_2160P,
                Q::BLURAY_2160P,
            ],
        ),
        default_profile(
            "HD - 720p/1080p",
            Some(Q::HDTV_720P),
            &[
                Q::HDTV_720P,
                Q::HDTV_1080P,
                Q::WEBRIP_720P,
                Q::WEBDL_720P,
                Q::WEBRIP_1080P,
                Q::WEBDL_1080P,
                Q::BLURAY_720P,
                Q::BLURAY_1080P,
            ],
        ),
    ]
}

/// A quality stored as its id; an unknown id fails to load.
mod quality_id {
    use super::{Deserialize, Deserializer, Quality, Serializer};
    use serde::de::Error;

    #[expect(
        clippy::ref_option,
        reason = "serde's `with` passes the field by reference"
    )]
    pub fn serialize<S: Serializer>(
        quality: &Option<Quality>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match quality {
            Some(quality) => serializer.serialize_some(&quality.id),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Quality>, D::Error> {
        Option::<i32>::deserialize(deserializer)?
            .map(|id| {
                Quality::by_id(id).ok_or_else(|| D::Error::custom(format!("unknown quality {id}")))
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_groups_by_weight() {
        let profile = default_profile(
            "HD-1080p",
            Some(Quality::HDTV_1080P),
            &[Quality::HDTV_1080P, Quality::WEBDL_1080P],
        );
        assert_eq!(profile.items.len(), 18, "22 qualities in 18 entries");
        let web = profile
            .items
            .iter()
            .find(|item| item.name.as_deref() == Some("WEB 1080p"))
            .expect("a WEB 1080p group");
        assert_eq!(web.id, 1002, "third group");
        assert!(web.allowed, "allowed through WEBDL-1080p");
        assert_eq!(
            web.qualities(),
            vec![Quality::WEBRIP_1080P, Quality::WEBDL_1080P]
        );
        assert_eq!(
            profile.cutoff,
            Quality::HDTV_1080P.id,
            "a single quality keeps its id"
        );
        assert_eq!(profile.min_upgrade_format_score, 1, "upstream's default");
    }

    #[test]
    fn cutoff_in_a_group_names_the_group() {
        let profile = default_profile("x", Some(Quality::WEBDL_720P), &[Quality::WEBDL_720P]);
        assert_eq!(profile.cutoff, 1001, "WEB 720p is the second group");
        assert_eq!(
            profile.cutoff_entry().label(),
            "WEB 720p (WEBRip-720p, WEBDL-720p)"
        );
    }

    #[test]
    fn index_and_comparison() {
        let profile = default_profile("x", None, &[]);
        let rip = profile.index_of(Quality::WEBRIP_720P.id, true);
        let dl = profile.index_of(Quality::WEBDL_720P.id, true);
        assert_eq!(rip.index, dl.index, "one group");
        assert_eq!(
            (rip.group_index, dl.group_index),
            (0, 1),
            "places in the group"
        );
        assert_eq!(
            profile.compare_qualities(Quality::WEBDL_720P.id, Quality::WEBRIP_720P.id, false),
            Ordering::Equal,
            "a group's qualities are equal"
        );
        assert_eq!(
            profile.compare_qualities(Quality::WEBDL_720P.id, Quality::WEBRIP_720P.id, true),
            Ordering::Greater,
            "unless group order counts"
        );
        assert_eq!(
            profile.compare_qualities(Quality::BLURAY_720P.id, Quality::WEBDL_720P.id, false),
            Ordering::Greater,
            "entries in order"
        );
        assert_eq!(
            profile.sizes_for(Quality::WEBDL_720P).quality,
            Some(Quality::WEBDL_720P)
        );
    }

    #[test]
    fn stored_shape_round_trips() {
        let profile = default_profile("x", None, &[Quality::SDTV]);
        let json = serde_json::to_value(&profile.items).expect("serializes");
        assert_eq!(json[1]["quality"], 1, "SDTV stored as its id");
        assert!(json[2]["quality"].is_null(), "a group has no quality");
        let back: Vec<ProfileItem> = serde_json::from_value(json).expect("deserializes");
        assert_eq!(back, profile.items);
        let unknown = serde_json::json!([{ "quality": 99, "allowed": true }]);
        assert!(
            serde_json::from_value::<Vec<ProfileItem>>(unknown).is_err(),
            "unknown quality"
        );
    }
}

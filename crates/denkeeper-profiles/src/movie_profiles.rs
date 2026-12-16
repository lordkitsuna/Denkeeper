//! Movie quality definitions and default profiles (D100): upstream
//! Radarr's `Quality.DefaultQualityDefinitions` and
//! `QualityProfileService.InstallDefaultProfiles`. Separate from the shows'
//! (D98): Radarr's qualities, weights and sizes differ, and its profile
//! items carry no sizes (Radarr keeps them on the definitions).

use denkeeper_parser::movie_quality::MovieQuality;
use serde::{Deserialize, Serialize};

/// One row of Radarr's defaults. Qualities sharing a weight form a group
/// named `group_name` in a default profile. Sizes in MB per minute.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MovieDefinition {
    pub quality: MovieQuality,
    pub weight: i32,
    pub group_name: Option<&'static str>,
    pub min_size: Option<f64>,
    pub max_size: Option<f64>,
    pub preferred_size: Option<f64>,
}

const fn def(
    quality: MovieQuality,
    weight: i32,
    group_name: Option<&'static str>,
    sized: bool,
) -> MovieDefinition {
    MovieDefinition {
        quality,
        weight,
        group_name,
        min_size: Some(0.0),
        max_size: if sized { Some(100.0) } else { None },
        preferred_size: if sized { Some(95.0) } else { None },
    }
}

type Q = MovieQuality;

const DEFAULTS: [MovieDefinition; 30] = [
    def(Q::UNKNOWN, 1, None, true),
    def(Q::WORKPRINT, 2, None, true),
    def(Q::CAM, 3, None, true),
    def(Q::TELESYNC, 4, None, true),
    def(Q::TELECINE, 5, None, true),
    def(Q::REGIONAL, 6, None, true),
    def(Q::DVDSCR, 7, None, true),
    def(Q::SDTV, 8, None, true),
    def(Q::DVD, 9, None, true),
    def(Q::DVDR, 10, None, true),
    def(Q::WEBDL_480P, 11, Some("WEB 480p"), true),
    def(Q::WEBRIP_480P, 11, Some("WEB 480p"), true),
    def(Q::BLURAY_480P, 12, None, true),
    def(Q::BLURAY_576P, 13, None, true),
    def(Q::HDTV_720P, 14, None, true),
    def(Q::WEBDL_720P, 15, Some("WEB 720p"), true),
    def(Q::WEBRIP_720P, 15, Some("WEB 720p"), true),
    def(Q::BLURAY_720P, 16, None, true),
    def(Q::HDTV_1080P, 17, None, true),
    def(Q::WEBDL_1080P, 18, Some("WEB 1080p"), true),
    def(Q::WEBRIP_1080P, 18, Some("WEB 1080p"), true),
    def(Q::BLURAY_1080P, 19, None, false),
    def(Q::REMUX_1080P, 20, None, false),
    def(Q::HDTV_2160P, 21, None, false),
    def(Q::WEBDL_2160P, 22, Some("WEB 2160p"), false),
    def(Q::WEBRIP_2160P, 22, Some("WEB 2160p"), false),
    def(Q::BLURAY_2160P, 23, None, false),
    def(Q::REMUX_2160P, 24, None, false),
    def(Q::BRDISK, 25, None, false),
    def(Q::RAWHD, 26, None, false),
];

/// Radarr's default definitions, in weight order.
#[must_use]
pub fn movie_default_definitions() -> &'static [MovieDefinition] {
    &DEFAULTS
}

/// Radarr's `QualityProfileQualityItem` as stored: a quality (its id) or a
/// group of them (`id` from 1000, `name`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieProfileItem {
    pub id: i32,
    pub name: Option<String>,
    pub quality: Option<i32>,
    pub items: Vec<MovieProfileItem>,
    pub allowed: bool,
}

/// A default profile as Radarr installs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieDefaultProfile {
    pub name: &'static str,
    /// A quality id, or the id of the group holding the cutoff quality.
    pub cutoff: i32,
    pub items: Vec<MovieProfileItem>,
}

/// Radarr's `GetDefaultProfile`: every definition by weight, groups for
/// shared weights (allowed when any member is), the cutoff moved to its
/// group.
#[must_use]
pub fn movie_default_profile(
    name: &'static str,
    cutoff: MovieQuality,
    allowed: &[MovieQuality],
) -> MovieDefaultProfile {
    let mut items = Vec::new();
    let mut group_id = 1000;
    let mut profile_cutoff = cutoff.id;
    let mut index = 0;
    while index < DEFAULTS.len() {
        let weight = DEFAULTS[index].weight;
        let group: Vec<&MovieDefinition> = DEFAULTS[index..]
            .iter()
            .take_while(|definition| definition.weight == weight)
            .collect();
        index += group.len();
        if let [single] = group.as_slice() {
            items.push(MovieProfileItem {
                id: 0,
                name: None,
                quality: Some(single.quality.id),
                items: Vec::new(),
                allowed: allowed.contains(&single.quality),
            });
            continue;
        }
        let group_allowed = group
            .iter()
            .any(|definition| allowed.contains(&definition.quality));
        items.push(MovieProfileItem {
            id: group_id,
            name: group[0].group_name.map(str::to_owned),
            quality: None,
            items: group
                .iter()
                .map(|definition| MovieProfileItem {
                    id: 0,
                    name: None,
                    quality: Some(definition.quality.id),
                    items: Vec::new(),
                    allowed: group_allowed,
                })
                .collect(),
            allowed: group_allowed,
        });
        if group
            .iter()
            .any(|definition| definition.quality.id == profile_cutoff)
        {
            profile_cutoff = group_id;
        }
        group_id += 1;
    }
    MovieDefaultProfile {
        name,
        cutoff: profile_cutoff,
        items,
    }
}

/// Radarr's six default profiles, in its order.
#[must_use]
pub fn movie_default_profiles() -> Vec<MovieDefaultProfile> {
    vec![
        movie_default_profile(
            "Any",
            Q::BLURAY_480P,
            &[
                Q::WORKPRINT,
                Q::CAM,
                Q::TELESYNC,
                Q::TELECINE,
                Q::DVDSCR,
                Q::REGIONAL,
                Q::SDTV,
                Q::DVD,
                Q::DVDR,
                Q::HDTV_720P,
                Q::HDTV_1080P,
                Q::HDTV_2160P,
                Q::WEBDL_480P,
                Q::WEBRIP_480P,
                Q::WEBDL_720P,
                Q::WEBRIP_720P,
                Q::WEBDL_1080P,
                Q::WEBRIP_1080P,
                Q::WEBDL_2160P,
                Q::WEBRIP_2160P,
                Q::BLURAY_480P,
                Q::BLURAY_576P,
                Q::BLURAY_720P,
                Q::BLURAY_1080P,
                Q::BLURAY_2160P,
                Q::REMUX_1080P,
                Q::REMUX_2160P,
                Q::BRDISK,
            ],
        ),
        movie_default_profile(
            "SD",
            Q::BLURAY_480P,
            &[
                Q::WORKPRINT,
                Q::CAM,
                Q::TELESYNC,
                Q::TELECINE,
                Q::DVDSCR,
                Q::REGIONAL,
                Q::SDTV,
                Q::DVD,
                Q::WEBDL_480P,
                Q::WEBRIP_480P,
                Q::BLURAY_480P,
                Q::BLURAY_576P,
            ],
        ),
        movie_default_profile(
            "HD-720p",
            Q::BLURAY_720P,
            &[Q::HDTV_720P, Q::WEBDL_720P, Q::WEBRIP_720P, Q::BLURAY_720P],
        ),
        movie_default_profile(
            "HD-1080p",
            Q::BLURAY_1080P,
            &[
                Q::HDTV_1080P,
                Q::WEBDL_1080P,
                Q::WEBRIP_1080P,
                Q::BLURAY_1080P,
                Q::REMUX_1080P,
            ],
        ),
        movie_default_profile(
            "Ultra-HD",
            Q::REMUX_2160P,
            &[
                Q::HDTV_2160P,
                Q::WEBDL_2160P,
                Q::WEBRIP_2160P,
                Q::BLURAY_2160P,
                Q::REMUX_2160P,
            ],
        ),
        movie_default_profile(
            "HD - 720p/1080p",
            Q::BLURAY_720P,
            &[
                Q::HDTV_720P,
                Q::HDTV_1080P,
                Q::WEBDL_720P,
                Q::WEBRIP_720P,
                Q::WEBDL_1080P,
                Q::WEBRIP_1080P,
                Q::BLURAY_720P,
                Q::BLURAY_1080P,
                Q::REMUX_1080P,
            ],
        ),
    ]
}

/// Upstream Radarr's `QualityItemsValidator` and `ValidCutoffValidator`,
/// in their order: each failure as (property, message). Group items are
/// those with no quality.
#[must_use]
pub fn validate_movie_profile(
    items: &[MovieProfileItem],
    cutoff: i32,
) -> Vec<(&'static str, &'static str)> {
    let mut failures = Vec::new();
    let mut fail = |message| failures.push(("Items", message));
    if items.is_empty() {
        fail("'Items' must not be empty.");
    }
    if !items.iter().any(|item| item.allowed) {
        fail("Must contain at least one allowed quality");
    }
    let named = |item: &MovieProfileItem| {
        item.name
            .as_deref()
            .is_some_and(|name| !name.trim().is_empty())
    };
    if items
        .iter()
        .any(|item| named(item) && item.quality.is_some())
    {
        fail("Individual qualities should not be named");
    }
    if items
        .iter()
        .any(|item| named(item) && item.items.len() <= 1)
    {
        fail("Groups must contain multiple qualities");
    }
    if items
        .iter()
        .any(|item| item.quality.is_none() && item.id == 0)
    {
        fail("Groups must have an ID");
    }
    let group_ids: Vec<i32> = items
        .iter()
        .map(|item| item.id)
        .filter(|id| *id > 0)
        .collect();
    if group_ids
        .iter()
        .enumerate()
        .any(|(at, id)| group_ids[..at].contains(id))
    {
        fail("Groups must have a unique ID");
    }
    let qualities: Vec<i32> = items
        .iter()
        .flat_map(|item| {
            if item.id > 0 {
                item.items
                    .iter()
                    .filter_map(|member| member.quality)
                    .collect::<Vec<_>>()
            } else {
                item.quality.into_iter().collect()
            }
        })
        .collect();
    if qualities
        .iter()
        .enumerate()
        .any(|(at, id)| qualities[..at].contains(id))
    {
        fail("Qualities can only be used once");
    }
    if MovieQuality::ALL
        .iter()
        .any(|quality| !qualities.contains(&quality.id))
    {
        fail("Must contain all qualities");
    }
    if items
        .iter()
        .any(|item| item.quality.is_none() && !named(item))
    {
        fail("Groups must have a name");
    }
    let cutoff_item: Vec<&MovieProfileItem> = items
        .iter()
        .filter(|item| {
            (item.quality.is_none() && item.id == cutoff) || item.quality == Some(cutoff)
        })
        .collect();
    if !matches!(cutoff_item.as_slice(), [item] if item.allowed) {
        failures.push(("Cutoff", "Cutoff must be an allowed quality or group"));
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_checked_as_upstream() {
        let default = movie_default_profile("x", Q::BLURAY_1080P, &[Q::BLURAY_1080P]);
        assert!(validate_movie_profile(&default.items, default.cutoff).is_empty());
        assert_eq!(
            validate_movie_profile(&default.items, Q::BLURAY_720P.id),
            [("Cutoff", "Cutoff must be an allowed quality or group")]
        );
        let mut missing = default.items.clone();
        missing.remove(0);
        assert_eq!(
            validate_movie_profile(&missing, default.cutoff),
            [("Items", "Must contain all qualities")]
        );
        let mut doubled = default.items.clone();
        doubled.push(doubled[0].clone());
        assert_eq!(
            validate_movie_profile(&doubled, default.cutoff),
            [("Items", "Qualities can only be used once")]
        );
        let mut none_allowed = default.items.clone();
        for item in &mut none_allowed {
            item.allowed = false;
        }
        assert_eq!(
            validate_movie_profile(&none_allowed, default.cutoff),
            [
                ("Items", "Must contain at least one allowed quality"),
                ("Cutoff", "Cutoff must be an allowed quality or group"),
            ]
        );
        let mut unnamed_group = default.items.clone();
        let group = unnamed_group
            .iter_mut()
            .find(|item| item.quality.is_none())
            .unwrap();
        group.name = None;
        assert_eq!(
            validate_movie_profile(&unnamed_group, default.cutoff),
            [("Items", "Groups must have a name")]
        );
    }

    #[test]
    fn every_quality_has_one_definition() {
        let mut ids: Vec<i32> = DEFAULTS
            .iter()
            .map(|definition| definition.quality.id)
            .collect();
        ids.sort_unstable();
        let mut all: Vec<i32> = MovieQuality::ALL.iter().map(|quality| quality.id).collect();
        all.sort_unstable();
        assert_eq!(ids, all);
    }

    #[test]
    fn default_profiles_group_and_move_the_cutoff() {
        let profiles = movie_default_profiles();
        assert_eq!(profiles.len(), 6);
        let hd = &profiles[3];
        assert_eq!(hd.name, "HD-1080p");
        assert_eq!(hd.cutoff, 7, "Bluray-1080p stands alone");
        assert_eq!(hd.items.len(), 26, "30 qualities, four groups of two");
        let web = hd
            .items
            .iter()
            .find(|item| item.name.as_deref() == Some("WEB 1080p"))
            .unwrap();
        assert_eq!(web.id, 1002);
        assert!(web.allowed && web.items.iter().all(|item| item.allowed));
        assert_eq!(
            web.items
                .iter()
                .map(|item| item.quality)
                .collect::<Vec<_>>(),
            [Some(3), Some(15)]
        );
        let ultra = &profiles[4];
        assert_eq!(ultra.cutoff, 31);
        let any = &profiles[0];
        assert_eq!(any.cutoff, 20);
        assert!(!any.items[0].allowed, "Unknown isn't allowed");
        assert!(
            !any.items
                .iter()
                .any(|item| item.quality == Some(10) && item.allowed),
            "nor Raw-HD"
        );
        // A cutoff inside a group moves to the group.
        assert_eq!(
            movie_default_profile("x", Q::WEBRIP_720P, &[Q::WEBRIP_720P]).cutoff,
            1001
        );
    }
}

//! Movie quality definitions and default profiles (D100): upstream
//! Radarr's `Quality.DefaultQualityDefinitions` and
//! `QualityProfileService.InstallDefaultProfiles`. Separate from the shows'
//! (D98): Radarr's qualities, weights and sizes differ, and its profile
//! items carry no sizes (Radarr keeps them on the definitions).

use denkeeper_parser::movie_quality::{MovieQuality, MovieQualitySource};
use denkeeper_parser::movie_quality_parser::MovieQualityModel;
use denkeeper_parser::quality::{Quality, QualityModel, QualitySource};
use serde::{Deserialize, Serialize};

use crate::quality_profile::{FormatItem, ProfileItem, QualityProfile};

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
    let mut groups: Vec<Vec<DefaultMember>> = Vec::new();
    for run in DEFAULTS.chunk_by(|first, next| first.weight == next.weight) {
        let group: Vec<DefaultMember> = run
            .iter()
            .map(|definition| DefaultMember {
                quality_id: definition.quality.id,
                group_name: definition.group_name,
                allowed: allowed.contains(&definition.quality),
            })
            .collect();
        groups.push(group);
    }
    default_profile_from_groups(name, cutoff.id, &groups)
}

/// One quality of a default profile's group, as
/// [`default_profile_from_groups`] reads it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DefaultMember {
    pub(crate) quality_id: i32,
    /// The group's name, read from its first member.
    pub(crate) group_name: Option<&'static str>,
    /// Whether the profile allows this quality.
    pub(crate) allowed: bool,
}

/// Radarr's and Lidarr's `GetDefaultProfile` once the definitions are
/// grouped (they group them differently): a lone quality is an item of
/// its own; a group gets an id from 1000 up and its first member's name,
/// and is allowed, with every member, when any member is; `cutoff` (a
/// quality id) moves to the group holding it.
pub(crate) fn default_profile_from_groups(
    name: &'static str,
    cutoff: i32,
    groups: &[Vec<DefaultMember>],
) -> MovieDefaultProfile {
    let mut items = Vec::new();
    let mut group_id = 1000;
    let mut profile_cutoff = cutoff;
    for group in groups {
        if let [single] = group.as_slice() {
            items.push(MovieProfileItem {
                id: 0,
                name: None,
                quality: Some(single.quality_id),
                items: Vec::new(),
                allowed: single.allowed,
            });
            continue;
        }
        let group_allowed = group.iter().any(|member| member.allowed);
        items.push(MovieProfileItem {
            id: group_id,
            name: group
                .first()
                .and_then(|member| member.group_name)
                .map(str::to_owned),
            quality: None,
            items: group
                .iter()
                .map(|member| MovieProfileItem {
                    id: 0,
                    name: None,
                    quality: Some(member.quality_id),
                    items: Vec::new(),
                    allowed: group_allowed,
                })
                .collect(),
            allowed: group_allowed,
        });
        if group
            .iter()
            .any(|member| member.quality_id == profile_cutoff)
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
    let all: Vec<i32> = MovieQuality::ALL.iter().map(|quality| quality.id).collect();
    validate_profile_items(items, cutoff, &all)
}

/// The checks of [`validate_movie_profile`] against `all`, the quality
/// ids a profile must hold; Lidarr's validators are Radarr's.
pub(crate) fn validate_profile_items(
    items: &[MovieProfileItem],
    cutoff: i32,
    all: &[i32],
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
    if all.iter().any(|quality| !qualities.contains(quality)) {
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

/// A movie quality in the shows' quality shape: its id and name, the
/// nearest source. Radarr's `UpgradableSpecification` is Sonarr's (D133),
/// so movie profiles run through the shared rules this way; only ids,
/// names and revisions count there.
#[must_use]
pub fn as_quality(quality: MovieQuality) -> Quality {
    Quality {
        id: quality.id,
        name: quality.name,
        source: match quality.source {
            MovieQualitySource::Tv => QualitySource::Television,
            MovieQualitySource::Webdl => QualitySource::Web,
            MovieQualitySource::Webrip => QualitySource::WebRip,
            MovieQualitySource::Dvd => QualitySource::Dvd,
            MovieQualitySource::Bluray => QualitySource::Bluray,
            MovieQualitySource::Unknown
            | MovieQualitySource::Cam
            | MovieQualitySource::Telesync
            | MovieQualitySource::Telecine
            | MovieQualitySource::Workprint => QualitySource::Unknown,
        },
        resolution: quality.resolution,
    }
}

/// A parsed movie quality as the shared rules read it.
#[must_use]
pub fn as_quality_model(model: &MovieQualityModel) -> QualityModel {
    QualityModel {
        quality: as_quality(model.quality),
        revision: model.revision,
        ..QualityModel::default()
    }
}

/// Sizes in MB per minute by Radarr quality id: (min, max, preferred).
pub type MovieSizes = dyn Fn(i32) -> (Option<f64>, Option<f64>, Option<f64>);

/// A movie profile as a [`QualityProfile`]: its items with Radarr's
/// qualities, each item's sizes from its quality's definition
/// (`sizes`), and the profile's format scores.
#[must_use]
#[expect(clippy::too_many_arguments, reason = "a profile row's columns")]
pub fn as_quality_profile(
    id: i32,
    name: &str,
    upgrade_allowed: bool,
    cutoff: i32,
    items: &[MovieProfileItem],
    scores: (i32, i32, i32),
    format_items: &[(i32, i32)],
    sizes: &MovieSizes,
) -> QualityProfile {
    let to_quality = |id| MovieQuality::find_by_id(id).map(as_quality);
    let items = stored_items(items, sizes, &to_quality);
    stored_quality_profile(
        id,
        name,
        upgrade_allowed,
        cutoff,
        items,
        scores,
        format_items,
    )
}

/// Stored Radarr or Lidarr profile items as [`ProfileItem`]s, groups
/// with their members: `to_quality` reads a quality id as the library's
/// quality (`None` when it knows none), `sizes` gives its sizes.
pub(crate) fn stored_items(
    items: &[MovieProfileItem],
    sizes: &MovieSizes,
    to_quality: &dyn Fn(i32) -> Option<Quality>,
) -> Vec<ProfileItem> {
    let mut converted = Vec::with_capacity(items.len());
    for stored in items {
        let quality = stored.quality.and_then(to_quality);
        let (min_size, max_size, preferred_size) = stored.quality.map_or((None, None, None), sizes);
        converted.push(ProfileItem {
            id: stored.id,
            name: stored.name.clone(),
            quality,
            items: stored_items(&stored.items, sizes, to_quality),
            allowed: stored.allowed,
            min_size,
            max_size,
            preferred_size,
        });
    }
    converted
}

/// A stored Radarr or Lidarr profile row, its items already converted
/// ([`stored_items`]), as a [`QualityProfile`]; `scores` are the minimum,
/// cutoff and minimum upgrade format scores, `format_items` the
/// `(format id, score)` pairs.
pub(crate) fn stored_quality_profile(
    id: i32,
    name: &str,
    upgrade_allowed: bool,
    cutoff: i32,
    items: Vec<ProfileItem>,
    scores: (i32, i32, i32),
    format_items: &[(i32, i32)],
) -> QualityProfile {
    let (min_format_score, cutoff_format_score, min_upgrade_format_score) = scores;
    QualityProfile {
        id,
        name: name.to_owned(),
        upgrade_allowed,
        cutoff,
        items,
        min_format_score,
        cutoff_format_score,
        min_upgrade_format_score,
        format_items: format_items
            .iter()
            .map(|(format_id, score)| FormatItem {
                format_id: *format_id,
                score: *score,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upgradable::{ProperDownloadTypes, Scored, UpgradeRejection};
    use denkeeper_parser::quality::Revision;

    #[test]
    fn movie_profiles_run_through_the_shared_upgrade_rules() {
        let default = movie_default_profile(
            "HD-720p",
            Q::BLURAY_720P,
            &[Q::WEBDL_720P, Q::BLURAY_720P, Q::BLURAY_1080P],
        );
        let sizes = |id: i32| (Some(f64::from(id)), None, Some(95.0));
        let profile = as_quality_profile(
            1,
            "HD-720p",
            true,
            default.cutoff,
            &default.items,
            (0, 0, 1),
            &[(4, 10)],
            &sizes,
        );
        let model = |quality: MovieQuality, version: i32| QualityModel {
            quality: as_quality(quality),
            revision: Revision {
                version,
                ..Revision::default()
            },
            ..QualityModel::default()
        };
        fn scored(model: &QualityModel) -> Scored<'_> {
            Scored {
                quality: model,
                format_score: 0,
            }
        }
        let (dvd, webdl, bluray, proper) = (
            model(Q::DVD, 1),
            model(Q::WEBDL_720P, 1),
            model(Q::BLURAY_720P, 1),
            model(Q::BLURAY_720P, 2),
        );
        assert_eq!(
            profile.is_upgradable(scored(&dvd), scored(&webdl), ProperDownloadTypes::default()),
            Ok(())
        );
        assert_eq!(
            profile.is_upgradable(
                scored(&bluray),
                scored(&webdl),
                ProperDownloadTypes::default()
            ),
            Err(UpgradeRejection::BetterQuality)
        );
        assert!(
            profile.quality_cutoff_not_met(&bluray, Some(&proper)),
            "a proper of the cutoff quality leaves the cutoff unmet"
        );
        assert!(
            !profile.quality_cutoff_not_met(&bluray, None),
            "the cutoff quality meets the cutoff"
        );
        assert_eq!(profile.effective_cutoff_label(), "Bluray-720p");
        assert_eq!(
            profile.sizes_for(as_quality(Q::WEBDL_720P)).min_size,
            Some(5.0)
        );
        assert_eq!(profile.format_items[0].score, 10);
    }

    #[test]
    fn profiles_are_checked_as_upstream() {
        let default = movie_default_profile("x", Q::BLURAY_1080P, &[Q::BLURAY_1080P]);
        assert!(
            validate_movie_profile(&default.items, default.cutoff).is_empty(),
            "the default profile passes Radarr's validators"
        );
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
        assert!(
            web.allowed && web.items.iter().all(|item| item.allowed),
            "the WEB 1080p group and all its members are allowed"
        );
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

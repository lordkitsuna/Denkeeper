//! Music quality definitions and default profiles (D177): upstream
//! Lidarr's `Quality.DefaultQualityDefinitions`,
//! `QualityProfileService` (`GetDefaultProfile` and its three defaults)
//! and `MetadataProfileService`'s two defaults, with Lidarr's album types
//! and release statuses (`NzbDrone.Core/Music/Model`). Separate from the
//! shows' and movies' (D98): Lidarr's qualities, weights and sizes
//! (kilobits a second) differ, and it groups qualities by their group
//! weight, not their weight. Ported from Lidarr (GPLv3, Copyright Team
//! Lidarr).

use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_quality_parser::MusicQualityModel;
use denkeeper_parser::quality::{Quality, QualityModel, QualitySource};
use serde::{Deserialize, Serialize};

use crate::movie_profiles::MovieProfileItem;
use crate::quality_profile::{FormatItem, ProfileItem, QualityProfile};

/// One row of Lidarr's defaults. Sizes in kilobits a second (upstream's
/// `AcceptableSizeSpecification` multiplies them by an album's length).
/// Qualities sharing `group_weight` form the group `group_name` in a
/// default profile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MusicDefinition {
    pub quality: MusicQuality,
    pub weight: i32,
    pub group_name: Option<&'static str>,
    pub group_weight: i32,
    pub min_size: Option<f64>,
    pub max_size: Option<f64>,
    pub preferred_size: Option<f64>,
}

const fn def(
    quality: MusicQuality,
    weight: i32,
    group_name: Option<&'static str>,
    group_weight: i32,
    max_size: Option<f64>,
    preferred_size: f64,
) -> MusicDefinition {
    MusicDefinition {
        quality,
        weight,
        group_name,
        group_weight,
        min_size: Some(0.0),
        max_size,
        preferred_size: Some(preferred_size),
    }
}

type Q = MusicQuality;

const DEFAULTS: [MusicDefinition; 39] = [
    def(Q::UNKNOWN, 1, None, 1, Some(350.0), 195.0),
    def(
        Q::MP3_008,
        2,
        Some("Trash Quality Lossy"),
        2,
        Some(10.0),
        5.0,
    ),
    def(
        Q::MP3_016,
        3,
        Some("Trash Quality Lossy"),
        2,
        Some(20.0),
        15.0,
    ),
    def(
        Q::MP3_024,
        4,
        Some("Trash Quality Lossy"),
        2,
        Some(30.0),
        25.0,
    ),
    def(
        Q::MP3_032,
        5,
        Some("Trash Quality Lossy"),
        2,
        Some(40.0),
        35.0,
    ),
    def(
        Q::MP3_040,
        6,
        Some("Trash Quality Lossy"),
        2,
        Some(45.0),
        40.0,
    ),
    def(
        Q::MP3_048,
        7,
        Some("Trash Quality Lossy"),
        2,
        Some(55.0),
        50.0,
    ),
    def(
        Q::MP3_056,
        8,
        Some("Trash Quality Lossy"),
        2,
        Some(65.0),
        60.0,
    ),
    def(
        Q::MP3_064,
        9,
        Some("Trash Quality Lossy"),
        2,
        Some(75.0),
        70.0,
    ),
    def(
        Q::MP3_080,
        10,
        Some("Trash Quality Lossy"),
        2,
        Some(95.0),
        90.0,
    ),
    def(
        Q::MP3_096,
        11,
        Some("Poor Quality Lossy"),
        3,
        Some(110.0),
        95.0,
    ),
    def(
        Q::MP3_112,
        12,
        Some("Poor Quality Lossy"),
        3,
        Some(125.0),
        95.0,
    ),
    def(
        Q::MP3_128,
        13,
        Some("Poor Quality Lossy"),
        3,
        Some(140.0),
        95.0,
    ),
    def(
        Q::VORBIS_Q5,
        14,
        Some("Poor Quality Lossy"),
        3,
        Some(175.0),
        95.0,
    ),
    def(
        Q::MP3_160,
        14,
        Some("Poor Quality Lossy"),
        3,
        Some(175.0),
        95.0,
    ),
    def(
        Q::MP3_192,
        15,
        Some("Low Quality Lossy"),
        4,
        Some(210.0),
        95.0,
    ),
    def(
        Q::VORBIS_Q6,
        15,
        Some("Low Quality Lossy"),
        4,
        Some(210.0),
        95.0,
    ),
    def(
        Q::AAC_192,
        15,
        Some("Low Quality Lossy"),
        4,
        Some(210.0),
        95.0,
    ),
    def(Q::WMA, 15, Some("Low Quality Lossy"), 4, Some(350.0), 195.0),
    def(
        Q::MP3_224,
        16,
        Some("Low Quality Lossy"),
        4,
        Some(245.0),
        95.0,
    ),
    def(
        Q::VORBIS_Q7,
        17,
        Some("Mid Quality Lossy"),
        5,
        Some(245.0),
        95.0,
    ),
    def(
        Q::MP3_VBR_V2,
        18,
        Some("Mid Quality Lossy"),
        5,
        Some(280.0),
        95.0,
    ),
    def(
        Q::MP3_256,
        18,
        Some("Mid Quality Lossy"),
        5,
        Some(280.0),
        95.0,
    ),
    def(
        Q::VORBIS_Q8,
        18,
        Some("Mid Quality Lossy"),
        5,
        Some(280.0),
        95.0,
    ),
    def(
        Q::AAC_256,
        18,
        Some("Mid Quality Lossy"),
        5,
        Some(280.0),
        95.0,
    ),
    def(
        Q::MP3_VBR,
        19,
        Some("High Quality Lossy"),
        6,
        Some(350.0),
        195.0,
    ),
    def(
        Q::AAC_VBR,
        19,
        Some("High Quality Lossy"),
        6,
        Some(350.0),
        195.0,
    ),
    def(
        Q::MP3_320,
        20,
        Some("High Quality Lossy"),
        6,
        Some(350.0),
        195.0,
    ),
    def(
        Q::VORBIS_Q9,
        20,
        Some("High Quality Lossy"),
        6,
        Some(350.0),
        195.0,
    ),
    def(
        Q::AAC_320,
        20,
        Some("High Quality Lossy"),
        6,
        Some(350.0),
        195.0,
    ),
    def(
        Q::VORBIS_Q10,
        21,
        Some("High Quality Lossy"),
        6,
        Some(550.0),
        295.0,
    ),
    def(Q::FLAC, 22, Some("Lossless"), 7, None, 895.0),
    def(Q::ALAC, 22, Some("Lossless"), 7, None, 895.0),
    def(Q::APE, 22, Some("Lossless"), 7, None, 895.0),
    def(Q::WAVPACK, 22, Some("Lossless"), 7, None, 895.0),
    def(Q::FLAC_24, 23, Some("Lossless"), 7, None, 895.0),
    def(Q::ALAC_24, 23, Some("Lossless"), 7, None, 895.0),
    def(Q::WAV, 24, None, 8, None, 895.0),
    // Denkeeper's own (D191): above WAV, alone, in no default profile.
    def(Q::DSD, 25, None, 9, None, 895.0),
];

/// Lidarr's default definitions, in its order.
#[must_use]
pub fn music_default_definitions() -> &'static [MusicDefinition] {
    &DEFAULTS
}

/// Lidarr's `QualityProfileQualityItem` is Radarr's: a quality (its id)
/// or a group of them (`id` from 1000, `name`).
pub type MusicProfileItem = MovieProfileItem;

/// A music quality as the shared rules read it: its id and name, no
/// source or resolution.
#[must_use]
pub fn music_as_quality(quality: MusicQuality) -> Quality {
    Quality {
        id: quality.id,
        name: quality.name,
        source: QualitySource::Unknown,
        resolution: 0,
    }
}

/// A parsed music quality as the shared rules read it.
#[must_use]
pub fn music_quality_model(model: &MusicQualityModel) -> QualityModel {
    QualityModel {
        quality: music_as_quality(model.quality),
        revision: model.revision,
        ..QualityModel::default()
    }
}

/// Sizes in kilobits per second by Lidarr quality id: (min, max,
/// preferred).
pub type MusicSizes = dyn Fn(i32) -> (Option<f64>, Option<f64>, Option<f64>);

/// A music profile as a [`QualityProfile`]: its items with Lidarr's
/// qualities, each item's sizes from its quality's definition (`sizes`,
/// kilobits per second), and the profile's format scores.
#[must_use]
#[expect(clippy::too_many_arguments, reason = "a profile row's columns")]
pub fn music_as_quality_profile(
    id: i32,
    name: &str,
    upgrade_allowed: bool,
    cutoff: i32,
    items: &[MusicProfileItem],
    scores: (i32, i32, i32),
    format_items: &[(i32, i32)],
    sizes: &MusicSizes,
) -> QualityProfile {
    fn item(music: &MusicProfileItem, sizes: &MusicSizes) -> ProfileItem {
        let quality = music
            .quality
            .and_then(MusicQuality::find_by_id)
            .map(music_as_quality);
        let (min_size, max_size, preferred_size) = music.quality.map_or((None, None, None), sizes);
        ProfileItem {
            id: music.id,
            name: music.name.clone(),
            quality,
            items: music.items.iter().map(|inner| item(inner, sizes)).collect(),
            allowed: music.allowed,
            min_size,
            max_size,
            preferred_size,
        }
    }
    let (min_format_score, cutoff_format_score, min_upgrade_format_score) = scores;
    QualityProfile {
        id,
        name: name.to_owned(),
        upgrade_allowed,
        cutoff,
        items: items.iter().map(|music| item(music, sizes)).collect(),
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

/// A default profile as Lidarr installs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicDefaultProfile {
    pub name: &'static str,
    /// A quality id, or the id of the group holding the cutoff quality.
    pub cutoff: i32,
    pub items: Vec<MusicProfileItem>,
}

/// Lidarr's `GetDefaultProfile`: the definitions grouped by group weight,
/// a group allowed (with every member) when any member is, the cutoff
/// moved to its group.
#[must_use]
pub fn music_default_profile(
    name: &'static str,
    cutoff: MusicQuality,
    allowed: &[MusicQuality],
) -> MusicDefaultProfile {
    let mut items = Vec::new();
    let mut group_id = 1000;
    let mut profile_cutoff = cutoff.id;
    let mut weights: Vec<i32> = Vec::new();
    for definition in &DEFAULTS {
        if !weights.contains(&definition.group_weight) {
            weights.push(definition.group_weight);
        }
    }
    for weight in weights {
        let group: Vec<&MusicDefinition> = DEFAULTS
            .iter()
            .filter(|definition| definition.group_weight == weight)
            .collect();
        if let [single] = group.as_slice() {
            items.push(MusicProfileItem {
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
        items.push(MusicProfileItem {
            id: group_id,
            name: group[0].group_name.map(str::to_owned),
            quality: None,
            items: group
                .iter()
                .map(|definition| MusicProfileItem {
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
    MusicDefaultProfile {
        name,
        cutoff: profile_cutoff,
        items,
    }
}

/// Lidarr's three default profiles, in its order.
#[must_use]
pub fn music_default_profiles() -> Vec<MusicDefaultProfile> {
    vec![
        music_default_profile(
            "Any",
            Q::UNKNOWN,
            &[
                Q::UNKNOWN,
                Q::MP3_008,
                Q::MP3_016,
                Q::MP3_024,
                Q::MP3_032,
                Q::MP3_040,
                Q::MP3_048,
                Q::MP3_056,
                Q::MP3_064,
                Q::MP3_080,
                Q::MP3_096,
                Q::MP3_112,
                Q::MP3_128,
                Q::MP3_160,
                Q::MP3_192,
                Q::MP3_224,
                Q::MP3_256,
                Q::MP3_320,
                Q::MP3_VBR,
                Q::MP3_VBR_V2,
                Q::AAC_192,
                Q::AAC_256,
                Q::AAC_320,
                Q::AAC_VBR,
                Q::VORBIS_Q5,
                Q::VORBIS_Q6,
                Q::VORBIS_Q7,
                Q::VORBIS_Q8,
                Q::VORBIS_Q9,
                Q::VORBIS_Q10,
                Q::WMA,
                Q::FLAC,
                Q::ALAC,
                Q::FLAC_24,
                Q::ALAC_24,
            ],
        ),
        music_default_profile(
            "Lossless",
            Q::FLAC,
            &[Q::FLAC, Q::ALAC, Q::FLAC_24, Q::ALAC_24],
        ),
        music_default_profile(
            "Standard",
            Q::MP3_192,
            &[Q::MP3_192, Q::MP3_256, Q::MP3_320],
        ),
    ]
}

/// Lidarr's `QualityItemsValidator` and `ValidCutoffValidator` (Radarr's,
/// over Lidarr's qualities): (property, message) per failure.
#[must_use]
pub fn validate_music_profile(
    items: &[MusicProfileItem],
    cutoff: i32,
) -> Vec<(&'static str, &'static str)> {
    let all: Vec<i32> = MusicQuality::ALL.iter().map(|quality| quality.id).collect();
    crate::movie_profiles::validate_profile_items(items, cutoff, &all)
}

/// Adds every quality `items` doesn't list, not allowed, each where the
/// defaults rank it: before the item holding the next quality in the
/// defaults' order, or last when none follows (DSD, as migration 114
/// placed it). For profiles from Lidarr and from clients that know only
/// Lidarr's 38 qualities, before [`validate_music_profile`] (D192); the
/// rank is the position, so DSD added first would rank below Unknown.
/// Returns how many were added.
pub fn add_missing_qualities(items: &mut Vec<MusicProfileItem>) -> usize {
    fn holds(item: &MusicProfileItem, quality: i32) -> bool {
        item.quality == Some(quality) || item.items.iter().any(|inner| holds(inner, quality))
    }
    let order: Vec<i32> = music_default_profile("", Q::UNKNOWN, &[])
        .items
        .iter()
        .flat_map(|item| {
            item.quality
                .into_iter()
                .chain(item.items.iter().filter_map(|inner| inner.quality))
        })
        .collect();
    let mut added = 0;
    for (position, quality) in order.iter().enumerate() {
        if items.iter().any(|item| holds(item, *quality)) {
            continue;
        }
        let at = order[position + 1..]
            .iter()
            .find_map(|later| items.iter().position(|item| holds(item, *later)))
            .unwrap_or(items.len());
        items.insert(
            at,
            MusicProfileItem {
                id: 0,
                name: None,
                quality: Some(*quality),
                items: Vec::new(),
                allowed: false,
            },
        );
        added += 1;
    }
    added
}

/// One of Lidarr's primary album types, secondary album types or
/// release statuses: an id and its MusicBrainz name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct AlbumKind {
    pub id: i32,
    pub name: &'static str,
}

const fn kind(id: i32, name: &'static str) -> AlbumKind {
    AlbumKind { id, name }
}

/// `PrimaryAlbumType.All`.
pub const PRIMARY_ALBUM_TYPES: [AlbumKind; 5] = [
    kind(0, "Album"),
    kind(1, "EP"),
    kind(2, "Single"),
    kind(3, "Broadcast"),
    kind(4, "Other"),
];

/// `SecondaryAlbumType.All`: Audiobook (5) is a type MusicBrainz gives
/// but a profile doesn't list, as upstream.
pub const SECONDARY_ALBUM_TYPES: [AlbumKind; 11] = [
    kind(0, "Studio"),
    kind(1, "Compilation"),
    kind(2, "Soundtrack"),
    kind(3, "Spokenword"),
    kind(4, "Interview"),
    kind(6, "Live"),
    kind(7, "Remix"),
    kind(8, "DJ-mix"),
    kind(9, "Mixtape/Street"),
    kind(10, "Demo"),
    kind(11, "Audio drama"),
];

/// `SecondaryAlbumType.Audiobook`.
pub const AUDIOBOOK: AlbumKind = kind(5, "Audiobook");

/// `ReleaseStatus.All`, then MusicBrainz's other statuses and Unknown
/// for a release with none (D191; Lidarr #3731, #3741): Denkeeper's own
/// ids, after Lidarr's.
pub const RELEASE_STATUSES: [AlbumKind; 8] = [
    kind(0, "Official"),
    kind(1, "Promotion"),
    kind(2, "Bootleg"),
    kind(3, "Pseudo-Release"),
    kind(4, "Withdrawn"),
    kind(5, "Expunged"),
    kind(6, "Cancelled"),
    kind(UNKNOWN_STATUS, "Unknown"),
];

/// The status of a release MusicBrainz gives none (D191).
pub const UNKNOWN_STATUS: i32 = 7;

/// `statuses` with every status it doesn't list added (D191): Unknown
/// as Official is (a release without a status counted as Official
/// before Unknown existed), the others not allowed; in Lidarr's order,
/// by name descending. For profiles from Lidarr and from clients that
/// know only Lidarr's four.
#[must_use]
pub fn with_every_status(statuses: Vec<MetadataItem>) -> Vec<MetadataItem> {
    let official = statuses.iter().any(|item| item.id == 0 && item.allowed);
    metadata_items(&RELEASE_STATUSES, &[])
        .into_iter()
        .map(|status| MetadataItem {
            id: status.id,
            allowed: statuses
                .iter()
                .find(|item| item.id == status.id)
                .map_or(status.id == UNKNOWN_STATUS && official, |item| item.allowed),
        })
        .collect()
}

/// One entry of a metadata profile list, as stored: the type's or
/// status's id and whether albums of it are wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataItem {
    pub id: i32,
    pub allowed: bool,
}

/// A metadata profile: which albums (by primary and secondary type and
/// release status) an artist gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetadataDefaultProfile {
    pub name: &'static str,
    pub primary_album_types: Vec<MetadataItem>,
    pub secondary_album_types: Vec<MetadataItem>,
    pub release_statuses: Vec<MetadataItem>,
}

/// The names of the kinds `items` allows, in `kinds`' order; ids
/// `kinds` doesn't know are left out.
#[must_use]
pub fn allowed_names(items: &[MetadataItem], kinds: &[AlbumKind]) -> Vec<String> {
    kinds
        .iter()
        .filter(|kind| items.iter().any(|item| item.id == kind.id && item.allowed))
        .map(|kind| kind.name.to_owned())
        .collect()
}

/// The name of the profile that gets no albums (upstream's
/// `NONE_PROFILE_NAME`), reserved.
pub const NONE_PROFILE_NAME: &str = "None";

/// Upstream's `AddDefaultProfile`: every kind, by name descending (.NET's
/// culture order: letters before case, so "DJ-mix" follows "Demo" going
/// up), allowed when listed.
fn metadata_items(all: &[AlbumKind], allowed: &[i32]) -> Vec<MetadataItem> {
    let mut kinds = all.to_vec();
    kinds.sort_by(|a, b| {
        let key = |kind: &AlbumKind| kind.name.to_lowercase();
        key(b).cmp(&key(a))
    });
    kinds
        .iter()
        .map(|kind| MetadataItem {
            id: kind.id,
            allowed: allowed.contains(&kind.id),
        })
        .collect()
}

/// Lidarr's two default metadata profiles: Standard (studio albums,
/// official releases) and None.
#[must_use]
pub fn metadata_default_profiles() -> Vec<MetadataDefaultProfile> {
    vec![
        MetadataDefaultProfile {
            name: "Standard",
            primary_album_types: metadata_items(&PRIMARY_ALBUM_TYPES, &[0]),
            secondary_album_types: metadata_items(&SECONDARY_ALBUM_TYPES, &[0]),
            release_statuses: metadata_items(&RELEASE_STATUSES, &[0, UNKNOWN_STATUS]),
        },
        MetadataDefaultProfile {
            name: NONE_PROFILE_NAME,
            primary_album_types: metadata_items(&PRIMARY_ALBUM_TYPES, &[]),
            secondary_album_types: metadata_items(&SECONDARY_ALBUM_TYPES, &[]),
            release_statuses: metadata_items(&RELEASE_STATUSES, &[]),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_quality_has_one_definition() {
        let mut ids: Vec<i32> = DEFAULTS.iter().map(|d| d.quality.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, (0..=38).collect::<Vec<_>>());
    }

    #[test]
    fn default_profiles_pass_lidarrs_validators() {
        for profile in music_default_profiles() {
            assert!(
                validate_music_profile(&profile.items, profile.cutoff).is_empty(),
                "{}",
                profile.name
            );
        }
        let default = music_default_profile("", Q::UNKNOWN, &[]);
        assert_eq!(
            validate_music_profile(&default.items, default.cutoff),
            [
                ("Items", "Must contain at least one allowed quality"),
                ("Cutoff", "Cutoff must be an allowed quality or group"),
            ]
        );
        let missing: Vec<MusicProfileItem> = default.items[1..].to_vec();
        assert!(
            validate_music_profile(&missing, default.cutoff)
                .contains(&("Items", "Must contain all qualities"))
        );
    }

    /// Missing qualities go where the defaults rank them, not allowed
    /// (D192): Lidarr's 38 get DSD last, above WAV.
    #[test]
    fn missing_qualities_are_added_where_the_defaults_rank_them() {
        let full = music_default_profile("", Q::FLAC, &[Q::FLAC]);
        let mut lidarrs: Vec<MusicProfileItem> = full
            .items
            .iter()
            .filter(|item| item.quality != Some(Q::DSD.id))
            .cloned()
            .collect();
        assert_eq!(add_missing_qualities(&mut lidarrs), 1);
        assert_eq!(lidarrs, full.items, "as the defaults have it");
        assert!(validate_music_profile(&lidarrs, full.cutoff).is_empty());

        // Unknown and WAV dropped: Unknown back first, WAV before DSD.
        let mut partial: Vec<MusicProfileItem> = full
            .items
            .iter()
            .filter(|item| ![Some(Q::UNKNOWN.id), Some(Q::WAV.id)].contains(&item.quality))
            .cloned()
            .collect();
        assert_eq!(add_missing_qualities(&mut partial), 2);
        assert_eq!(partial, full.items);

        // A reordered profile keeps its order; DSD goes last.
        let mut reordered: Vec<MusicProfileItem> = lidarrs[..lidarrs.len() - 1].to_vec();
        reordered.swap(0, 1);
        let before = reordered.clone();
        assert_eq!(add_missing_qualities(&mut reordered), 1);
        assert_eq!(reordered[..before.len()], before[..]);
        assert_eq!(
            reordered.last().and_then(|item| item.quality),
            Some(Q::DSD.id)
        );
        let mut again = reordered.clone();
        assert_eq!(add_missing_qualities(&mut again), 0, "nothing missing");
        assert_eq!(again, reordered);
    }

    /// Unknown follows Official; MusicBrainz's other statuses come
    /// unallowed (D191).
    #[test]
    fn missing_statuses_are_added() {
        let item = |id, allowed| MetadataItem { id, allowed };
        let lidarrs = vec![item(0, true), item(1, false), item(2, true), item(3, false)];
        let full = with_every_status(lidarrs);
        assert_eq!(full.len(), RELEASE_STATUSES.len());
        assert_eq!(
            allowed_names(&full, &RELEASE_STATUSES),
            ["Official", "Bootleg", "Unknown"]
        );
        let unofficial = with_every_status(vec![item(0, false), item(2, true)]);
        assert_eq!(allowed_names(&unofficial, &RELEASE_STATUSES), ["Bootleg"]);
        let chosen = with_every_status(vec![item(0, true), item(UNKNOWN_STATUS, false)]);
        assert_eq!(
            allowed_names(&chosen, &RELEASE_STATUSES),
            ["Official"],
            "a listed Unknown stays as listed"
        );
        let standard = &metadata_default_profiles()[0];
        assert_eq!(
            allowed_names(&standard.release_statuses, &RELEASE_STATUSES),
            ["Official", "Unknown"]
        );
        assert_eq!(
            with_every_status(vec![item(0, true)]),
            standard.release_statuses,
            "Lidarr's order, as the defaults"
        );
    }

    #[test]
    fn default_profiles_group_by_group_weight() {
        let profiles = music_default_profiles();
        let names: Vec<&str> = profiles.iter().map(|profile| profile.name).collect();
        assert_eq!(names, ["Any", "Lossless", "Standard"]);
        let any = &profiles[0];
        // Unknown, five groups, Lossless's group, WAV, DSD (D191).
        assert_eq!(any.items.len(), 9);
        assert_eq!(any.cutoff, 0, "Unknown stands alone");
        let lossless = &any.items[6];
        assert_eq!(
            (lossless.id, lossless.name.as_deref(), lossless.allowed),
            (1005, Some("Lossless"), true)
        );
        assert_eq!(
            lossless
                .items
                .iter()
                .map(|item| item.quality)
                .collect::<Vec<_>>(),
            [Some(6), Some(7), Some(35), Some(36), Some(21), Some(37)]
        );
        assert!(
            lossless.items.iter().all(|item| item.allowed),
            "APE and WavPack too"
        );
        assert!(!any.items[7].allowed, "WAV isn't in Any");
        assert_eq!(any.items[8].quality, Some(38));
        assert!(
            profiles
                .iter()
                .all(|profile| profile.items[8].quality == Some(38) && !profile.items[8].allowed),
            "DSD is in no default profile"
        );
        assert_eq!(profiles[1].cutoff, 1005);
        let standard = &profiles[2];
        assert_eq!(standard.cutoff, 1002, "MP3-192 is in the low lossy group");
        let allowed: Vec<i32> = standard
            .items
            .iter()
            .filter(|item| item.allowed)
            .map(|item| item.id)
            .collect();
        assert_eq!(
            allowed,
            [1002, 1003, 1004],
            "the low, mid and high lossy groups"
        );
    }

    #[test]
    fn metadata_profiles_list_kinds_by_name_descending() {
        let profiles = metadata_default_profiles();
        let standard = &profiles[0];
        let ids = |items: &[MetadataItem]| items.iter().map(|item| item.id).collect::<Vec<_>>();
        assert_eq!(ids(&standard.primary_album_types), [2, 4, 1, 3, 0]);
        assert_eq!(
            ids(&standard.secondary_album_types),
            [0, 3, 2, 7, 9, 6, 4, 8, 10, 1, 11]
        );
        // Withdrawn, Unknown, Pseudo-Release, Promotion, Official,
        // Expunged, Cancelled, Bootleg (D191's four among Lidarr's).
        assert_eq!(ids(&standard.release_statuses), [4, 7, 3, 1, 0, 5, 6, 2]);
        let allowed = |items: &[MetadataItem]| {
            items
                .iter()
                .filter(|item| item.allowed)
                .map(|item| item.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(allowed(&standard.primary_album_types), [0]);
        assert_eq!(allowed(&standard.secondary_album_types), [0]);
        assert_eq!(allowed(&standard.release_statuses), [UNKNOWN_STATUS, 0]);
        let none = &profiles[1];
        assert_eq!(none.name, "None");
        assert!(none.primary_album_types.iter().all(|item| !item.allowed));
        assert_eq!(
            allowed_names(&standard.secondary_album_types, &SECONDARY_ALBUM_TYPES),
            ["Studio"]
        );
        assert!(allowed_names(&none.release_statuses, &RELEASE_STATUSES).is_empty());
    }
}

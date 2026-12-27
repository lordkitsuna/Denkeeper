//! Lidarr's `UpgradableSpecification` (D177): an album has several track
//! files, so the current side is a list of qualities with one format
//! score (Lidarr's first file's formats). Older than Sonarr v5's rules
//! (`upgradable.rs`): no minimum upgrade score, no reasons, and a proper
//! under "do not prefer" counts as equal.

use std::cmp::Ordering;

use denkeeper_parser::quality::QualityModel;

use crate::quality_profile::QualityProfile;
use crate::upgradable::ProperDownloadTypes;

/// Lidarr's `ProfileComparisonResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Downgrade,
    Equal,
    Upgrade,
}

/// Lidarr's `IsQualityUpgradable`: a downgrade from any current quality
/// is one; equal to all is equal; a higher revision under "do not
/// prefer" is equal too.
fn quality_comparison(
    profile: &QualityProfile,
    current: &[QualityModel],
    new: &QualityModel,
    propers: ProperDownloadTypes,
) -> Comparison {
    let mut total = 0;
    for quality in current {
        let compare = profile.compare_models(new, quality);
        if compare == Ordering::Less {
            return Comparison::Downgrade;
        }
        total += match compare {
            Ordering::Greater => 1,
            _ => 0,
        };
    }
    if total == 0 {
        return Comparison::Equal;
    }
    let lowest = current.iter().map(|quality| quality.revision).min();
    if propers == ProperDownloadTypes::DoNotPrefer
        && lowest.is_some_and(|lowest| new.revision > lowest)
    {
        return Comparison::Equal;
    }
    Comparison::Upgrade
}

/// Lidarr's `IsUpgradable`: a quality upgrade, or at equal quality a
/// higher format score.
#[must_use]
pub fn music_is_upgradable(
    profile: &QualityProfile,
    current: &[QualityModel],
    current_score: i32,
    new: &QualityModel,
    new_score: i32,
    propers: ProperDownloadTypes,
) -> bool {
    match quality_comparison(profile, current, new, propers) {
        Comparison::Upgrade => true,
        Comparison::Downgrade => false,
        Comparison::Equal => new_score > current_score,
    }
}

/// Lidarr's `CutoffNotMet`: any current quality below the cutoff (or
/// `new` a proper of it), or the score below the format cutoff (the
/// minimum score when upgrades are off).
#[must_use]
pub fn music_cutoff_not_met(
    profile: &QualityProfile,
    current: &[QualityModel],
    current_score: i32,
    new: Option<&QualityModel>,
) -> bool {
    if current
        .iter()
        .any(|quality| profile.quality_cutoff_not_met(quality, new))
    {
        return true;
    }
    let cutoff = if profile.upgrade_allowed {
        profile.cutoff_format_score
    } else {
        profile.min_format_score
    };
    current_score < cutoff
}

/// Lidarr's `IsUpgradeAllowed`: false only for a quality or score
/// upgrade under a profile that doesn't allow upgrades (a proper
/// included, unlike Sonarr v5).
#[must_use]
pub fn music_is_upgrade_allowed(
    profile: &QualityProfile,
    current: &[QualityModel],
    current_score: i32,
    new: &QualityModel,
    new_score: i32,
    propers: ProperDownloadTypes,
) -> bool {
    let upgrade = quality_comparison(profile, current, new, propers) == Comparison::Upgrade
        || new_score > current_score;
    !upgrade || profile.upgrade_allowed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music_profiles::music_as_quality;
    use crate::quality_profile::ProfileItem;
    use denkeeper_parser::music_quality::MusicQuality as Q;
    use denkeeper_parser::quality::Revision;

    /// Lidarr's `QualityFixture.GetDefaultQualities()`: every quality
    /// allowed, lowest first.
    fn profile(upgrade_allowed: bool, cutoff: Q) -> QualityProfile {
        let qualities = [
            Q::UNKNOWN,
            Q::MP3_192,
            Q::MP3_VBR,
            Q::MP3_256,
            Q::MP3_320,
            Q::FLAC,
        ];
        QualityProfile {
            id: 1,
            name: "Test".to_owned(),
            upgrade_allowed,
            cutoff: cutoff.id,
            items: qualities
                .iter()
                .map(|quality| ProfileItem {
                    id: 0,
                    name: None,
                    quality: Some(music_as_quality(*quality)),
                    items: Vec::new(),
                    allowed: true,
                    min_size: None,
                    max_size: None,
                    preferred_size: None,
                })
                .collect(),
            min_format_score: 0,
            cutoff_format_score: 0,
            min_upgrade_format_score: 0,
            format_items: Vec::new(),
        }
    }

    fn model(quality: Q, version: i32) -> QualityModel {
        QualityModel {
            quality: music_as_quality(quality),
            revision: Revision {
                version,
                ..Revision::default()
            },
            ..QualityModel::default()
        }
    }

    // UpgradeSpecificationFixture.

    #[test]
    fn upgrades_as_lidarr() {
        for (current, current_version, new, new_version, cutoff, expected) in [
            (Q::MP3_192, 1, Q::MP3_192, 2, Q::MP3_192, true),
            (Q::MP3_320, 1, Q::MP3_320, 2, Q::MP3_320, true),
            (Q::MP3_192, 1, Q::MP3_192, 1, Q::MP3_192, false),
            (Q::MP3_320, 1, Q::MP3_256, 2, Q::MP3_320, false),
            (Q::MP3_320, 1, Q::MP3_320, 1, Q::MP3_320, false),
        ] {
            assert_eq!(
                music_is_upgradable(
                    &profile(true, cutoff),
                    &[model(current, current_version)],
                    0,
                    &model(new, new_version),
                    0,
                    ProperDownloadTypes::PreferAndUpgrade,
                ),
                expected,
                "{current:?} v{current_version} to {new:?} v{new_version}"
            );
        }
    }

    #[test]
    fn propers_are_upgrades_unless_not_preferred() {
        let check = |propers| {
            music_is_upgradable(
                &profile(false, Q::UNKNOWN),
                &[model(Q::MP3_256, 1)],
                0,
                &model(Q::MP3_256, 2),
                0,
                propers,
            )
        };
        assert!(
            check(ProperDownloadTypes::DoNotUpgrade),
            "a proper is an upgrade even under DoNotUpgrade"
        );
        assert!(
            !check(ProperDownloadTypes::DoNotPrefer),
            "a proper is no upgrade under DoNotPrefer"
        );
    }

    #[test]
    fn every_file_counts() {
        let profile = profile(true, Q::FLAC);
        let mixed = [model(Q::MP3_192, 1), model(Q::FLAC, 1)];
        assert!(
            !music_is_upgradable(
                &profile,
                &mixed,
                0,
                &model(Q::MP3_320, 1),
                0,
                ProperDownloadTypes::PreferAndUpgrade
            ),
            "a downgrade from one file is a downgrade"
        );
        assert!(
            music_cutoff_not_met(&profile, &mixed, 0, None),
            "one file below the cutoff"
        );
        assert!(
            !music_cutoff_not_met(&profile, &[model(Q::FLAC, 1)], 0, None),
            "a single file at the cutoff meets it"
        );
    }

    #[test]
    fn scores_decide_at_equal_quality_and_upgrades_need_the_profile() {
        let profile = profile(false, Q::MP3_320);
        let current = [model(Q::MP3_320, 1)];
        let new = model(Q::MP3_320, 1);
        let propers = ProperDownloadTypes::PreferAndUpgrade;
        assert!(
            music_is_upgradable(&profile, &current, 0, &new, 10, propers),
            "a higher custom format score is an upgrade"
        );
        assert!(
            !music_is_upgrade_allowed(&profile, &current, 0, &new, 10, propers),
            "a score upgrade needs a profile that allows upgrades"
        );
        assert!(
            !music_is_upgrade_allowed(&profile, &current, 0, &model(Q::MP3_320, 2), 0, propers),
            "a proper too, unlike Sonarr v5"
        );
        assert!(
            music_is_upgrade_allowed(&profile, &current, 0, &new, 0, propers),
            "an equal release is no upgrade, so the profile allows it"
        );
    }
}

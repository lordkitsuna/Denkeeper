//! Upstream's `UpgradableSpecification`: whether a release would upgrade a
//! file or a queued download under a profile. Each quality comes with its
//! custom format score under the profile ([`Scored`]).

use std::cmp::Ordering;

use denkeeper_parser::quality::QualityModel;

use crate::quality_profile::QualityProfile;

/// Upstream's `ProperDownloadTypes` (media management setting; default
/// `PreferAndUpgrade`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProperDownloadTypes {
    #[default]
    PreferAndUpgrade,
    DoNotUpgrade,
    DoNotPrefer,
}

/// Upstream's `UpgradeableRejectReason`; `None` there is `Ok(())` here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeRejection {
    BetterQuality,
    BetterRevision,
    QualityCutoff,
    CustomFormatScore,
    CustomFormatCutoff,
    MinCustomFormatScore,
    UpgradesNotAllowed,
}

/// A quality and its custom format score.
#[derive(Debug, Clone, Copy)]
pub struct Scored<'a> {
    pub quality: &'a QualityModel,
    pub format_score: i32,
}

impl QualityProfile {
    /// Upstream's `IsUpgradable`: `Ok` when `new` would replace `current`.
    /// The first comparison is of the qualities alone; the revision counts
    /// only after it, and not at all under `DoNotPrefer`.
    ///
    /// # Errors
    /// Why it wouldn't.
    pub fn is_upgradable(
        &self,
        current: Scored<'_>,
        new: Scored<'_>,
        propers: ProperDownloadTypes,
    ) -> Result<(), UpgradeRejection> {
        let quality_compare =
            self.compare_qualities(new.quality.quality.id, current.quality.quality.id, false);
        if quality_compare == Ordering::Greater
            && self.quality_cutoff_not_met(current.quality, Some(new.quality))
        {
            return Ok(());
        }
        if quality_compare == Ordering::Less {
            return Err(UpgradeRejection::BetterQuality);
        }
        let revision_compare = new.quality.revision.cmp(&current.quality.revision);
        if propers != ProperDownloadTypes::DoNotPrefer && revision_compare == Ordering::Greater {
            return Ok(());
        }
        if !self.upgrade_allowed {
            return Err(UpgradeRejection::UpgradesNotAllowed);
        }
        if propers != ProperDownloadTypes::DoNotPrefer && revision_compare == Ordering::Less {
            return Err(UpgradeRejection::BetterRevision);
        }
        if quality_compare == Ordering::Greater {
            return Err(UpgradeRejection::QualityCutoff);
        }
        if new.format_score <= current.format_score {
            return Err(UpgradeRejection::CustomFormatScore);
        }
        if current.format_score >= self.cutoff_format_score {
            return Err(UpgradeRejection::CustomFormatCutoff);
        }
        if new.format_score < current.format_score + self.min_upgrade_format_score {
            return Err(UpgradeRejection::MinCustomFormatScore);
        }
        Ok(())
    }

    /// Upstream's `QualityCutoffNotMet`: `current` is below the cutoff (the
    /// first allowed quality when upgrades are off), or `new` is a proper or
    /// repack of the same quality.
    #[must_use]
    pub fn quality_cutoff_not_met(
        &self,
        current: &QualityModel,
        new: Option<&QualityModel>,
    ) -> bool {
        let cutoff = if self.upgrade_allowed {
            self.cutoff
        } else {
            self.first_allowed_quality()
                .map_or(self.cutoff, |quality| quality.id)
        };
        if self.compare_qualities(current.quality.id, cutoff, false) == Ordering::Less {
            return true;
        }
        new.is_some_and(|new| is_revision_upgrade(current, new))
    }

    /// Upstream's `CutoffNotMet`: quality or custom format score below the
    /// cutoff.
    #[must_use]
    pub fn cutoff_not_met(&self, current: Scored<'_>, new: Option<&QualityModel>) -> bool {
        if self.quality_cutoff_not_met(current.quality, new) {
            return true;
        }
        let cutoff = if self.upgrade_allowed {
            self.cutoff_format_score
        } else {
            self.min_format_score
        };
        current.format_score < cutoff
    }

    /// The entry the cutoff stands for when upgrades are off: the first
    /// allowed quality's (upstream's `DiskCutoffMet` message).
    #[must_use]
    pub fn effective_cutoff_label(&self) -> String {
        let cutoff = if self.upgrade_allowed {
            self.cutoff
        } else {
            self.first_allowed_quality()
                .map_or(self.cutoff, |quality| quality.id)
        };
        self.items[self.index_of(cutoff, false).index].label()
    }
}

impl QualityProfile {
    /// Upstream's `IsUpgradeAllowed`: false only for a quality or score
    /// upgrade under a profile that doesn't allow upgrades.
    #[must_use]
    pub fn is_upgrade_allowed(&self, current: Scored<'_>, new: Scored<'_>) -> bool {
        if is_revision_upgrade(current.quality, new.quality) {
            return true;
        }
        let quality_upgrade =
            self.compare_models(new.quality, current.quality) == Ordering::Greater;
        let score_upgrade = new.format_score > current.format_score;
        !(quality_upgrade || score_upgrade) || self.upgrade_allowed
    }
}

/// Upstream's `IsRevisionUpgrade`: same quality, higher revision.
#[must_use]
pub fn is_revision_upgrade(current: &QualityModel, new: &QualityModel) -> bool {
    current.quality == new.quality && new.revision > current.revision
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quality_profile::default_profile;
    use denkeeper_parser::quality::{Quality, Revision};

    fn model(quality: Quality, version: i32) -> QualityModel {
        QualityModel {
            revision: Revision {
                version,
                ..Revision::default()
            },
            ..QualityModel::new(quality)
        }
    }

    fn scored(quality: &QualityModel) -> Scored<'_> {
        Scored {
            quality,
            format_score: 0,
        }
    }

    fn profile(upgrade_allowed: bool) -> QualityProfile {
        QualityProfile {
            upgrade_allowed,
            ..default_profile(
                "x",
                Some(Quality::BLURAY_720P),
                &[
                    Quality::HDTV_720P,
                    Quality::WEBDL_720P,
                    Quality::BLURAY_720P,
                ],
            )
        }
    }

    #[test]
    fn upgrades_below_the_cutoff() {
        let profile = profile(true);
        let hdtv = model(Quality::HDTV_720P, 1);
        let web = model(Quality::WEBDL_720P, 1);
        let bluray = model(Quality::BLURAY_720P, 1);
        let propers = ProperDownloadTypes::PreferAndUpgrade;
        assert_eq!(
            profile.is_upgradable(scored(&hdtv), scored(&web), propers),
            Ok(())
        );
        assert_eq!(
            profile.is_upgradable(scored(&web), scored(&hdtv), propers),
            Err(UpgradeRejection::BetterQuality)
        );
        assert_eq!(
            profile.is_upgradable(
                scored(&bluray),
                scored(&model(Quality::BLURAY_1080P, 1)),
                propers
            ),
            Err(UpgradeRejection::QualityCutoff),
            "better, but the cutoff is met"
        );
        assert_eq!(
            profile.is_upgradable(scored(&web), scored(&web), propers),
            Err(UpgradeRejection::CustomFormatScore),
            "equal quality, no formats"
        );
    }

    #[test]
    fn propers_and_cutoff() {
        let profile = profile(true);
        let bluray = model(Quality::BLURAY_720P, 1);
        let proper = model(Quality::BLURAY_720P, 2);
        assert_eq!(
            profile.is_upgradable(
                scored(&bluray),
                scored(&proper),
                ProperDownloadTypes::PreferAndUpgrade
            ),
            Ok(()),
            "a proper of the cutoff quality"
        );
        assert_eq!(
            profile.is_upgradable(
                scored(&proper),
                scored(&bluray),
                ProperDownloadTypes::PreferAndUpgrade
            ),
            Err(UpgradeRejection::BetterRevision),
            "a lower revision of the same quality"
        );
        assert!(!profile.quality_cutoff_not_met(&bluray, None), "cutoff met");
        assert!(
            profile.quality_cutoff_not_met(&model(Quality::HDTV_720P, 1), None),
            "HDTV-720p is below the cutoff"
        );
    }

    /// Sonarr's `UpgradeSpecificationFixture`: under "do not prefer" a
    /// revision is neither an upgrade nor a downgrade.
    #[test]
    fn revisions_under_do_not_prefer() {
        let v1 = model(Quality::WEBDL_720P, 1);
        let v2 = model(Quality::WEBDL_720P, 2);
        let propers = ProperDownloadTypes::DoNotPrefer;
        assert_eq!(
            profile(false).is_upgradable(scored(&v1), scored(&v2), propers),
            Err(UpgradeRejection::UpgradesNotAllowed),
            "a proper with upgrades off"
        );
        assert_eq!(
            profile(true).is_upgradable(scored(&v1), scored(&v2), propers),
            Err(UpgradeRejection::CustomFormatScore),
            "a proper with equal scores"
        );
        let mut formats = profile(true);
        formats.cutoff_format_score = 100;
        assert_eq!(
            formats.is_upgradable(
                scored(&v1),
                Scored {
                    quality: &v2,
                    format_score: 10,
                },
                propers
            ),
            Ok(()),
            "a proper with a better score"
        );
        assert_eq!(
            profile(true).is_upgradable(scored(&v2), scored(&v1), propers),
            Err(UpgradeRejection::CustomFormatScore),
            "a lower revision isn't rejected for it"
        );
        assert_eq!(
            profile(true).is_upgradable(
                scored(&v1),
                scored(&model(Quality::BLURAY_720P, 1)),
                propers
            ),
            Ok(()),
            "a better quality still upgrades"
        );
    }

    #[test]
    fn revisions_when_propers_are_preferred() {
        let v1 = model(Quality::WEBDL_720P, 1);
        let v2 = model(Quality::WEBDL_720P, 2);
        for propers in [
            ProperDownloadTypes::PreferAndUpgrade,
            ProperDownloadTypes::DoNotUpgrade,
        ] {
            assert_eq!(
                profile(false).is_upgradable(scored(&v1), scored(&v2), propers),
                Ok(()),
                "a proper with upgrades off ({propers:?})"
            );
            assert_eq!(
                profile(true).is_upgradable(scored(&v2), scored(&v1), propers),
                Err(UpgradeRejection::BetterRevision),
                "a lower revision ({propers:?})"
            );
            assert_eq!(
                profile(false).is_upgradable(scored(&v2), scored(&v1), propers),
                Err(UpgradeRejection::UpgradesNotAllowed),
                "a lower revision with upgrades off ({propers:?})"
            );
        }
    }

    #[test]
    fn upgrades_off_stop_at_the_first_allowed() {
        let profile = profile(false);
        let hdtv = model(Quality::HDTV_720P, 1);
        assert!(
            !profile.quality_cutoff_not_met(&hdtv, None),
            "first allowed meets it"
        );
        assert_eq!(
            profile.is_upgradable(
                scored(&hdtv),
                scored(&model(Quality::BLURAY_720P, 1)),
                ProperDownloadTypes::PreferAndUpgrade
            ),
            Err(UpgradeRejection::UpgradesNotAllowed)
        );
        assert_eq!(profile.effective_cutoff_label(), "HDTV-720p");
        let bluray = model(Quality::BLURAY_720P, 1);
        assert!(
            !profile.is_upgrade_allowed(scored(&hdtv), scored(&bluray)),
            "a quality upgrade"
        );
        assert!(
            profile.is_upgrade_allowed(scored(&hdtv), scored(&model(Quality::HDTV_720P, 2))),
            "a proper"
        );
        assert!(
            profile.is_upgrade_allowed(scored(&bluray), scored(&hdtv)),
            "not an upgrade at all"
        );
    }
}

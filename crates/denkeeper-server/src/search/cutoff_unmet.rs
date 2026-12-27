//! Which qualities leave an episode file below its profile's cutoff
//! (upstream's `EpisodeCutoffService`): what the cutoff unmet list
//! (`/api/v5/wanted/cutoff`) and `CutoffUnmetEpisodeSearch` read.

use denkeeper_db::library::CutoffQualities;
use denkeeper_parser::quality::{Quality, QualityModel};
use denkeeper_profiles::QualityProfile;

/// Every `(profile, quality)` pair whose file would be below the profile's
/// cutoff (upstream's `QualitiesBelowCutoff`: quality only, custom formats
/// aside), with the quality's rank in the profile for the `quality` sort.
pub fn cutoff_qualities(profiles: &[QualityProfile]) -> CutoffQualities {
    let mut below = CutoffQualities::default();
    for profile in profiles {
        for quality in Quality::ALL {
            if profile.quality_cutoff_not_met(&QualityModel::new(quality), None) {
                let rank = profile.index_of(quality.id, false).index;
                below.profile_ids.push(profile.id);
                below.quality_ids.push(quality.id);
                below.ranks.push(i32::try_from(rank).unwrap_or(i32::MAX));
            }
        }
    }
    below
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_profiles::default_profiles;

    #[test]
    fn qualities_below_the_cutoff_carry_their_rank() {
        let mut profile = default_profiles()
            .into_iter()
            .find(|profile| profile.name == "HD - 720p/1080p")
            .unwrap();
        profile.id = 7;
        let below = cutoff_qualities(std::slice::from_ref(&profile));
        let rank = |quality: Quality| {
            below
                .quality_ids
                .iter()
                .position(|id| *id == quality.id)
                .map(|at| below.ranks[at])
        };
        assert_eq!(
            rank(Quality::SDTV),
            Some(i32::try_from(profile.index_of(Quality::SDTV.id, false).index).unwrap()),
            "SDTV is below an HDTV-720p cutoff, at its place in the profile"
        );
        assert_eq!(rank(Quality::HDTV_720P), None, "the cutoff itself is met");
        assert_eq!(rank(Quality::BLURAY_1080P), None, "above the cutoff is met");
        assert!(below.profile_ids.iter().all(|id| *id == 7), "one profile");
    }
}

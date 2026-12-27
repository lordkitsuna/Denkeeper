//! Quality definitions, quality profiles and the upgrade rules built on them
//! (upstream's `Qualities`, `Profiles/Qualities` and
//! `DecisionEngine/Specifications/UpgradableSpecification`). Ported from
//! Sonarr (GPLv3, Copyright Team Sonarr).

pub mod custom_format;
pub mod download_protocol;
pub mod movie_profiles;
pub mod music_profiles;
pub mod music_upgradable;
pub mod profile_validation;
pub mod quality_definition;
pub mod quality_profile;
mod regex_cache;
pub mod release_profile;
pub mod upgradable;

pub use download_protocol::{DownloadProtocol, UnknownProtocol};
pub use quality_definition::{
    DefaultDefinition, SIZE_LIMIT_MAX, SIZE_LIMIT_MIN, default_definitions,
};
pub use quality_profile::{
    FormatItem, ProfileItem, QualityIndex, QualityProfile, default_profiles,
};
pub use upgradable::{ProperDownloadTypes, UpgradeRejection};

/// Which library something belongs to: the shows' (Sonarr's), the
/// movies' (Radarr's) or music's (Lidarr's; D177). Profiles, formats and
/// their settings are kept apart per library (D98).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Library {
    Series,
    Movies,
    Music,
}

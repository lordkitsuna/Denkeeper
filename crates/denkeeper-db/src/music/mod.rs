//! The music library (D177): Lidarr's quality definitions, quality
//! profiles and metadata profiles.

mod music_profile;

pub use music_profile::{
    MusicMetadataProfileRow, MusicQualityDefinitionRow, MusicQualityProfileRow,
    music_metadata_profiles, music_quality_definitions, music_quality_profiles,
};

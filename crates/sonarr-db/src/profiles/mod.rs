//! Quality definitions and quality profiles (D24).

mod quality_definition;
mod quality_profile;

pub use quality_definition::{
    QualityDefinitionRow, quality_definition, quality_definitions, update_definition_titles,
};
pub use quality_profile::{
    DeleteProfileError, delete_quality_profile, insert_quality_profile, quality_profile,
    quality_profile_exists, quality_profiles, update_quality_profile,
};

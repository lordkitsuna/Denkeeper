//! Quality definitions, quality profiles (D24) and custom formats (D27).

mod custom_format;
mod quality_definition;
mod quality_profile;

pub use custom_format::{
    SaveFormatError, custom_format, custom_formats, delete_custom_formats, insert_custom_format,
    set_include_when_renaming, update_custom_format,
};
pub use quality_definition::{
    QualityDefinitionRow, quality_definition, quality_definitions, update_definition_titles,
};
pub use quality_profile::{
    DeleteProfileError, delete_quality_profile, insert_quality_profile, quality_profile,
    quality_profile_exists, quality_profiles, update_quality_profile,
};

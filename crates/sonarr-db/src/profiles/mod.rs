//! Quality definitions, quality profiles (D24), custom formats (D27) and
//! delay profiles (D38) and release profiles (D40).

mod custom_format;
mod delay_profile;
mod quality_definition;
mod quality_profile;
mod release_profile;

pub use custom_format::{
    SaveFormatError, custom_format, custom_formats, delete_custom_formats, insert_custom_format,
    set_include_when_renaming, update_custom_format,
};
pub use delay_profile::{
    DEFAULT_DELAY_PROFILE, DelayProfile, SaveDelayProfileError, delay_profile, delay_profiles,
    delete_delay_profile, insert_delay_profile, reorder_delay_profiles, update_delay_profile,
};
pub use quality_definition::{
    QualityDefinitionRow, quality_definition, quality_definitions, update_definition_titles,
};
pub use quality_profile::{
    DeleteProfileError, delete_quality_profile, insert_quality_profile, quality_profile,
    quality_profile_exists, quality_profiles, update_quality_profile,
};
pub use release_profile::{
    SaveReleaseProfileError, delete_release_profile, insert_release_profile, release_profile,
    release_profiles, update_release_profile,
};

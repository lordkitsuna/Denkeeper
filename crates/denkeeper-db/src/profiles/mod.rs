//! Quality definitions, quality profiles (D24), custom formats (D27) and
//! delay profiles (D38) and release profiles (D40).

mod custom_format;
pub(crate) mod delay_profile;
mod quality_definition;
mod quality_profile;
mod release_profile;

pub use custom_format::{
    SaveFormatError, custom_format, custom_formats, delete_custom_formats, delete_formats_in,
    format_in, formats_in, insert_custom_format, insert_format_in, set_include_when_renaming,
    set_include_when_renaming_in, update_custom_format, update_format_in,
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

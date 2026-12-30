//! Provider settings as Sonarr's field lists (`Sonarr.Http/ClientSchema`):
//! each implementation declares its fields, settings are stored as a JSON
//! object keyed by field name, and secrets go out masked.

mod field_definition;
mod settings_failure;
mod settings_fields;
pub mod settings_rules;

pub use field_definition::{FieldDefinition, FieldType, Privacy, SelectOption, ValueKind};
pub use settings_failure::SettingsFailure;
pub use settings_fields::{ADDRESS_FIELDS, FieldValue, PRIVATE_VALUE, field_values, read_fields};

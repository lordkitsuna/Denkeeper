//! An upstream provider's settings (D35, D176, D177) read as a save
//! through the API reads them (`read_fields`, then the implementation's
//! validator): a setting stored as an enum name (`"last"`) becomes the
//! field's option value, and settings Denkeeper rejects are reported, not
//! saved.

use denkeeper_provider::{FieldDefinition, SettingsFailure, read_fields};
use serde_json::{Map, Value};

use super::upstream_model::UpstreamProvider;

/// An upstream provider's settings as the API would store them, or the
/// first problem.
pub(crate) fn settings(
    provider: &UpstreamProvider,
    fields: &[FieldDefinition],
    validate: impl Fn(&Map<String, Value>) -> Vec<SettingsFailure>,
) -> Result<Map<String, Value>, String> {
    let incoming = field_values(&provider.settings, fields);
    let settings = read_fields(fields, &incoming, None).map_err(first_failure)?;
    let failures = validate(&settings);
    if failures.is_empty() {
        Ok(settings)
    } else {
        Err(first_failure(failures))
    }
}

/// The values for `fields` from Sonarr's flattened settings: an enum name
/// (`"last"`, any letter case) becomes the option's value; a field Sonarr
/// doesn't have is left out (its default applies).
fn field_values(settings: &Map<String, Value>, fields: &[FieldDefinition]) -> Vec<(String, Value)> {
    fields
        .iter()
        .filter_map(|field| {
            let value = settings.get(field.name)?;
            let value = match value {
                Value::String(name) if !field.select_options.is_empty() => field
                    .select_options
                    .iter()
                    .find(|option| same_name(&option.name, name))
                    .map_or_else(|| value.clone(), |option| Value::from(option.value)),
                other => other.clone(),
            };
            Some((field.name.to_owned(), value))
        })
        .collect()
}

/// Option names compared as upstream's enum converter does: letter case and
/// spaces aside (`"Last"`, `"last"`; `"Keep Seeding"`, `"keepSeeding"`).
fn same_name(option: &str, stored: &str) -> bool {
    let plain = |text: &str| {
        text.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    plain(option) == plain(stored)
}

fn first_failure(failures: Vec<SettingsFailure>) -> String {
    failures
        .into_iter()
        .next()
        .map(|failure| {
            if failure.property_name.is_empty() {
                failure.message
            } else {
                format!("{}: {}", failure.property_name, failure.message)
            }
        })
        .unwrap_or_else(|| "its settings aren't valid".to_owned())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use serde_json::json;

    #[test]
    fn enum_names_become_option_values() {
        let fields = denkeeper_download::find_implementation("Transmission")
            .unwrap()
            .fields(denkeeper_profiles::Library::Series);
        let Value::Object(settings) = json!({
            "host": "localhost", "port": 9091, "recentTvPriority": "last",
            "olderTvPriority": "First", "notAField": 1
        }) else {
            unreachable!()
        };
        let values: HashMap<String, Value> = field_values(&settings, &fields).into_iter().collect();
        assert_eq!(values["recentTvPriority"], 0);
        assert_eq!(values["olderTvPriority"], 1);
        assert_eq!(values["host"], "localhost");
        assert!(
            !values.contains_key("notAField"),
            "a stored setting the provider has no field for is dropped: {values:?}"
        );
    }

    #[test]
    fn names_compare_without_case_or_spaces() {
        assert!(
            same_name("Keep Seeding", "keepSeeding"),
            "a name with a space matches its camel case"
        );
        assert!(
            same_name("Last", "last"),
            "names compare with their case ignored"
        );
        assert!(!same_name("Last", "first"), "different names don't match");
    }
}

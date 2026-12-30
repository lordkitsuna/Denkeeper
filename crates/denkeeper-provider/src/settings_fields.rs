//! Settings to and from field lists, as upstream's `SchemaBuilder`.

use serde_json::Map;
use serde_json::Value;

use crate::FieldDefinition;
use crate::SettingsFailure;
use crate::ValueKind;

/// What a secret's value is replaced with on the way out; sent back
/// unchanged, it keeps the stored secret.
pub const PRIVATE_VALUE: &str = "********";

/// The settings that say where a provider is: a save changing one keeps no
/// masked secret ([`read_fields`]).
pub const ADDRESS_FIELDS: &[&str] = &["host", "baseUrl", "url", "server"];

/// A field with the value it shows.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldValue<'a> {
    pub definition: &'a FieldDefinition,
    pub value: Value,
}

/// The fields of stored settings, in declaration order. A setting missing
/// from `stored` shows its default; a non-empty secret shows as
/// [`PRIVATE_VALUE`], and a secret list of pairs (a webhook's headers)
/// shows its keys with each non-empty value masked.
#[must_use]
pub fn field_values<'a>(
    definitions: &'a [FieldDefinition],
    stored: &Map<String, Value>,
) -> Vec<FieldValue<'a>> {
    let mut values = Vec::with_capacity(definitions.len());
    for definition in definitions {
        let mut value = stored
            .get(definition.name)
            .cloned()
            .unwrap_or_else(|| definition.default.clone());
        let is_set = !(value.is_null() || value.as_str() == Some(""));
        if definition.is_secret() && definition.value_kind == ValueKind::KeyValueList {
            if let Value::Array(pairs) = &mut value {
                for pair in pairs {
                    if let Some(text) = pair.get_mut("value")
                        && !(text.is_null() || text.as_str() == Some(""))
                    {
                        *text = Value::String(PRIVATE_VALUE.to_owned());
                    }
                }
            }
        } else if definition.is_secret() && is_set {
            value = Value::String(PRIVATE_VALUE.to_owned());
        }
        values.push(FieldValue { definition, value });
    }
    values
}

/// Settings from incoming `(name, value)` fields. As upstream: names match
/// exactly, a field not sent takes its default (not the stored value), and
/// [`PRIVATE_VALUE`] for a secret keeps the value in `existing`. With no
/// value there (a new provider, or a row stored without it) the mask means
/// none and the secret takes its default: upstream stores the mask itself
/// on an add, which a later save then keeps as the secret. Not upstream's:
/// when the save changes where the provider is ([`ADDRESS_FIELDS`]), the
/// mask keeps nothing, so a stored secret never goes to a new address
/// (the audit's S6); a secret pair's masked value keeps the stored value
/// of the pair with its key (S5).
pub fn read_fields(
    definitions: &[FieldDefinition],
    incoming: &[(String, Value)],
    existing: Option<&Map<String, Value>>,
) -> Result<Map<String, Value>, Vec<SettingsFailure>> {
    let mut settings = Map::new();
    let mut failures = Vec::new();
    let sent_value = |name: &str| {
        incoming
            .iter()
            .find(|(sent, _)| sent == name)
            .map(|(_, value)| value)
    };
    let existing = existing.filter(|stored| {
        !definitions
            .iter()
            .filter(|definition| ADDRESS_FIELDS.contains(&definition.name))
            .any(|definition| {
                let sent = sent_value(definition.name).unwrap_or(&definition.default);
                let kept = stored.get(definition.name).unwrap_or(&definition.default);
                text_of(sent).trim() != text_of(kept).trim()
            })
    });
    for definition in definitions {
        let sent = sent_value(definition.name);
        let value = match sent {
            None => definition.default.clone(),
            Some(value) if definition.is_secret() && value.as_str() == Some(PRIVATE_VALUE) => {
                existing
                    .and_then(|stored| stored.get(definition.name))
                    .cloned()
                    .unwrap_or_else(|| definition.default.clone())
            }
            Some(value)
                if definition.is_secret() && definition.value_kind == ValueKind::KeyValueList =>
            {
                let Some(mut pairs) = key_values(value) else {
                    failures.push(SettingsFailure::new(
                        &pascal_case(definition.name),
                        format!("'{}' has an invalid value.", definition.label),
                        value.clone(),
                        "PredicateValidator",
                    ));
                    continue;
                };
                let stored = existing.and_then(|stored| stored.get(definition.name));
                if let Value::Array(items) = &mut pairs {
                    for pair in items {
                        if pair["value"].as_str() != Some(PRIVATE_VALUE) {
                            continue;
                        }
                        let kept = stored
                            .and_then(Value::as_array)
                            .and_then(|stored| {
                                stored.iter().find(|item| item["key"] == pair["key"])
                            })
                            .map_or_else(
                                || Value::String(String::new()),
                                |item| item["value"].clone(),
                            );
                        pair["value"] = kept;
                    }
                }
                pairs
            }
            Some(value) => match convert(definition.value_kind, value) {
                Some(converted) => converted,
                None => {
                    failures.push(SettingsFailure::new(
                        &pascal_case(definition.name),
                        format!("'{}' has an invalid value.", definition.label),
                        value.clone(),
                        "PredicateValidator",
                    ));
                    continue;
                }
            },
        };
        settings.insert(definition.name.to_owned(), value);
    }
    if failures.is_empty() {
        Ok(settings)
    } else {
        Err(failures)
    }
}

/// Upstream's value converters: numbers parse from their text and fall back
/// to zero; text and booleans must already have their JSON type.
fn convert(kind: ValueKind, value: &Value) -> Option<Value> {
    match kind {
        ValueKind::Integer => Some(Value::from(
            text_of(value).trim().parse::<i64>().unwrap_or(0),
        )),
        ValueKind::Float => Some(
            serde_json::Number::from_f64(text_of(value).trim().parse::<f64>().unwrap_or(0.0))
                .map_or(Value::from(0), Value::Number),
        ),
        ValueKind::OptionalInteger => Some(
            text_of(value)
                .trim()
                .parse::<i64>()
                .map_or(Value::Null, Value::from),
        ),
        ValueKind::OptionalFloat => Some(
            text_of(value)
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map_or(Value::Null, Value::Number),
        ),
        ValueKind::Text => match value {
            Value::String(_) | Value::Null => Some(value.clone()),
            _ => None,
        },
        ValueKind::Bool => match value {
            Value::Bool(_) => Some(value.clone()),
            _ => None,
        },
        ValueKind::IntegerList => list(value, |item| {
            text_of(item).trim().parse::<i64>().ok().map(Value::from)
        }),
        ValueKind::TextList => list(value, |item| {
            Some(Value::String(text_of(item).trim().to_owned()))
        }),
        ValueKind::KeyValueList => key_values(value),
    }
}

/// Pairs as `{"key", "value"}` objects; `null` is none. Pairs without a
/// key are dropped, as the binder drops them upstream.
fn key_values(value: &Value) -> Option<Value> {
    let items = match value {
        Value::Null => return Some(Value::Array(Vec::new())),
        Value::Array(items) => items,
        _ => return None,
    };
    let mut pairs = Vec::with_capacity(items.len());
    for item in items {
        let key = item.get("key").map(text_of).unwrap_or_default();
        if key.trim().is_empty() {
            continue;
        }
        let value = item.get("value").map(text_of).unwrap_or_default();
        pairs.push(serde_json::json!({ "key": key, "value": value }));
    }
    Some(Value::Array(pairs))
}

/// An array as is, or a comma separated string split, as upstream.
fn list(value: &Value, item: impl Fn(&Value) -> Option<Value>) -> Option<Value> {
    let items: Vec<Value> = match value {
        Value::Null => Vec::new(),
        Value::Array(items) => items.clone(),
        other => text_of(other)
            .split(',')
            .filter(|part| !part.is_empty())
            .map(|part| Value::String(part.to_owned()))
            .collect(),
    };
    let mut converted = Vec::with_capacity(items.len());
    for value in &items {
        converted.push(item(value)?);
    }
    Some(Value::Array(converted))
}

/// .NET's `JsonElement.ToString()`: a string's contents, other values as
/// their JSON text.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn pascal_case(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FieldType;

    #[test]
    fn key_value_lists_keep_pairs_with_a_key() {
        let posted = serde_json::json!([
            {"key": "X-Token", "value": "abc"},
            {"key": "", "value": "dropped"},
            {"key": "Count", "value": 3}
        ]);
        assert_eq!(
            convert(ValueKind::KeyValueList, &posted),
            Some(serde_json::json!([
                {"key": "X-Token", "value": "abc"},
                {"key": "Count", "value": "3"}
            ]))
        );
        assert_eq!(
            convert(ValueKind::KeyValueList, &Value::Null),
            Some(serde_json::json!([]))
        );
        assert_eq!(convert(ValueKind::KeyValueList, &Value::from("x")), None);
    }
    use crate::Privacy;
    use serde_json::json;

    fn definitions() -> Vec<FieldDefinition> {
        vec![
            FieldDefinition::new(
                "host",
                "Host",
                FieldType::Textbox,
                ValueKind::Text,
                json!("localhost"),
            ),
            FieldDefinition::new(
                "port",
                "Port",
                FieldType::Textbox,
                ValueKind::Integer,
                json!(9091),
            ),
            FieldDefinition::new(
                "password",
                "Password",
                FieldType::Password,
                ValueKind::Text,
                Value::Null,
            )
            .with_privacy(Privacy::Password),
            FieldDefinition::new(
                "addPaused",
                "Add Paused",
                FieldType::Checkbox,
                ValueKind::Bool,
                json!(false),
            ),
        ]
    }

    fn incoming(fields: Value) -> Vec<(String, Value)> {
        let mut pairs = Vec::new();
        for (name, value) in fields.as_object().expect("an object").iter() {
            pairs.push((name.clone(), value.clone()));
        }
        pairs
    }

    #[test]
    fn secrets_go_out_masked_and_come_back_unchanged() {
        let definitions = definitions();
        let stored = json!({"host": "box", "port": 1, "password": "hunter2", "addPaused": true});
        let stored = stored.as_object().expect("an object");
        let shown = field_values(&definitions, stored);
        assert_eq!(shown[2].value, json!(PRIVATE_VALUE), "password masked");
        assert_eq!(shown[0].value, json!("box"), "host shown");

        let read = read_fields(
            &definitions,
            &incoming(json!({"host": "box", "port": "2", "password": PRIVATE_VALUE})),
            Some(stored),
        )
        .expect("valid fields");
        assert_eq!(
            read["password"],
            json!("hunter2"),
            "mask keeps the stored secret"
        );
        assert_eq!(read["port"], json!(2), "numbers parse from text");
        assert_eq!(
            read["addPaused"],
            json!(false),
            "unsent fields take their default"
        );
    }

    #[test]
    fn a_new_address_keeps_no_masked_secret() {
        let defs = definitions();
        let stored = read_fields(
            &defs,
            &incoming(json!({"host": "box", "password": "hunter2"})),
            None,
        )
        .unwrap();
        let same = read_fields(
            &defs,
            &incoming(json!({"host": " box ", "port": "2", "password": PRIVATE_VALUE})),
            Some(&stored),
        )
        .unwrap();
        assert_eq!(same["password"], "hunter2", "the same host keeps it");
        let moved = read_fields(
            &defs,
            &incoming(json!({"host": "elsewhere", "password": PRIVATE_VALUE})),
            Some(&stored),
        )
        .unwrap();
        assert_eq!(moved["password"], Value::Null, "a new host gets none (S6)");
    }

    #[test]
    fn secret_pairs_mask_their_values_and_keep_them_by_key() {
        let defs = vec![
            FieldDefinition::new(
                "headers",
                "Headers",
                FieldType::KeyValueList,
                ValueKind::KeyValueList,
                json!([]),
            )
            .with_privacy(Privacy::Password),
        ];
        let stored = read_fields(
            &defs,
            &incoming(json!({"headers": [
                {"key": "Authorization", "value": "Bearer token"},
                {"key": "X-Empty", "value": ""}
            ]})),
            None,
        )
        .unwrap();
        let shown = field_values(&defs, &stored);
        assert_eq!(
            shown[0].value,
            json!([
                {"key": "Authorization", "value": PRIVATE_VALUE},
                {"key": "X-Empty", "value": ""}
            ]),
            "values masked, keys shown (S5)"
        );
        let saved = read_fields(
            &defs,
            &incoming(json!({"headers": [
                {"key": "Authorization", "value": PRIVATE_VALUE},
                {"key": "X-New", "value": PRIVATE_VALUE},
                {"key": "X-Plain", "value": "seen"}
            ]})),
            Some(&stored),
        )
        .unwrap();
        assert_eq!(
            saved["headers"],
            json!([
                {"key": "Authorization", "value": "Bearer token"},
                {"key": "X-New", "value": ""},
                {"key": "X-Plain", "value": "seen"}
            ]),
            "a masked value keeps its key's, a key not stored gets none"
        );
    }

    #[test]
    fn a_mask_with_nothing_stored_is_no_secret() {
        let definitions = definitions();
        let sent = incoming(json!({"host": "box", "password": PRIVATE_VALUE}));
        let stored = json!({"host": "box"});
        for existing in [None, stored.as_object()] {
            let read = read_fields(&definitions, &sent, existing).expect("valid fields");
            assert_eq!(
                read["password"],
                Value::Null,
                "the mask is never stored ({existing:?})"
            );
        }
    }

    #[test]
    fn empty_secrets_are_not_masked() {
        let definitions = definitions();
        let shown = field_values(&definitions, &Map::new());
        assert_eq!(shown[2].value, Value::Null, "nothing to hide");
        assert_eq!(
            shown[1].value,
            json!(9091),
            "defaults fill missing settings"
        );
    }

    #[test]
    fn wrong_types_fail_and_unparsable_numbers_become_zero() {
        let definitions = definitions();
        let failures = read_fields(
            &definitions,
            &incoming(json!({"host": 5, "addPaused": "yes"})),
            None,
        )
        .expect_err("text and booleans keep their JSON types");
        let names: Vec<&str> = failures
            .iter()
            .map(|failure| failure.property_name.as_str())
            .collect();
        assert_eq!(names, ["Host", "AddPaused"], "{failures:?}");

        let read =
            read_fields(&definitions, &incoming(json!({"port": "abc"})), None).expect("valid");
        assert_eq!(read["port"], json!(0), "upstream's ParseInt32 ?? 0");
    }
}

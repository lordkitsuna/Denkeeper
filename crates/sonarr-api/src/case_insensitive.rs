//! [`CaseInsensitive`]: reads request JSON the way Sonarr's STJson settings do.
//!
//! Sonarr deserializes with `PropertyNameCaseInsensitive = true` and a
//! case-insensitive `JsonStringEnumConverter`, so `{"Name": "RssSync"}` and
//! `{"priority": "HIGH"}` are accepted. serde matches names exactly. This
//! deserializer sits between `serde_json::Value` and any `Deserialize` type and
//! rewrites object keys and enum strings to the spelling the type expects,
//! using the field and variant lists serde hands to `deserialize_struct` and
//! `deserialize_enum`. Types need no extra code.
//!
//! Not supported: enums given as numbers (STJson's `allowIntegerValues`),
//! since serde's variant order doesn't match Sonarr's enum values.

use std::vec;

use serde::de::value::StringDeserializer;
use serde::de::{self, DeserializeOwned, Visitor};
use serde::forward_to_deserialize_any;
use serde_json::{Map, Value};

/// Deserializes `value` into `T`, matching property names and enum values
/// without regard to letter case.
pub fn from_value<T: DeserializeOwned>(value: Value) -> Result<T, serde_json::Error> {
    T::deserialize(CaseInsensitive(value))
}

/// A `serde_json::Value` that deserializes with case-insensitive names.
#[derive(Debug)]
pub struct CaseInsensitive(pub Value);

/// The spelling in `expected` that matches `given` ignoring case, else `given`.
fn canonical(given: String, expected: &'static [&'static str]) -> String {
    for name in expected {
        if name.eq_ignore_ascii_case(&given) {
            return (*name).to_owned();
        }
    }
    given
}

impl<'de> de::Deserializer<'de> for CaseInsensitive {
    type Error = serde_json::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.0 {
            Value::Object(map) => visitor.visit_map(ObjectAccess::new(map, &[])),
            Value::Array(items) => visitor.visit_seq(ArrayAccess(items.into_iter())),
            other => de::Deserializer::deserialize_any(other, visitor),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.0 {
            Value::Object(map) => visitor.visit_map(ObjectAccess::new(map, fields)),
            other => de::Deserializer::deserialize_struct(other, name, fields, visitor),
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        match self.0 {
            Value::String(given) => {
                let variant = Value::String(canonical(given, variants));
                de::Deserializer::deserialize_enum(variant, name, variants, visitor)
            }
            other => de::Deserializer::deserialize_enum(other, name, variants, visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.0 {
            Value::Null => visitor.visit_none(),
            other => visitor.visit_some(CaseInsensitive(other)),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map identifier
        ignored_any
    }
}

/// Map access over a JSON object, renaming keys to `fields` where they match.
struct ObjectAccess {
    entries: vec::IntoIter<(String, Value)>,
    pending: Option<Value>,
}

impl ObjectAccess {
    fn new(map: Map<String, Value>, fields: &'static [&'static str]) -> Self {
        let mut entries = Vec::with_capacity(map.len());
        for (key, value) in map {
            entries.push((canonical(key, fields), value));
        }
        Self {
            entries: entries.into_iter(),
            pending: None,
        }
    }
}

impl<'de> de::MapAccess<'de> for ObjectAccess {
    type Error = serde_json::Error;

    fn next_key_seed<K: de::DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        use serde::de::IntoDeserializer;

        let Some((key, value)) = self.entries.next() else {
            return Ok(None);
        };
        self.pending = Some(value);
        let key: StringDeserializer<serde_json::Error> = key.into_deserializer();
        seed.deserialize(key).map(Some)
    }

    fn next_value_seed<V: de::DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, Self::Error> {
        // serde always asks for a key before its value; a missing one is a bug
        // in the caller, reported as an error rather than a panic.
        let value = self
            .pending
            .take()
            .ok_or_else(|| de::Error::custom("value requested before key"))?;
        seed.deserialize(CaseInsensitive(value))
    }
}

/// Sequence access over a JSON array, keeping elements case-insensitive.
struct ArrayAccess(vec::IntoIter<Value>);

impl<'de> de::SeqAccess<'de> for ArrayAccess {
    type Error = serde_json::Error;

    fn next_element_seed<T: de::DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Self::Error> {
        match self.0.next() {
            Some(value) => seed.deserialize(CaseInsensitive(value)).map(Some),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::json;

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "camelCase")]
    enum Priority {
        Low,
        Normal,
        High,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct Inner {
        series_id: i32,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct Outer {
        name: String,
        priority: Option<Priority>,
        inner: Inner,
        items: Vec<Inner>,
        #[serde(default)]
        send_updates_to_client: bool,
    }

    #[test]
    fn names_and_enum_values_match_in_any_case_at_any_depth() {
        let parsed: Outer = from_value(json!({
            "NAME": "RssSync",
            "Priority": "HIGH",
            "inner": {"SeriesId": 7},
            "ITEMS": [{"seriesid": 1}, {"seriesId": 2}],
            "sendupdatestoclient": true,
        }))
        .unwrap();
        assert_eq!(
            parsed,
            Outer {
                name: "RssSync".to_owned(),
                priority: Some(Priority::High),
                inner: Inner { series_id: 7 },
                items: vec![Inner { series_id: 1 }, Inner { series_id: 2 }],
                send_updates_to_client: true,
            }
        );
    }

    #[test]
    fn null_and_missing_options_are_none_and_unknown_fields_are_ignored() {
        let parsed: Outer = from_value(json!({
            "name": "x", "priority": null, "inner": {"seriesId": 1}, "items": [], "extra": 5,
        }))
        .unwrap();
        assert_eq!(parsed.priority, None);
    }

    #[test]
    fn wrong_types_and_unknown_enum_values_are_still_errors() {
        let bad_type = from_value::<Inner>(json!({"seriesId": "seven"}));
        assert!(bad_type.is_err(), "a string is not an i32");
        let bad_variant = from_value::<Priority>(json!("urgent"));
        assert!(bad_variant.is_err(), "unknown variants stay unknown");
        assert_eq!(from_value::<Priority>(json!("Low")).unwrap(), Priority::Low);
        assert_eq!(
            from_value::<Priority>(json!("normal")).unwrap(),
            Priority::Normal
        );
    }

    #[test]
    fn plain_values_keep_their_original_keys() {
        let parsed: Value = from_value(json!({"SeriesIds": [3, 1]})).unwrap();
        assert_eq!(parsed, json!({"SeriesIds": [3, 1]}));
    }
}

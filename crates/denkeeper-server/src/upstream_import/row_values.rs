//! Upstream's column encodings decoded, as the Sonarr, Radarr and Lidarr
//! readers (D35, D176, D177) share them (`Datastore/Converters`):
//! embedded documents are camelCase JSON text, qualities and languages
//! their ids, custom format conditions `{type, body}` pairs, dates text,
//! booleans 0 or 1.

use chrono::{DateTime, NaiveDateTime, Utc};
use denkeeper_profiles::custom_format::StoredSpecification;
use denkeeper_profiles::movie_profiles::MovieProfileItem;
use serde_json::Value;

use super::sqlite_reader::Row;

/// `{type, body}` conditions to Denkeeper's stored shape: the body's
/// `name`, `negate` and `required` become their own fields, the rest
/// `fields`.
pub(crate) fn specifications(stored: &Value) -> Vec<StoredSpecification> {
    stored
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|wrapper| {
            let implementation = wrapper.get("type")?.as_str()?.to_owned();
            let mut body = wrapper.get("body")?.as_object()?.clone();
            let name = body
                .remove("name")
                .and_then(|name| name.as_str().map(str::to_owned))
                .unwrap_or_default();
            let negate = body
                .remove("negate")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let required = body
                .remove("required")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            Some(StoredSpecification {
                name,
                implementation,
                negate,
                required,
                fields: body,
            })
        })
        .collect()
}

/// The conditions [`specifications`] leaves out, having no `type` or no
/// `body` object, each as upstream stored it (compact JSON), for the
/// import's warnings.
pub(crate) fn dropped_specifications(stored: &Value) -> Vec<String> {
    stored
        .as_array()
        .into_iter()
        .flatten()
        .filter(|wrapper| {
            wrapper.get("type").and_then(Value::as_str).is_none()
                || wrapper.get("body").and_then(Value::as_object).is_none()
        })
        .map(Value::to_string)
        .collect()
}

pub(crate) fn format_items(stored: &Value) -> Vec<(i32, i32)> {
    stored
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let format = i32::try_from(item.get("format")?.as_i64()?).ok()?;
            let score = item
                .get("score")
                .and_then(Value::as_i64)
                .and_then(|score| i32::try_from(score).ok())
                .unwrap_or(0);
            Some((format, score))
        })
        .collect()
}

/// A JSON array of terms, blanks dropped.
pub(crate) fn terms(stored: &Value) -> Vec<String> {
    stored
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|term| !term.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// A JSON list of ids (`[1, 2]`), or `[{"id": 1}]`.
pub(crate) fn ids(stored: &Value) -> Vec<i32> {
    stored
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_i64().or_else(|| item.get("id")?.as_i64()))
        .filter_map(|id| i32::try_from(id).ok())
        .collect()
}

/// JSON stored as text; `Null` when absent or unreadable.
pub(crate) fn json(row: &Row, column: &str) -> Value {
    match row.get(column) {
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or(Value::Null),
        Some(other) => other.clone(),
        None => Value::Null,
    }
}

pub(crate) fn text(row: &Row, column: &str) -> Option<String> {
    match row.get(column)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

pub(crate) fn optional_i64(row: &Row, column: &str) -> Option<i64> {
    match row.get(column)? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|f| f as i64)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

pub(crate) fn optional_int(row: &Row, column: &str) -> Option<i32> {
    optional_i64(row, column).and_then(|value| i32::try_from(value).ok())
}

pub(crate) fn int(row: &Row, column: &str) -> i32 {
    optional_int(row, column).unwrap_or(0)
}

pub(crate) fn float(row: &Row, column: &str) -> Option<f64> {
    match row.get(column)? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// SQLite has no booleans: 0 or 1.
pub(crate) fn flag(row: &Row, column: &str) -> bool {
    optional_i64(row, column).is_some_and(|value| value != 0)
}

/// Sonarr's date-time text: `2024-01-02 03:04:05Z`, with or without
/// fractions, `T` or the `Z`; always UTC.
pub(crate) fn date_time(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim();
    if let Ok(parsed) = DateTime::parse_from_rfc3339(text) {
        return Some(parsed.with_timezone(&Utc));
    }
    let bare = text.trim_end_matches('Z').replace('T', " ");
    NaiveDateTime::parse_from_str(&bare, "%Y-%m-%d %H:%M:%S%.f")
        .ok()
        .map(|naive| naive.and_utc())
}

/// Radarr's stored `Items` (`QualityIntConverter`: a quality is its id;
/// an object `{"id": n}` is read too): qualities carry no id, groups
/// theirs from 1000 and a name.
pub(crate) fn profile_items(stored: &Value) -> Result<Vec<MovieProfileItem>, String> {
    let items = stored
        .as_array()
        .ok_or_else(|| "its qualities aren't a list".to_owned())?;
    items.iter().map(profile_item).collect()
}

fn profile_item(stored: &Value) -> Result<MovieProfileItem, String> {
    let number = |value: &Value| value.as_i64().and_then(|id| i32::try_from(id).ok());
    let quality = match stored.get("quality") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            number(value)
                .or_else(|| number(value.get("id")?))
                .ok_or_else(|| format!("a quality isn't an id: {value}"))?,
        ),
    };
    Ok(MovieProfileItem {
        id: stored.get("id").and_then(number).unwrap_or(0),
        name: stored
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        quality,
        items: match stored.get("items").and_then(Value::as_array) {
            Some(items) => items.iter().map(profile_item).collect::<Result<_, _>>()?,
            None => Vec::new(),
        },
        allowed: stored
            .get("allowed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json as js;

    #[test]
    fn conditions_unwrap_to_the_stored_shape() {
        let stored = specifications(&js!([
            {"type": "ReleaseTitleSpecification",
             "body": {"name": "x265", "negate": true, "required": false, "value": "x265|HEVC"}},
            {"type": "SourceSpecification", "body": {"name": "Web", "value": 7}},
            {"broken": true}
        ]));
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].implementation, "ReleaseTitleSpecification");
        assert_eq!(stored[0].name, "x265");
        assert!(stored[0].negate, "the negate flag is kept");
        assert_eq!(
            stored[0].fields,
            js!({"value": "x265|HEVC"}).as_object().unwrap().clone()
        );
        assert_eq!(stored[0].to_specification().map(|_| ()), Ok(()));
        assert_eq!(stored[1].fields["value"], 7);
    }

    #[test]
    fn conditions_without_a_type_or_body_are_named_for_the_warnings() {
        let stored = js!([
            {"type": "ReleaseTitleSpecification", "body": {"name": "x265"}},
            {"body": {"name": "Typeless"}},
            {"type": "SourceSpecification"},
            {"type": "SourceSpecification", "body": "not an object"}
        ]);
        assert_eq!(specifications(&stored).len(), 1, "one condition reads");
        assert_eq!(
            dropped_specifications(&stored),
            [
                r#"{"body":{"name":"Typeless"}}"#,
                r#"{"type":"SourceSpecification"}"#,
                r#"{"body":"not an object","type":"SourceSpecification"}"#
            ],
            "the other three, as stored"
        );
    }

    #[test]
    fn radarrs_stored_profile_items_are_read() {
        let items = profile_items(&js!([
            {"quality": 0, "items": [], "allowed": false},
            {"id": 1001, "name": "WEB 1080p", "allowed": true,
             "items": [{"quality": 3, "items": [], "allowed": true},
                       {"quality": {"id": 15}, "items": [], "allowed": true}]}
        ]))
        .unwrap();
        assert_eq!(items[0].quality, Some(0));
        assert_eq!((items[0].id, items[0].allowed), (0, false));
        assert_eq!(items[1].id, 1001);
        assert_eq!(items[1].name.as_deref(), Some("WEB 1080p"));
        assert_eq!(items[1].quality, None);
        assert_eq!(
            items[1]
                .items
                .iter()
                .map(|item| item.quality)
                .collect::<Vec<_>>(),
            [Some(3), Some(15)]
        );
        assert!(
            profile_items(&js!([{"quality": "x", "allowed": true}])).is_err(),
            "a quality that isn't a number is refused"
        );
        assert!(
            profile_items(&js!({})).is_err(),
            "profile items that aren't a list are refused"
        );
    }

    #[test]
    fn id_lists_take_both_shapes() {
        assert_eq!(ids(&js!([1, 2])), [1, 2]);
        assert_eq!(ids(&js!([{"id": 3}])), [3]);
        assert!(ids(&Value::Null).is_empty(), "null is an empty id list");
    }
}

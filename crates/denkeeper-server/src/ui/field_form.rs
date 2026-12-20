//! Forms built from an API field list (upstream's `FieldDefinition`s):
//! providers' settings and custom format conditions.

use serde_json::Value;

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// One control for an API field.
pub struct FormField {
    /// The input's name: `field.` and the API's field name.
    pub input: String,
    pub label: String,
    pub help: String,
    /// `text`, `password`, `number`, `checkbox`, `select`, `multiselect` or
    /// `list` (comma-separated numbers or words).
    pub control: &'static str,
    pub value: String,
    pub checked: bool,
    pub advanced: bool,
    pub options: Vec<(String, String, bool)>,
    pub step: &'static str,
}

/// The form's controls for the API's fields.
pub fn form_fields(fields: &[Value], prefix: &str) -> Vec<FormField> {
    let mut controls = Vec::with_capacity(fields.len());
    for field in fields {
        if field["hidden"].as_str() == Some("hidden") {
            continue;
        }
        let kind = field["type"].as_str().unwrap_or("textbox");
        let value = &field["value"];
        let private = field["privacy"]
            .as_str()
            .is_some_and(|privacy| privacy != "normal");
        let options: Vec<(String, String, bool)> = field["selectOptions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|option| {
                let option_value = &option["value"];
                let selected = match value {
                    Value::Array(chosen) => chosen.contains(option_value),
                    other => other == option_value,
                };
                // Text values (root folder paths) as they are, not quoted.
                let shown = option_value
                    .as_str()
                    .map_or_else(|| option_value.to_string(), str::to_owned);
                (shown, text(&option["name"]), selected)
            })
            .collect();
        let control = match (kind, value, options.is_empty()) {
            ("checkbox", _, _) => "checkbox",
            ("keyValueList", _, _) => "pairs",
            ("select", Value::Array(_), false) => "multiselect",
            ("select", _, false) => "select",
            ("select" | "tag", _, true) => "list",
            ("number", _, _) => "number",
            _ if private || kind == "password" => "password",
            _ => "text",
        };
        let shown = match value {
            Value::Null => String::new(),
            // One `key: value` per line.
            Value::Array(items) if kind == "keyValueList" => items
                .iter()
                .map(|pair| format!("{}: {}", text(&pair["key"]), text(&pair["value"])))
                .collect::<Vec<_>>()
                .join("\n"),
            Value::String(text) => text.clone(),
            Value::Array(items) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map_or_else(|| item.to_string(), str::to_owned)
                })
                .collect::<Vec<_>>()
                .join(", "),
            other => other.to_string(),
        };
        controls.push(FormField {
            input: format!("{prefix}{}", text(&field["name"])),
            label: text(&field["label"]),
            help: text(&field["helpText"]),
            control,
            checked: value == &Value::Bool(true),
            value: shown,
            advanced: field["advanced"] == true,
            options,
            step: if field["isFloat"] == true { "any" } else { "1" },
        });
    }
    controls
}

/// The posted form, read by hand: multi-selects repeat their name, which
/// `Form` into a struct can't hold.
pub struct Posted(pub Vec<(String, String)>);

impl Posted {
    pub fn first(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn all(&self, name: &str) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect()
    }
}

/// A number from a form, as the field expects it; empty is `null`.
pub fn number(text: &str, float: bool) -> Value {
    let text = text.trim();
    if text.is_empty() {
        return Value::Null;
    }
    if float {
        text.parse::<f64>()
            .ok()
            .map_or(Value::String(text.to_owned()), Value::from)
    } else {
        text.parse::<i64>()
            .map_or_else(|_| Value::String(text.to_owned()), Value::from)
    }
}

/// A list entry: a number when it reads as one (categories), else text.
pub fn list_item(text: &str) -> Value {
    text.parse::<i64>()
        .map_or_else(|_| Value::String(text.to_owned()), Value::from)
}

/// `key: value` lines as `[{"key", "value"}]`; lines without a colon or
/// a key are dropped.
fn key_value_lines(text: &str) -> Value {
    Value::Array(
        text.lines()
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| (key.trim(), value.trim()))
            .filter(|(key, _)| !key.is_empty())
            .map(|(key, value)| serde_json::json!({"key": key, "value": value}))
            .collect(),
    )
}

/// Writes posted values into `fields`, each as its type reads them; inputs
/// are named `prefix` plus the field's name.
pub fn apply_fields(fields: &mut [Value], posted: &Posted, prefix: &str) {
    for field in fields {
        let input = format!("{prefix}{}", text(&field["name"]));
        let kind = field["type"].as_str().unwrap_or("textbox").to_owned();
        let has_options = field["selectOptions"]
            .as_array()
            .is_some_and(|options| !options.is_empty());
        let is_list = field["value"].is_array() || (kind == "tag");
        let new_value = match kind.as_str() {
            "checkbox" => Value::Bool(posted.first(&input).is_some()),
            "keyValueList" => key_value_lines(posted.first(&input).unwrap_or_default()),
            "select" if has_options && is_list => {
                Value::Array(posted.all(&input).into_iter().map(list_item).collect())
            }
            "select" if has_options => number(posted.first(&input).unwrap_or_default(), false),
            "select" | "tag" => Value::Array(
                posted
                    .first(&input)
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(list_item)
                    .collect(),
            ),
            "number" => number(
                posted.first(&input).unwrap_or_default(),
                field["isFloat"] == true,
            ),
            _ => match posted.first(&input) {
                Some(value) => Value::String(value.to_owned()),
                None => continue,
            },
        };
        field["value"] = new_value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_value_lines_read_name_colon_value() {
        assert_eq!(
            key_value_lines("X-Token: abc\nbad line\n: no key\nAccept: a:b"),
            serde_json::json!([
                {"key": "X-Token", "value": "abc"},
                {"key": "Accept", "value": "a:b"}
            ])
        );
    }
}

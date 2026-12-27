//! [`ReleaseProfileResource`]: upstream's v5 `ReleaseProfileResource`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseProfileResource {
    pub id: i32,
    pub name: Option<String>,
    pub enabled: bool,
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    pub air_date_restriction: bool,
    pub air_date_grace_period: i32,
    pub allow_season_pack_without_all_episodes_aired: bool,
    pub indexer_ids: Vec<i32>,
    pub tags: Vec<i32>,
    pub excluded_tags: Vec<i32>,
}

/// What a client sends; missing values take upstream's defaults. The grace
/// period has none: upstream requires it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReleaseProfileRequest {
    pub id: i32,
    pub name: Option<String>,
    pub enabled: bool,
    pub required: Option<Vec<String>>,
    pub ignored: Option<Vec<String>>,
    pub air_date_restriction: bool,
    pub air_date_grace_period: Option<i32>,
    pub allow_season_pack_without_all_episodes_aired: bool,
    pub indexer_ids: Option<Vec<i32>>,
    pub tags: Option<Vec<i32>>,
    pub excluded_tags: Option<Vec<i32>>,
}

/// Radarr's v3 `ReleaseProfileResource` (D105): one indexer, no air date
/// rules, no excluded tags. Upstream's serializer leaves out a null name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieReleaseProfileResource {
    pub id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub enabled: bool,
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    pub indexer_id: i32,
    pub tags: Vec<i32>,
}

/// What a client sends to `/api/v3/releaseprofile`. `required` and
/// `ignored` are a list or, for older clients, one comma-separated string
/// (upstream's `ParseArray`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MovieReleaseProfileRequest {
    pub id: i32,
    pub name: Option<String>,
    pub enabled: bool,
    pub required: serde_json::Value,
    pub ignored: serde_json::Value,
    pub indexer_id: i32,
    pub tags: Option<Vec<i32>>,
}

/// Upstream's `ParseArray`: null is none, a string is split on commas
/// (trimmed, empties dropped), an array is taken as it is. Anything else
/// is refused, naming the field.
pub fn parse_terms(value: &serde_json::Value, title: &str) -> Result<Vec<String>, String> {
    use serde_json::Value;
    match value {
        Value::Null => Ok(Vec::new()),
        Value::String(text) => Ok(text
            .split(',')
            .map(str::trim)
            .filter(|term| !term.is_empty())
            .map(str::to_owned)
            .collect()),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::String(term) => Ok(term.clone()),
                _ => Err(format!(
                    "Invalid field {title}, should be string or string array"
                )),
            })
            .collect(),
        _ => Err(format!(
            "Invalid field {title}, should be string or string array"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn terms_come_as_a_list_or_one_string() {
        assert_eq!(
            parse_terms(&json!(" x265, ,HEVC "), "required"),
            Ok(vec!["x265".to_owned(), "HEVC".to_owned()])
        );
        assert_eq!(
            parse_terms(&json!(["a b", " "]), "required"),
            Ok(vec!["a b".to_owned(), " ".to_owned()])
        );
        assert_eq!(parse_terms(&json!(null), "ignored"), Ok(Vec::new()));
        assert_eq!(
            parse_terms(&json!(5), "ignored"),
            Err("Invalid field ignored, should be string or string array".to_owned())
        );
    }

    #[test]
    fn a_missing_name_is_left_out() {
        let profile = MovieReleaseProfileResource {
            id: 1,
            name: None,
            enabled: true,
            required: vec!["x".to_owned()],
            ignored: Vec::new(),
            indexer_id: 0,
            tags: Vec::new(),
        };
        assert!(
            serde_json::to_value(profile).unwrap().get("name").is_none(),
            "a profile without a name leaves the field out"
        );
    }
}

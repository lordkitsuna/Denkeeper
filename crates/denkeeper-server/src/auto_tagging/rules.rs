//! Upstream's auto tagging rules (D122): `AutoTaggingService.GetTagChanges`,
//! `SpecificationMatchesGroup` and the conditions under
//! `NzbDrone.Core/AutoTagging/Specifications`, with their validators and
//! field definitions.

use std::collections::BTreeSet;

use denkeeper_db::library::{AutoTagRow, SeriesStatus, SeriesType, SeriesView};
use denkeeper_parser::language::Language;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::auto_tagging::countries;
use crate::search::languages::original_language;

/// The conditions, as upstream's schema lists them: by `Order`, which is
/// 1 for all but Series Type's 2. `(implementation, implementation name)`.
pub const IMPLEMENTATIONS: [(&str, &str); 11] = [
    ("GenreSpecification", "Genre"),
    ("MonitoredSpecification", "Monitored"),
    ("NetworkSpecification", "Network"),
    ("OriginalCountrySpecification", "Original Country"),
    ("OriginalLanguageSpecification", "Original Language"),
    ("QualityProfileSpecification", "Quality Profile"),
    ("RootFolderSpecification", "Root Folder"),
    ("StatusSpecification", "Status"),
    ("TagSpecification", "Tag"),
    ("YearSpecification", "Year"),
    ("SeriesTypeSpecification", "Series Type"),
];

/// A condition as stored and as the API's fields carry it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StoredCondition {
    pub name: String,
    pub implementation: String,
    pub negate: bool,
    pub required: bool,
    /// Field name to value: `value`, or `min` and `max`, or `status`.
    pub fields: Map<String, Value>,
}

/// What a condition tests.
#[derive(Debug, Clone, PartialEq)]
enum Test {
    Genre(Vec<String>),
    Monitored,
    Network(Vec<String>),
    OriginalCountry(Vec<String>),
    OriginalLanguage(i32),
    QualityProfile(i32),
    RootFolder(String),
    SeriesType(i32),
    Status(i32),
    Tag(i32),
    Year { min: i32, max: i32 },
}

/// One field of a condition, for the schema.
pub struct FieldShape {
    pub order: i32,
    pub name: &'static str,
    pub label: &'static str,
    /// Upstream's `FieldType` in camelCase: `tag`, `select`,
    /// `qualityProfile`, `rootFolder`, `seriesTag`, `number`.
    pub kind: &'static str,
    /// `(value, name, order)`.
    pub options: Vec<(i32, String, i32)>,
    /// What a new condition's field holds (`null` for lists and text).
    pub default: Value,
}

fn field(order: i32, name: &'static str, label: &'static str, kind: &'static str) -> FieldShape {
    FieldShape {
        order,
        name,
        label,
        kind,
        options: Vec::new(),
        default: match kind {
            "tag" | "rootFolder" => Value::Null,
            _ => Value::from(0),
        },
    }
}

/// The fields of a condition by its implementation; empty for Monitored
/// and unknown ones.
#[must_use]
pub fn fields_of(implementation: &str) -> Vec<FieldShape> {
    match implementation {
        "GenreSpecification" => vec![field(1, "value", "Genre(s)", "tag")],
        "NetworkSpecification" => vec![field(1, "value", "Network(s)", "tag")],
        "OriginalCountrySpecification" => vec![field(1, "value", "Country", "tag")],
        "OriginalLanguageSpecification" => {
            // Upstream's `OriginalLanguageFieldConverter`: ids from 0,
            // Unknown first, then by name; no order.
            let mut languages: Vec<Language> =
                Language::ALL.into_iter().filter(|l| l.id >= 0).collect();
            languages.sort_by(|a, b| (a.id > 0).cmp(&(b.id > 0)).then(a.name.cmp(b.name)));
            vec![FieldShape {
                options: languages
                    .iter()
                    .map(|language| (language.id, language.name.to_owned(), 0))
                    .collect(),
                ..field(1, "value", "Language", "select")
            }]
        }
        "QualityProfileSpecification" => {
            vec![field(1, "value", "Quality Profile", "qualityProfile")]
        }
        "RootFolderSpecification" => vec![field(1, "value", "Root Folder", "rootFolder")],
        "SeriesTypeSpecification" => vec![FieldShape {
            options: enum_options(&[(0, "Standard"), (1, "Daily"), (2, "Anime")]),
            ..field(1, "value", "Series Type", "select")
        }],
        "StatusSpecification" => vec![FieldShape {
            options: enum_options(&[
                (-1, "Deleted"),
                (0, "Continuing"),
                (1, "Ended"),
                (2, "Upcoming"),
            ]),
            ..field(1, "status", "Status", "select")
        }],
        "TagSpecification" => vec![field(1, "value", "Tag", "seriesTag")],
        "YearSpecification" => vec![
            field(1, "min", "Minimum Year", "number"),
            field(2, "max", "Maximum Year", "number"),
        ],
        _ => Vec::new(),
    }
}

/// Upstream's enum options without labels: ordered by value.
fn enum_options(members: &[(i32, &str)]) -> Vec<(i32, String, i32)> {
    members
        .iter()
        .map(|(value, name)| (*value, (*name).to_owned(), *value))
        .collect()
}

/// Upstream's `IEnumerable<string>` read from a field: an array's items as
/// text, a lone string as one item.
fn strings(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(text.clone()),
                Value::Null => None,
                other => Some(other.to_string()),
            })
            .collect(),
        Some(Value::String(text)) if !text.is_empty() => vec![text.clone()],
        _ => Vec::new(),
    }
}

/// Upstream's `int` converter: a number or numeric text, else 0.
fn int(value: Option<&Value>) -> i32 {
    match value {
        Some(Value::Number(number)) => number
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .unwrap_or_default(),
        Some(Value::String(text)) => text.trim().parse().unwrap_or_default(),
        _ => 0,
    }
}

/// A validation failure: the property and upstream's message.
pub type Failure = (&'static str, String);

impl StoredCondition {
    /// The condition read and checked by its validator. `Err` holds
    /// upstream's failures, or an unknown implementation's.
    fn test(&self) -> Result<Test, Vec<Failure>> {
        let value = self.fields.get("value");
        let not_empty = |items: Vec<String>| {
            if items.is_empty() {
                Err(vec![("Value", "'Value' must not be empty.".to_owned())])
            } else {
                Ok(items)
            }
        };
        let greater_than_zero = |id: i32| {
            if id > 0 {
                Ok(id)
            } else {
                Err(vec![(
                    "Value",
                    "'Value' must be greater than '0'.".to_owned(),
                )])
            }
        };
        Ok(match self.implementation.as_str() {
            "GenreSpecification" => Test::Genre(not_empty(strings(value))?),
            "MonitoredSpecification" => Test::Monitored,
            "NetworkSpecification" => Test::Network(not_empty(strings(value))?),
            "OriginalCountrySpecification" => {
                let countries = not_empty(strings(value))?;
                if countries.iter().any(|c| c.chars().count() != 3) {
                    return Err(vec![(
                        "Value",
                        "Country code must be 3 characters long".to_owned(),
                    )]);
                }
                Test::OriginalCountry(countries)
            }
            "OriginalLanguageSpecification" => {
                let id = int(value);
                if id < 0 {
                    return Err(vec![(
                        "Value",
                        "'Value' must be greater than or equal to '0'.".to_owned(),
                    )]);
                }
                Test::OriginalLanguage(id)
            }
            "QualityProfileSpecification" => Test::QualityProfile(greater_than_zero(int(value))?),
            "RootFolderSpecification" => {
                let path = value.and_then(Value::as_str).unwrap_or_default();
                if !crate::disk::is_valid_path(path) {
                    return Err(vec![("Value", format!("Invalid Path: '{path}'"))]);
                }
                Test::RootFolder(path.to_owned())
            }
            "SeriesTypeSpecification" => {
                let kind = int(value);
                if !(0..=2).contains(&kind) {
                    return Err(vec![(
                        "Value",
                        format!("'Value' has a range of values which does not include '{kind}'."),
                    )]);
                }
                Test::SeriesType(kind)
            }
            "StatusSpecification" => Test::Status(int(self.fields.get("status"))),
            "TagSpecification" => Test::Tag(greater_than_zero(int(value))?),
            "YearSpecification" => {
                let min = int(self.fields.get("min"));
                let max = int(self.fields.get("max"));
                let mut failures = Vec::new();
                if min == 0 {
                    failures.push(("Min", "'Min' must not be empty.".to_owned()));
                }
                if min <= 0 {
                    failures.push(("Min", "'Min' must be greater than '0'.".to_owned()));
                }
                if max == 0 {
                    failures.push(("Max", "'Max' must not be empty.".to_owned()));
                }
                if max < min {
                    failures.push((
                        "Max",
                        format!("'Max' must be greater than or equal to '{min}'."),
                    ));
                }
                if !failures.is_empty() {
                    return Err(failures);
                }
                Test::Year { min, max }
            }
            other => {
                return Err(vec![(
                    "Implementation",
                    format!("{other} is not a valid specification implementation"),
                )]);
            }
        })
    }

    /// Upstream's validator for this condition; the failures, if any.
    #[must_use]
    pub fn failures(&self) -> Vec<Failure> {
        self.test().err().unwrap_or_default()
    }

    /// The fields upstream keeps: those of the implementation, each as
    /// sent or its default.
    #[must_use]
    pub fn normalized(&self) -> Self {
        let fields = fields_of(&self.implementation)
            .into_iter()
            .map(|shape| {
                let sent = self.fields.get(shape.name);
                let value = match shape.kind {
                    "tag" => match sent {
                        None | Some(Value::Null) => Value::Null,
                        some => Value::from(strings(some)),
                    },
                    "rootFolder" => sent.cloned().unwrap_or(Value::Null),
                    _ => Value::from(int(sent)),
                };
                (shape.name.to_owned(), value)
            })
            .collect();
        Self {
            fields,
            ..self.clone()
        }
    }
}

/// What a series offers the conditions (upstream's `Series` fields).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeriesFacts {
    pub genres: Vec<String>,
    pub network: Option<String>,
    /// Alpha-3, upper case: TMDB's alpha-2 code mapped.
    pub original_country: Option<&'static str>,
    pub original_language: i32,
    pub quality_profile_id: i32,
    /// Upstream's `GetBestRootFolderPath`.
    pub root_folder: String,
    /// Upstream's `SeriesTypes` value.
    pub series_type: i32,
    /// Upstream's `SeriesStatusType` value.
    pub status: i32,
    pub tags: Vec<i32>,
    pub year: i32,
    pub monitored: bool,
}

impl SeriesFacts {
    #[must_use]
    pub fn of(view: &SeriesView) -> Self {
        Self {
            genres: view.genres.clone(),
            network: view.network.clone(),
            original_country: view.original_country.as_deref().and_then(countries::alpha3),
            original_language: original_language(view.original_language.as_deref()).id,
            quality_profile_id: view.quality_profile_id,
            root_folder: view.root_folder_path(),
            series_type: match view.series_type {
                SeriesType::Standard => 0,
                SeriesType::Daily => 1,
                SeriesType::Anime => 2,
            },
            status: match view.status {
                SeriesStatus::Deleted => -1,
                SeriesStatus::Continuing => 0,
                SeriesStatus::Ended => 1,
                SeriesStatus::Upcoming => 2,
            },
            tags: view.tags.clone(),
            year: view.year.unwrap_or_default(),
            monitored: view.monitored,
        }
    }
}

fn path_equals(a: &str, b: &str) -> bool {
    let trim = |path: &str| path.trim_end_matches('/').to_owned();
    trim(a) == trim(b)
}

impl Test {
    fn matches(&self, series: &SeriesFacts) -> bool {
        let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
        match self {
            Self::Genre(genres) => series
                .genres
                .iter()
                .any(|genre| genres.iter().any(|wanted| same(wanted, genre))),
            Self::Monitored => series.monitored,
            Self::Network(networks) => series
                .network
                .as_deref()
                .is_some_and(|network| networks.iter().any(|wanted| same(wanted, network))),
            Self::OriginalCountry(countries) => series
                .original_country
                .is_some_and(|country| countries.iter().any(|wanted| same(wanted, country))),
            Self::OriginalLanguage(id) => *id == series.original_language,
            Self::QualityProfile(id) => *id == series.quality_profile_id,
            Self::RootFolder(path) => path_equals(path, &series.root_folder),
            Self::SeriesType(kind) => *kind == series.series_type,
            Self::Status(status) => *status == series.status,
            Self::Tag(tag) => series.tags.contains(tag),
            Self::Year { min, max } => series.year >= *min && series.year <= *max,
        }
    }
}

/// A stored rule, read.
pub struct AutoTagRule {
    pub tags: Vec<i32>,
    pub remove_tags_automatically: bool,
    /// `(implementation, negate, required, test)`.
    conditions: Vec<(String, bool, bool, Test)>,
}

impl AutoTagRule {
    /// `None` when a stored condition no longer reads (never saved so).
    #[must_use]
    pub fn read(row: &AutoTagRow) -> Option<Self> {
        let stored: Vec<StoredCondition> =
            serde_json::from_value(row.specifications.clone()).ok()?;
        let conditions = stored
            .iter()
            .map(|condition| {
                condition.test().ok().map(|test| {
                    (
                        condition.implementation.clone(),
                        condition.negate,
                        condition.required,
                        test,
                    )
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            tags: row.tags.clone(),
            remove_tags_automatically: row.remove_tags_automatically,
            conditions,
        })
    }

    /// Upstream's `SpecificationMatchesGroup.DidMatch` for every kind of
    /// condition: within a kind, no required one fails and one matches.
    fn matches(&self, series: &SeriesFacts) -> bool {
        let kinds: BTreeSet<&str> = self
            .conditions
            .iter()
            .map(|(kind, ..)| kind.as_str())
            .collect();
        kinds.into_iter().all(|kind| {
            let results: Vec<(bool, bool)> = self
                .conditions
                .iter()
                .filter(|(other, ..)| other == kind)
                .map(|(_, negate, required, test)| (*required, test.matches(series) != *negate))
                .collect();
            !(results
                .iter()
                .any(|(required, matched)| *required && !matched)
                || results.iter().all(|(_, matched)| !matched))
        })
    }
}

/// Upstream's `GetTagChanges`: tags to add (a matching rule's, not on the
/// series yet) and to remove (a rule that doesn't match and removes its
/// tags automatically). A tag in both is added (upstream removes first).
#[must_use]
pub fn tag_changes(rules: &[AutoTagRule], series: &SeriesFacts) -> (Vec<i32>, Vec<i32>) {
    let mut add = BTreeSet::new();
    let mut remove = BTreeSet::new();
    for rule in rules {
        if rule.matches(series) {
            add.extend(rule.tags.iter().filter(|tag| !series.tags.contains(tag)));
        } else if rule.remove_tags_automatically {
            remove.extend(rule.tags.iter().copied());
        }
    }
    (add.into_iter().collect(), remove.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn condition(implementation: &str, fields: Value) -> StoredCondition {
        StoredCondition {
            name: "c".to_owned(),
            implementation: implementation.to_owned(),
            negate: false,
            required: false,
            fields: fields.as_object().cloned().unwrap_or_default(),
        }
    }

    fn rule(conditions: &[StoredCondition], tags: &[i32], remove: bool) -> AutoTagRule {
        AutoTagRule::read(&AutoTagRow {
            id: 1,
            name: "r".to_owned(),
            remove_tags_automatically: remove,
            tags: tags.to_vec(),
            specifications: serde_json::to_value(conditions).unwrap(),
        })
        .unwrap()
    }

    fn drama() -> SeriesFacts {
        SeriesFacts {
            genres: vec!["Drama".to_owned(), "Crime".to_owned()],
            network: Some("HBO".to_owned()),
            original_country: countries::alpha3("US"),
            original_language: 1,
            quality_profile_id: 4,
            root_folder: "/tv".to_owned(),
            series_type: 0,
            status: 1,
            tags: vec![7],
            year: 2008,
            monitored: true,
        }
    }

    #[test]
    fn conditions_match_as_upstreams() {
        let series = drama();
        let matches = |c: StoredCondition| rule(&[c], &[1], false).matches(&series);
        assert!(matches(condition(
            "GenreSpecification",
            json!({"value": ["drama"]})
        )));
        assert!(!matches(condition(
            "GenreSpecification",
            json!({"value": ["Comedy"]})
        )));
        assert!(matches(condition(
            "NetworkSpecification",
            json!({"value": ["hbo", "AMC"]})
        )));
        assert!(matches(condition(
            "OriginalCountrySpecification",
            json!({"value": ["usa"]})
        )));
        assert!(matches(condition(
            "OriginalLanguageSpecification",
            json!({"value": 1})
        )));
        assert!(matches(condition(
            "QualityProfileSpecification",
            json!({"value": 4})
        )));
        assert!(matches(condition(
            "RootFolderSpecification",
            json!({"value": "/tv/"})
        )));
        assert!(matches(condition(
            "SeriesTypeSpecification",
            json!({"value": 0})
        )));
        assert!(matches(condition(
            "StatusSpecification",
            json!({"status": 1})
        )));
        assert!(!matches(condition(
            "StatusSpecification",
            json!({"status": 0})
        )));
        assert!(matches(condition("TagSpecification", json!({"value": 7}))));
        assert!(matches(condition(
            "YearSpecification",
            json!({"min": 2000, "max": 2008})
        )));
        assert!(!matches(condition(
            "YearSpecification",
            json!({"min": 2009, "max": 2020})
        )));
        assert!(matches(condition("MonitoredSpecification", json!({}))));
        let mut negated = condition("MonitoredSpecification", json!({}));
        negated.negate = true;
        assert!(!matches(negated));
    }

    #[test]
    fn groups_need_one_match_and_every_required_one() {
        let series = drama();
        let comedy = condition("GenreSpecification", json!({"value": ["Comedy"]}));
        let crime = condition("GenreSpecification", json!({"value": ["Crime"]}));
        let amc = condition("NetworkSpecification", json!({"value": ["AMC"]}));
        // One of a kind is enough...
        assert!(rule(&[comedy.clone(), crime.clone()], &[1], false).matches(&series));
        // ...unless a required one fails...
        let mut required = comedy;
        required.required = true;
        assert!(!rule(&[required, crime.clone()], &[1], false).matches(&series));
        // ...and every kind must match.
        assert!(!rule(&[crime, amc], &[1], false).matches(&series));
    }

    #[test]
    fn changes_add_missing_tags_and_remove_when_asked() {
        let series = drama();
        let hit = condition("MonitoredSpecification", json!({}));
        let miss = condition("GenreSpecification", json!({"value": ["Comedy"]}));
        let rules = [
            rule(std::slice::from_ref(&hit), &[7, 8], false),
            rule(std::slice::from_ref(&miss), &[7, 9], true),
            rule(&[miss], &[10], false),
        ];
        // 7 is on already; 8 is added; 7 and 9 are removed by the
        // second rule, but the first's 7 isn't re-added as it is on.
        assert_eq!(tag_changes(&rules, &series), (vec![8], vec![7, 9]));
    }

    #[test]
    fn validators_say_what_upstreams_do() {
        let failures = |c: StoredCondition| c.failures();
        assert_eq!(
            failures(condition("GenreSpecification", json!({}))),
            vec![("Value", "'Value' must not be empty.".to_owned())]
        );
        assert_eq!(
            failures(condition(
                "OriginalCountrySpecification",
                json!({"value": ["US"]})
            )),
            vec![("Value", "Country code must be 3 characters long".to_owned())]
        );
        assert_eq!(
            failures(condition("TagSpecification", json!({"value": 0})))[0].1,
            "'Value' must be greater than '0'."
        );
        assert_eq!(
            failures(condition(
                "YearSpecification",
                json!({"min": 2010, "max": 2000})
            )),
            vec![(
                "Max",
                "'Max' must be greater than or equal to '2010'.".to_owned()
            )]
        );
        assert_eq!(
            failures(condition("RootFolderSpecification", json!({"value": "tv"})))[0].1,
            "Invalid Path: 'tv'"
        );
        assert_eq!(
            failures(condition("Nope", json!({})))[0].0,
            "Implementation"
        );
        assert!(failures(condition("StatusSpecification", json!({"status": 2}))).is_empty());
    }

    #[test]
    fn normalized_keeps_the_implementations_fields() {
        let sent = condition(
            "GenreSpecification",
            json!({"value": ["Drama", 3], "extra": true}),
        );
        assert_eq!(
            Value::Object(sent.normalized().fields),
            json!({"value": ["Drama", "3"]})
        );
        let year = condition("YearSpecification", json!({"min": "1990"}));
        assert_eq!(
            Value::Object(year.normalized().fields),
            json!({"min": 1990, "max": 0})
        );
    }
}

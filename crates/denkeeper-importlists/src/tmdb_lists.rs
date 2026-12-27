//! Radarr's TMDb lists (D165): TMDb Popular, TMDb List, TMDb Company,
//! TMDb Keyword and TMDb Person. Each one's settings, validator, the
//! TMDB requests it makes ([`TmdbPlan`]) and how it reads TMDB's
//! answers. The requests go out through the server's TMDB client, with
//! the owner's key, as Radarr's go out with its own.

use chrono::{Months, NaiveDate};
use denkeeper_provider::{FieldDefinition, FieldType, SelectOption, SettingsFailure, ValueKind};
use serde_json::{Map, Value, json};

use crate::MovieListItem;

/// Which TMDb list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TmdbKind {
    Popular,
    List,
    Company,
    Keyword,
    Person,
}

/// How many pages a plan reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TmdbPaging {
    /// Pages 1 to n (TMDb Popular reads 3).
    Pages(u32),
    /// Every page the first answer's `total_pages` names.
    AllPages,
    /// One request, no `page`.
    Single,
}

/// The TMDB requests a TMDb list makes: one path (under TMDB's `/3`)
/// and its query, read page by page as [`TmdbPaging`] says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmdbPlan {
    pub path: String,
    pub query: Vec<(&'static str, String)>,
    pub paging: TmdbPaging,
    kind: TmdbKind,
    /// TMDb Person's credit choices: cast, then the crew departments.
    cast: bool,
    departments: Vec<&'static str>,
}

/// TMDB's own page limit: no list reads past it.
pub const TMDB_MAX_PAGES: u32 = 500;

/// Radarr's `TMDbPopularListType`: (value, name).
const POPULAR_TYPES: [(i32, &str); 4] =
    [(1, "Theaters"), (2, "Popular"), (3, "Top"), (4, "Upcoming")];

/// Radarr's `TMDbLanguageCodes`: the code, by value, and its hint.
const LANGUAGES: [(&str, &str); 41] = [
    ("da", "Danish"),
    ("nl", "Dutch"),
    ("en", "English"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("de", "German"),
    ("el", "Greek"),
    ("hu", "Hungarian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("no", "Norwegian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("es", "Spanish"),
    ("sv", "Swedish"),
    ("tr", "Turkish"),
    ("vi", "Vietnamese"),
    ("zh", "Chinese"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("hi", "Hindi"),
    ("bn", "Bengali"),
    ("ro", "Romanian"),
    ("mk", "Macedonian"),
    ("sl", "Slovenian"),
    ("ml", "Malayalam"),
    ("kn", "Kannada"),
    ("sq", "Albanian"),
    ("af", "Afrikaans"),
    ("mr", "Marathi"),
    ("tl", "Tagalog"),
    ("ur", "Urdu"),
    ("rm", "Raeto-Romance"),
    ("mn", "Mongolian"),
    ("ka", "Georgian"),
    ("ga", "Irish"),
    ("nb", "Norwegian Bokmål"),
    ("nn", "Norwegian Nynorsk"),
    ("mo", "Moldovan"),
];

/// TMDb Person's crew checkboxes and the TMDB departments they take.
const CREW: [(&str, &str); 4] = [
    ("personCastDirector", "Directing"),
    ("personCastProducer", "Production"),
    ("personCastSound", "Sound"),
    ("personCastWriting", "Writing"),
];

fn id_field(name: &'static str, label: &str, help: &str) -> FieldDefinition {
    FieldDefinition::new(name, label, FieldType::Textbox, ValueKind::Text, json!(""))
        .with_help_text(help)
}

pub(crate) fn popular_fields() -> Vec<FieldDefinition> {
    let text = |name, label, default: Value, help| {
        FieldDefinition::new(name, label, FieldType::Textbox, ValueKind::Text, default)
            .with_help_text(help)
    };
    vec![
        FieldDefinition::new(
            "tMDbListType",
            "List Type",
            FieldType::Select,
            ValueKind::Integer,
            json!(2),
        )
        .with_help_text("Type of list your seeking to import from")
        .with_select_options(
            POPULAR_TYPES
                .iter()
                .map(|(value, name)| SelectOption::new(*value, name))
                .collect(),
        ),
        text(
            "filterCriteria.minVoteAverage",
            "Minimum Vote Average",
            json!("5"),
            "Filter movies by votes (0.0-10.0)",
        ),
        text(
            "filterCriteria.minVotes",
            "Minimum Number of Votes",
            json!("1"),
            "Filter movies by number of votes",
        ),
        text(
            "filterCriteria.certification",
            "Certification",
            Value::Null,
            "Filter movies by a single certification (NR,G,PG,PG-13,R,NC-17)",
        ),
        text(
            "filterCriteria.includeGenreIds",
            "Include Genre Ids",
            json!(""),
            "Filter movies by TMDb Genre Ids (Comma Separated)",
        ),
        text(
            "filterCriteria.excludeGenreIds",
            "Exclude Genre Ids",
            json!(""),
            "Filter movies by TMDb Genre Ids (Comma Separated)",
        ),
        text(
            "filterCriteria.includeCompanyIds",
            "Include Company Ids",
            json!(""),
            "Filter movies by TMDb Company Ids (Comma Separated)",
        ),
        text(
            "filterCriteria.excludeCompanyIds",
            "Exclude Company Ids",
            json!(""),
            "Filter movies by TMDb Company Ids (Comma Separated)",
        ),
        FieldDefinition::new(
            "filterCriteria.languageCode",
            "Original Language",
            FieldType::Select,
            ValueKind::OptionalInteger,
            Value::Null,
        )
        .with_help_text("Filter by Language")
        .with_select_options(
            LANGUAGES
                .iter()
                .zip(0..)
                .map(|((code, language), value)| SelectOption {
                    hint: Some((*language).to_owned()),
                    // Upstream orders by the attribute's source line.
                    ..SelectOption::labelled(value, code, 7 + 2 * value)
                })
                .collect(),
        ),
    ]
}

pub(crate) fn list_fields() -> Vec<FieldDefinition> {
    vec![id_field("listId", "ListId", "TMDb Id of List to Follow")]
}

pub(crate) fn company_fields() -> Vec<FieldDefinition> {
    vec![id_field(
        "companyId",
        "Company Id",
        "TMDb Id of Company to Follow",
    )]
}

pub(crate) fn keyword_fields() -> Vec<FieldDefinition> {
    vec![id_field(
        "keywordId",
        "Keyword Id",
        "TMDb Id of keyword to Follow",
    )]
}

pub(crate) fn person_fields() -> Vec<FieldDefinition> {
    let check = |name, label, help| {
        FieldDefinition::new(
            name,
            label,
            FieldType::Checkbox,
            ValueKind::Bool,
            json!(false),
        )
        .with_help_text(help)
    };
    vec![
        id_field("personId", "PersonId", "TMDb Id of Person to Follow"),
        check(
            "personCast",
            "Person Cast",
            "Select if you want to include Cast credits",
        ),
        check(
            "personCastDirector",
            "Person Director Credits",
            "Select if you want to include Director credits",
        ),
        check(
            "personCastProducer",
            "Person Producer Credits",
            "Select if you want to include Producer credits",
        ),
        check(
            "personCastSound",
            "Person Sound Credits",
            "Select if you want to include Sound credits",
        ),
        check(
            "personCastWriting",
            "Person Writing Credits",
            "Select if you want to include Writing credits",
        ),
    ]
}

/// A setting as text, `None` when absent or not a string (C#'s null).
fn text<'a>(settings: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    settings.get(name).and_then(Value::as_str)
}

fn flag(settings: &Map<String, Value>, name: &str) -> bool {
    settings.get(name).and_then(Value::as_bool).unwrap_or(false)
}

/// `^[1-9][0-9]*$`.
fn positive_id(value: &str) -> bool {
    value.starts_with(|first: char| ('1'..='9').contains(&first))
        && value.chars().all(|digit| digit.is_ascii_digit())
}

/// `^\d+([,|]\d+)*$`.
fn id_list(value: &str) -> bool {
    value
        .split([',', '|'])
        .all(|part| !part.is_empty() && part.chars().all(|digit| digit.is_ascii_digit()))
}

/// `^(?!0\d)\d*(\.\d{1})?$`: 0 to 10 in steps of a tenth, as Radarr
/// reads it (any whole number passes the pattern).
fn vote_average(value: &str) -> bool {
    let (whole, tenth) = match value.split_once('.') {
        Some((whole, tenth)) => (whole, Some(tenth)),
        None => (value, None),
    };
    let whole_ok = whole.chars().all(|digit| digit.is_ascii_digit())
        && !(whole.len() > 1 && whole.starts_with('0'));
    let tenth_ok =
        tenth.is_none_or(|tenth| tenth.len() == 1 && tenth.chars().all(|d| d.is_ascii_digit()));
    whole_ok && tenth_ok
}

/// `^\bNR\b|\bG\b|\bPG\b|\bPG\-13\b|\bR\b|\bNC\-17\b$`, case ignored:
/// the anchors bind only the first and last alternatives, so a value
/// passes when it starts with `NR`, ends with `NC-17`, or holds one of
/// the others as a word.
fn certification(value: &str) -> bool {
    let upper = value.to_ascii_uppercase();
    let word = |token: &str| {
        upper.match_indices(token).any(|(at, _)| {
            let before = upper[..at].chars().next_back();
            let after = upper[at + token.len()..].chars().next();
            let edge = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
            edge(before) && edge(after)
        })
    };
    let edge = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
    (upper.starts_with("NR") && edge(upper[2..].chars().next()))
        || (upper.ends_with("NC-17") && edge(upper[..upper.len() - 5].chars().next_back()))
        || ["G", "PG", "PG-13", "R"].iter().any(|token| word(token))
}

fn format_failure(property: &str, label: &str, value: &str) -> SettingsFailure {
    SettingsFailure::new(
        property,
        format!("'{label}' is not in the correct format."),
        json!(value),
        "RegularExpressionValidator",
    )
}

/// An id setting's `Matches(^[1-9][0-9]*$)`; null passes, as in
/// FluentValidation.
fn id_failures(
    settings: &Map<String, Value>,
    name: &str,
    property: &str,
    label: &str,
) -> Vec<SettingsFailure> {
    match text(settings, name) {
        Some(value) if !positive_id(value) => vec![format_failure(property, label, value)],
        _ => Vec::new(),
    }
}

/// `TMDbPopularSettingsValidator` with `TMDbFilterSettingsValidator`.
pub(crate) fn validate_popular(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    type Check = fn(&str) -> bool;
    let rules: [(&str, &str, Check, &str); 7] = [
        (
            "minVoteAverage",
            "MinVoteAverage",
            vote_average,
            "Minimum vote average must be between 0 and 10",
        ),
        (
            "minVotes",
            "MinVotes",
            positive_id,
            "Minimum votes must be greater than 0",
        ),
        (
            "certification",
            "Certification",
            certification,
            "Not a valid certification",
        ),
        (
            "includeGenreIds",
            "IncludeGenreIds",
            id_list,
            "Genre Ids must be comma (,) or pipe (|) separated number ids",
        ),
        (
            "excludeGenreIds",
            "ExcludeGenreIds",
            id_list,
            "Genre Ids must be comma (,) or pipe (|) separated number ids",
        ),
        (
            "includeCompanyIds",
            "IncludeCompanyIds",
            id_list,
            "Company Ids must be comma (,) or pipe (|) separated number ids",
        ),
        (
            "excludeCompanyIds",
            "ExcludeCompanyIds",
            id_list,
            "Company Ids must be comma (,) or pipe (|) separated number ids",
        ),
    ];
    rules
        .iter()
        .filter_map(|(name, property, check, message)| {
            let value = text(settings, &format!("filterCriteria.{name}"))?;
            (!value.trim().is_empty() && !check(value)).then(|| {
                SettingsFailure::new(
                    &format!("FilterCriteria.{property}"),
                    (*message).to_owned(),
                    json!(value),
                    "RegularExpressionValidator",
                )
            })
        })
        .collect()
}

/// `TMDbListSettingsValidator`: the pattern, and not empty.
pub(crate) fn validate_list(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let mut failures = id_failures(settings, "listId", "ListId", "List Id");
    if text(settings, "listId").is_none_or(|value| value.trim().is_empty()) {
        failures.push(SettingsFailure::new(
            "ListId",
            "'List Id' must not be empty.".to_owned(),
            settings.get("listId").cloned().unwrap_or(Value::Null),
            "NotEmptyValidator",
        ));
    }
    failures
}

pub(crate) fn validate_company(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    id_failures(settings, "companyId", "CompanyId", "Company Id")
}

pub(crate) fn validate_keyword(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    id_failures(settings, "keywordId", "KeywordId", "Keyword Id")
}

/// `TMDbPersonSettingsValidator`: the id, and one credit type at least
/// (each box then fails, as upstream's five rules do).
pub(crate) fn validate_person(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let mut failures = id_failures(settings, "personId", "PersonId", "Person Id");
    let boxes = [
        ("personCast", "PersonCast"),
        ("personCastDirector", "PersonCastDirector"),
        ("personCastProducer", "PersonCastProducer"),
        ("personCastSound", "PersonCastSound"),
        ("personCastWriting", "PersonCastWriting"),
    ];
    if !boxes.iter().any(|(name, _)| flag(settings, name)) {
        failures.extend(boxes.iter().map(|(_, property)| {
            SettingsFailure::new(
                property,
                "Must Select One Credit Type Option".to_owned(),
                json!(false),
                "EqualValidator",
            )
        }));
    }
    failures
}

/// Builds the plan for `kind` with `settings`; `today` is UTC's, for TMDb
/// Popular's In Theaters and Upcoming.
pub(crate) fn plan(kind: TmdbKind, settings: &Map<String, Value>, today: NaiveDate) -> TmdbPlan {
    let id = |name| text(settings, name).unwrap_or_default().trim().to_owned();
    let discover = |key: &'static str, value: String| TmdbPlan {
        path: "/discover/movie".to_owned(),
        query: vec![(key, value)],
        paging: TmdbPaging::AllPages,
        kind,
        cast: false,
        departments: Vec::new(),
    };
    match kind {
        TmdbKind::Company => discover("with_companies", id("companyId")),
        TmdbKind::Keyword => discover("with_keywords", id("keywordId")),
        TmdbKind::List => TmdbPlan {
            path: format!("/list/{}", id("listId")),
            query: Vec::new(),
            paging: TmdbPaging::AllPages,
            kind,
            cast: false,
            departments: Vec::new(),
        },
        TmdbKind::Person => TmdbPlan {
            path: format!("/person/{}/movie_credits", id("personId")),
            query: Vec::new(),
            paging: TmdbPaging::Single,
            kind,
            cast: flag(settings, "personCast"),
            departments: CREW
                .iter()
                .filter(|(name, _)| flag(settings, name))
                .map(|(_, department)| *department)
                .collect(),
        },
        TmdbKind::Popular => popular_plan(settings, today),
    }
}

/// `TMDbPopularRequestGenerator`: TMDB's discover with the list type's
/// dates or order and the filters, three pages.
fn popular_plan(settings: &Map<String, Value>, today: NaiveDate) -> TmdbPlan {
    let day = |date: Option<NaiveDate>| date.unwrap_or(today).format("%Y-%m-%d").to_string();
    let now = day(Some(today));
    let mut query: Vec<(&'static str, String)> = Vec::new();
    match settings.get("tMDbListType").and_then(Value::as_i64) {
        Some(1) => {
            query.push((
                "primary_release_date.gte",
                day(today.checked_sub_months(Months::new(3))),
            ));
            query.push(("primary_release_date.lte", now));
        }
        Some(2) => query.push(("sort_by", "popularity.desc".to_owned())),
        Some(3) => query.push(("sort_by", "vote_average.desc".to_owned())),
        Some(4) => {
            query.push(("primary_release_date.gte", now));
            query.push((
                "primary_release_date.lte",
                day(today.checked_add_months(Months::new(3))),
            ));
        }
        _ => {}
    }
    let filter = |name: &str| {
        text(settings, &format!("filterCriteria.{name}"))
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    };
    if let Some(certification) = filter("certification") {
        query.push(("certification", certification));
        query.push(("certification_country", "US".to_owned()));
    }
    for (name, key) in [
        ("minVotes", "vote_count.gte"),
        ("minVoteAverage", "vote_average.gte"),
        ("includeGenreIds", "with_genres"),
        ("excludeGenreIds", "without_genres"),
        ("includeCompanyIds", "with_companies"),
        ("excludeCompanyIds", "without_companies"),
    ] {
        if let Some(value) = filter(name) {
            query.push((key, value));
        }
    }
    let language = settings
        .get("filterCriteria.languageCode")
        .and_then(Value::as_i64)
        .and_then(|value| usize::try_from(value).ok())
        .and_then(|index| LANGUAGES.get(index));
    if let Some((code, _)) = language {
        query.push(("with_original_language", (*code).to_owned()));
    }
    TmdbPlan {
        path: "/discover/movie".to_owned(),
        query,
        paging: TmdbPaging::Pages(3),
        kind: TmdbKind::Popular,
        cast: false,
        departments: Vec::new(),
    }
}

impl TmdbPlan {
    /// The pages an answer says there are (`total_pages`; 1 without),
    /// no more than TMDB serves.
    #[must_use]
    pub fn total_pages(page: &Value) -> u32 {
        page["total_pages"]
            .as_u64()
            .and_then(|pages| u32::try_from(pages).ok())
            .unwrap_or(1)
            .min(TMDB_MAX_PAGES)
    }

    /// Radarr's `TestConnection` over the plan's first page: TMDB's
    /// answer or why there is none.
    #[must_use]
    pub fn test_failures(&self, first: Result<Value, String>) -> Vec<SettingsFailure> {
        match first {
            Ok(page) if self.parse(&page).is_empty() => vec![
                SettingsFailure::new(
                    "",
                    "No results were returned from your import list, please check your settings and the log for details."
                        .to_owned(),
                    Value::Null,
                    "",
                )
                .warning(),
            ],
            Ok(_) => Vec::new(),
            Err(error) => vec![SettingsFailure::new(
                "",
                format!(
                    "Unable to connect to import list: {error}. Check the log surrounding this error for details."
                ),
                Value::Null,
                "",
            )],
        }
    }

    /// The movies in one of TMDB's answers, as the list's parser reads
    /// them: `TMDbParser` (Popular), with movies without a release date
    /// left out (Company, Keyword), and only movies (List; TMDB's `/3`
    /// list gives `items`, `/4`'s `results`); TMDb Person's credits as
    /// bare TMDB ids.
    #[must_use]
    pub fn parse(&self, page: &Value) -> Vec<MovieListItem> {
        let dated = |movie: &&Value| {
            movie["release_date"]
                .as_str()
                .is_some_and(|date| !date.trim().is_empty())
        };
        let entries = |key: &str| page[key].as_array().into_iter().flatten();
        match self.kind {
            TmdbKind::Popular => entries("results").filter_map(list_movie).collect(),
            TmdbKind::Company | TmdbKind::Keyword => entries("results")
                .filter(dated)
                .filter_map(list_movie)
                .collect(),
            TmdbKind::List => entries("items")
                .chain(entries("results"))
                .filter(|movie| movie["media_type"] == "movie")
                .filter(dated)
                .filter_map(list_movie)
                .collect(),
            TmdbKind::Person => {
                let bare = |movie: &Value| {
                    let id = i32::try_from(movie["id"].as_i64()?).ok()?;
                    Some(MovieListItem {
                        tmdb_id: id,
                        ..MovieListItem::default()
                    })
                };
                let cast = entries("cast")
                    .filter(|_| self.cast)
                    .filter(dated)
                    .filter_map(bare);
                let crew = entries("crew")
                    .filter(|movie| {
                        movie["department"]
                            .as_str()
                            .is_some_and(|department| self.departments.contains(&department))
                    })
                    .filter(dated)
                    .filter_map(bare);
                cast.chain(crew).collect()
            }
        }
    }
}

/// `TMDbParser.MapListMovie`: id, title and the release date's year.
fn list_movie(movie: &Value) -> Option<MovieListItem> {
    let tmdb_id = i32::try_from(movie["id"].as_i64()?).ok()?;
    let year = movie["release_date"]
        .as_str()
        .and_then(|date| NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").ok())
        .map_or(0, |date| chrono::Datelike::year(&date));
    Some(MovieListItem {
        title: movie["title"].as_str().unwrap_or_default().to_owned(),
        tmdb_id,
        imdb_id: None,
        year,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()
    }

    #[test]
    fn popular_asks_tmdbs_discover_with_its_filters() {
        let plan = plan(
            TmdbKind::Popular,
            &settings(json!({
                "tMDbListType": 4,
                "filterCriteria.minVoteAverage": "5",
                "filterCriteria.minVotes": "1",
                "filterCriteria.certification": "PG-13",
                "filterCriteria.includeGenreIds": "28|12",
                "filterCriteria.excludeGenreIds": "",
                "filterCriteria.languageCode": 2
            })),
            day(),
        );
        assert_eq!(plan.path, "/discover/movie");
        assert_eq!(plan.paging, TmdbPaging::Pages(3));
        let query: Vec<(&str, &str)> = plan
            .query
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        assert_eq!(
            query,
            [
                ("primary_release_date.gte", "2026-11-30"),
                ("primary_release_date.lte", "2027-02-28"),
                ("certification", "PG-13"),
                ("certification_country", "US"),
                ("vote_count.gte", "1"),
                ("vote_average.gte", "5"),
                ("with_genres", "28|12"),
                ("with_original_language", "en"),
            ]
        );
    }

    #[test]
    fn the_validators_are_radarrs() {
        assert!(
            validate_popular(&settings(json!({"filterCriteria.minVoteAverage": "7.5"}))).is_empty(),
            "a decimal vote average passes Radarr's validator"
        );
        let failures = validate_popular(&settings(json!({
            "filterCriteria.minVoteAverage": "7.55",
            "filterCriteria.minVotes": "0",
            "filterCriteria.certification": "X",
            "filterCriteria.includeGenreIds": "28,,12"
        })));
        let properties: Vec<&str> = failures.iter().map(|f| f.property_name.as_str()).collect();
        assert_eq!(
            properties,
            [
                "FilterCriteria.MinVoteAverage",
                "FilterCriteria.MinVotes",
                "FilterCriteria.Certification",
                "FilterCriteria.IncludeGenreIds"
            ]
        );
        assert!(certification("pg-13"), "a certification ignores case");
        assert!(certification("NR"), "NR is a certification");
        assert!(!certification("PG13"), "a certification needs its dash");
        assert_eq!(validate_list(&settings(json!({"listId": ""}))).len(), 2);
        assert!(
            validate_list(&settings(json!({"listId": "8136"}))).is_empty(),
            "a numeric list id passes the validator"
        );
        assert_eq!(
            validate_company(&settings(json!({"companyId": "0"}))).len(),
            1
        );
        assert!(
            validate_keyword(&settings(json!({"keywordId": null}))).is_empty(),
            "a keyword list without a keyword passes, as Radarr's does"
        );
        assert_eq!(
            validate_person(&settings(json!({"personId": "287"}))).len(),
            5
        );
        assert!(
            validate_person(&settings(
                json!({"personId": "287", "personCastWriting": true})
            ))
            .is_empty(),
            "a person list with one credit kind passes the validator"
        );
    }

    #[test]
    fn answers_are_read_as_each_list_reads_them() {
        let page = json!({
            "total_pages": 900,
            "results": [
                {"id": 603, "title": "The Matrix", "release_date": "1999-03-30"},
                {"id": 604, "title": "Undated", "release_date": ""}
            ]
        });
        assert_eq!(TmdbPlan::total_pages(&page), TMDB_MAX_PAGES);
        let popular = plan(TmdbKind::Popular, &Map::new(), day());
        assert_eq!(popular.parse(&page).len(), 2);
        let company = plan(
            TmdbKind::Company,
            &settings(json!({"companyId": "3"})),
            day(),
        );
        assert_eq!(company.path, "/discover/movie");
        assert_eq!(
            company.parse(&page),
            [MovieListItem {
                title: "The Matrix".to_owned(),
                tmdb_id: 603,
                imdb_id: None,
                year: 1999
            }]
        );
        let list = plan(TmdbKind::List, &settings(json!({"listId": "8136"})), day());
        assert_eq!(list.path, "/list/8136");
        let items = json!({"items": [
            {"id": 603, "media_type": "movie", "title": "The Matrix", "release_date": "1999-03-30"},
            {"id": 1399, "media_type": "tv", "name": "A Show", "first_air_date": "2011-04-17"}
        ]});
        assert_eq!(list.parse(&items).len(), 1);
        let person = plan(
            TmdbKind::Person,
            &settings(json!({"personId": "287", "personCastDirector": true})),
            day(),
        );
        assert_eq!(person.path, "/person/287/movie_credits");
        let credits = json!({
            "cast": [{"id": 1, "release_date": "2001-01-01"}],
            "crew": [
                {"id": 2, "release_date": "2002-01-01", "department": "Directing"},
                {"id": 3, "release_date": "2003-01-01", "department": "Sound"}
            ]
        });
        let ids: Vec<i32> = person.parse(&credits).iter().map(|m| m.tmdb_id).collect();
        assert_eq!(ids, [2]);
    }
}

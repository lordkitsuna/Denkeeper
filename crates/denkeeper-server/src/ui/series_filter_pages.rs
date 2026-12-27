//! `/series/filters`: the series index's custom filters (upstream's
//! `CustomFiltersModal` and `FilterBuilderModalContent` with `useSeries.ts`'
//! `FILTER_BUILDER`; D110), kept through `/api/v5/customfilter`; and
//! `/movies/filters`, the Movies list's (Radarr's `movieIndex` builder,
//! through `/api/v3/customfilter`; D189).
//!
//! A filter is rows of field, type and value. Values are typed as text:
//! lists comma-separated, sizes with upstream's units (`10G`), dates as
//! `2024-05-01` or `7 days`, profiles and tags by name.

use std::collections::HashMap;

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_api::MAX_FILTER_ROWS;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::form::posted;
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_custom_filter::{self, SERIES_TYPE};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Upstream's `filterBuilderTypes`: which filter types a field offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuilderType {
    Exact,
    Text,
    Number,
    Date,
    Array,
}

impl BuilderType {
    /// Upstream's `possibleFilterTypes`.
    fn types(self) -> &'static [&'static str] {
        match self {
            Self::Exact => &["equal", "notEqual"],
            Self::Text => &[
                "contains",
                "notContains",
                "equal",
                "notEqual",
                "startsWith",
                "notStartsWith",
                "endsWith",
                "notEndsWith",
            ],
            Self::Number => &[
                "equal",
                "greaterThan",
                "greaterThanOrEqual",
                "lessThan",
                "lessThanOrEqual",
                "notEqual",
            ],
            Self::Date => &[
                "lessThan",
                "greaterThan",
                "inLast",
                "notInLast",
                "inNext",
                "notInNext",
            ],
            Self::Array => &["contains", "notContains"],
        }
    }
}

/// How a field's values are typed and stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    Text,
    Bool,
    Integer,
    /// A number with decimals (IMDb's ratings).
    Decimal,
    /// Upstream's `BYTES`: a number with an optional `k`/`m`/`g`/`t` unit.
    Bytes,
    QualityProfile,
    Tag,
}

struct BuilderField {
    key: &'static str,
    label: &'static str,
    builder: BuilderType,
    value: ValueKind,
}

const fn builder_field(
    key: &'static str,
    label: &'static str,
    builder: BuilderType,
    value: ValueKind,
) -> BuilderField {
    BuilderField {
        key,
        label,
        builder,
        value,
    }
}

/// Upstream's `FILTER_BUILDER`, without the fields the series resource
/// leaves empty here (`releaseTypes`, `episodeFileQualities`,
/// `originalLanguage`).
const FIELDS: [BuilderField; 26] = {
    use BuilderType::{Array, Date, Exact, Number, Text};
    use ValueKind as V;
    [
        builder_field("monitored", "Monitored", Exact, V::Bool),
        builder_field("status", "Status", Exact, V::Text),
        builder_field("seriesType", "Type", Exact, V::Text),
        builder_field("title", "Title", Text, V::Text),
        builder_field("network", "Network", Array, V::Text),
        builder_field(
            "qualityProfileId",
            "Quality Profile",
            Exact,
            V::QualityProfile,
        ),
        builder_field("nextAiring", "Next Airing", Date, V::Text),
        builder_field("previousAiring", "Previous Airing", Date, V::Text),
        builder_field("added", "Added", Date, V::Text),
        builder_field("seasonCount", "Seasons", Number, V::Integer),
        builder_field("episodeProgress", "Episodes (%)", Number, V::Integer),
        builder_field("path", "Path", Text, V::Text),
        builder_field("rootFolderPath", "Root Folder", Exact, V::Text),
        builder_field("sizeOnDisk", "Size on Disk", Number, V::Bytes),
        builder_field(
            "averageSizePerEpisode",
            "Average Episode Size",
            Number,
            V::Bytes,
        ),
        builder_field("genres", "Genres", Array, V::Text),
        builder_field("releaseGroups", "Release Groups", Array, V::Text),
        builder_field("ratings", "Rating (×10)", Number, V::Integer),
        builder_field("ratingVotes", "Rating Votes", Number, V::Integer),
        builder_field("certification", "Certification", Exact, V::Text),
        builder_field("tags", "Tags", Array, V::Tag),
        builder_field("useSceneNumbering", "Scene Numbering", Exact, V::Bool),
        builder_field("hasMissingSeason", "Has Missing Season", Exact, V::Bool),
        builder_field(
            "seasonsMonitoredStatus",
            "Seasons Monitored",
            Exact,
            V::Text,
        ),
        builder_field(
            "episodesMonitoredStatus",
            "Episodes Monitored",
            Exact,
            V::Text,
        ),
        builder_field("year", "Year", Number, V::Integer),
    ]
};

/// Radarr's `movieIndex` `filterBuilderProps`, without
/// `movieFileQualities` (the movie resource's statistics leave it out
/// here) and `popularity`.
const MOVIE_FIELDS: [BuilderField; 33] = {
    use BuilderType::{Array, Date, Exact, Number, Text};
    use ValueKind as V;
    [
        builder_field("monitored", "Monitored", Exact, V::Bool),
        builder_field("isAvailable", "Considered Available", Exact, V::Bool),
        builder_field(
            "minimumAvailability",
            "Minimum Availability",
            Exact,
            V::Text,
        ),
        builder_field("title", "Title", Text, V::Text),
        builder_field("originalTitle", "Original Title", Text, V::Text),
        builder_field("originalLanguage", "Original Language", Exact, V::Text),
        builder_field("releaseGroups", "Release Groups", Array, V::Text),
        builder_field("status", "Release Status", Exact, V::Text),
        builder_field("studio", "Studio", Exact, V::Text),
        builder_field("collection", "Collection", Text, V::Text),
        builder_field(
            "qualityProfileId",
            "Quality Profile",
            Exact,
            V::QualityProfile,
        ),
        builder_field("added", "Added", Date, V::Text),
        builder_field("year", "Year", Number, V::Integer),
        builder_field("inCinemas", "In Cinemas", Date, V::Text),
        builder_field("physicalRelease", "Physical Release", Date, V::Text),
        builder_field("digitalRelease", "Digital Release", Date, V::Text),
        builder_field("releaseDate", "Release Date", Date, V::Text),
        builder_field("runtime", "Runtime", Number, V::Integer),
        builder_field("path", "Path", Text, V::Text),
        builder_field("rootFolderPath", "Root Folder", Exact, V::Text),
        builder_field("sizeOnDisk", "Size on Disk", Number, V::Bytes),
        builder_field("hasFile", "Has File", Exact, V::Bool),
        builder_field(
            "qualityCutoffNotMet",
            "Quality Cutoff Not Met",
            Exact,
            V::Bool,
        ),
        builder_field("genres", "Genres", Array, V::Text),
        builder_field("keywords", "Keywords", Array, V::Text),
        builder_field("certification", "Certification", Exact, V::Text),
        builder_field("tmdbRating", "TMDb Rating (×10)", Number, V::Integer),
        builder_field("tmdbVotes", "TMDb Votes", Number, V::Integer),
        builder_field("imdbRating", "IMDb Rating", Number, V::Decimal),
        builder_field("imdbVotes", "IMDb Votes", Number, V::Integer),
        builder_field(
            "rottenTomatoesRating",
            "Rotten Tomatoes Rating",
            Number,
            V::Integer,
        ),
        builder_field("traktRating", "Trakt Rating (×10)", Number, V::Integer),
        builder_field("tags", "Tags", Array, V::Tag),
    ]
};

/// Which list a builder serves (D189).
pub(crate) struct Scope {
    /// The custom filter `type` it keeps.
    kind: &'static str,
    /// The list, under the URL base.
    index: &'static str,
    /// The custom filter API.
    api: &'static str,
    /// The list's name, capitalised.
    noun: &'static str,
    fields: &'static [BuilderField],
    /// What the fields' values look like (HTML).
    field_help: &'static str,
    movies: bool,
}

const SERIES_SCOPE: Scope = Scope {
    kind: SERIES_TYPE,
    index: "/series",
    api: "/api/v5/customfilter",
    noun: "Series",
    fields: &FIELDS,
    field_help: "Yes/no fields: <code>true</code> or <code>false</code>. Sizes: <code>500M</code>, <code>10G</code>, <code>1T</code>. Dates: <code>2024-05-01</code> for before and after, <code>7 days</code> (or hours, weeks, months) for in the last and in the next. Status: <code>continuing</code>, <code>ended</code>, <code>upcoming</code>. Type: <code>standard</code>, <code>daily</code>, <code>anime</code>. Seasons and episodes monitored: <code>all</code>, <code>partial</code>, <code>none</code>. Episodes (%) is the share of episodes with a file.",
    movies: false,
};

const MOVIE_SCOPE: Scope = Scope {
    kind: series_custom_filter::MOVIE_TYPE,
    index: "/movies",
    api: "/api/v3/customfilter",
    noun: "Movies",
    fields: &MOVIE_FIELDS,
    field_help: "Yes/no fields: <code>true</code> or <code>false</code>. Sizes: <code>500M</code>, <code>10G</code>, <code>1T</code>. Dates: <code>2024-05-01</code> for before and after, <code>7 days</code> (or hours, weeks, months) for in the last and in the next. Release status: <code>tba</code>, <code>announced</code>, <code>inCinemas</code>, <code>released</code>, <code>deleted</code>. Minimum availability: <code>announced</code>, <code>inCinemas</code>, <code>released</code>. Ratings: TMDb and Trakt out of 100, IMDb out of 10 (<code>7.5</code>), Rotten Tomatoes in percent. Runtime in minutes.",
    movies: true,
};

fn builder_field_for(scope: &Scope, key: &str) -> Option<&'static BuilderField> {
    scope.fields.iter().find(|field| field.key == key)
}

/// Upstream's filter type names, dates' wording where they differ.
fn type_label(kind: &str, date: bool) -> &'static str {
    match kind {
        "contains" => "contains",
        "notContains" => "does not contain",
        "equal" => "is",
        "notEqual" => "is not",
        "greaterThan" if date => "is after",
        "greaterThan" => "greater than",
        "greaterThanOrEqual" => "greater than or equal",
        "lessThan" if date => "is before",
        "lessThan" => "less than",
        "lessThanOrEqual" => "less than or equal",
        "inLast" => "in the last",
        "notInLast" => "not in the last",
        "inNext" => "in the next",
        "notInNext" => "not in the next",
        "startsWith" => "starts with",
        "notStartsWith" => "does not start with",
        "endsWith" => "ends with",
        "notEndsWith" => "does not end with",
        _ => "?",
    }
}

/// Every filter type in the form's menu, with both wordings for dates.
const TYPE_MENU: [(&str, &str); 16] = [
    ("contains", "contains"),
    ("notContains", "does not contain"),
    ("equal", "is"),
    ("notEqual", "is not"),
    ("greaterThan", "greater than / is after"),
    ("greaterThanOrEqual", "greater than or equal"),
    ("lessThan", "less than / is before"),
    ("lessThanOrEqual", "less than or equal"),
    ("inLast", "in the last"),
    ("notInLast", "not in the last"),
    ("inNext", "in the next"),
    ("notInNext", "not in the next"),
    ("startsWith", "starts with"),
    ("notStartsWith", "does not start with"),
    ("endsWith", "ends with"),
    ("notEndsWith", "does not end with"),
];

/// Names for the ids profiles and tags are stored by.
struct Names {
    profiles: Vec<(i64, String)>,
    tags: Vec<(i64, String)>,
}

impl Names {
    async fn load(ui: &UiState, scope: &Scope) -> Result<Self, denkeeper_db::sqlx::Error> {
        let profiles = if scope.movies {
            denkeeper_db::movies::movie_quality_profiles(&ui.pool)
                .await?
                .into_iter()
                .map(|profile| (i64::from(profile.id), profile.name))
                .collect()
        } else {
            denkeeper_db::profiles::quality_profiles(&ui.pool)
                .await?
                .into_iter()
                .map(|profile| (i64::from(profile.id), profile.name))
                .collect()
        };
        let tags = denkeeper_db::library::tags(&ui.pool)
            .await?
            .into_iter()
            .map(|tag| (i64::from(tag.id), tag.label))
            .collect();
        Ok(Self { profiles, tags })
    }

    fn list(&self, kind: ValueKind) -> &[(i64, String)] {
        match kind {
            ValueKind::QualityProfile => &self.profiles,
            ValueKind::Tag => &self.tags,
            _ => &[],
        }
    }
}

/// One builder row as the form shows it.
pub struct RowView {
    key: String,
    kind: String,
    value: String,
    /// Starts a new OR group (D189): "or" before it rather than "and".
    or: bool,
}

/// A stored filter object as a form row; `or` when its group differs
/// from the row before's.
fn row_view(scope: &Scope, filter: &Value, names: &Names, or: bool) -> RowView {
    let key = filter["key"].as_str().unwrap_or_default().to_owned();
    let kind = filter["type"].as_str().unwrap_or("equal").to_owned();
    let value = match builder_field_for(scope, &key) {
        Some(field) => value_text(field, &filter["value"], names),
        None => filter["value"].to_string(),
    };
    RowView {
        key,
        kind,
        value,
        or,
    }
}

/// A stored `filters` list as form rows, each group's first row after
/// the first group marked `or`.
fn row_views(scope: &Scope, filters: &Value, names: &Names) -> Vec<RowView> {
    let mut previous = None;
    filters
        .as_array()
        .into_iter()
        .flatten()
        .map(|one| {
            let group = series_custom_filter::group_of(one);
            let or = previous.is_some_and(|previous| previous != group);
            previous = Some(group);
            row_view(scope, one, names, or)
        })
        .collect()
}

/// A stored value as typed text.
fn value_text(field: &BuilderField, value: &Value, names: &Names) -> String {
    if let Some(span) = value.as_object() {
        let amount = span.get("value").and_then(Value::as_i64).unwrap_or(0);
        let unit = span.get("time").and_then(Value::as_str).unwrap_or("days");
        return format!("{amount} {unit}");
    }
    let one = |item: &Value| match item {
        Value::String(text) => text.clone(),
        Value::Number(number) => {
            let id = number.as_i64();
            names
                .list(field.value)
                .iter()
                .find(|(known, _)| Some(*known) == id)
                .map_or_else(|| number.to_string(), |(_, name)| name.clone())
        }
        other => other.to_string(),
    };
    match value {
        Value::Array(items) => items.iter().map(one).collect::<Vec<_>>().join(", "),
        item => one(item),
    }
}

/// The filter object for a form row; the message to show otherwise.
fn read_row(
    scope: &Scope,
    key: &str,
    kind: &str,
    text: &str,
    names: &Names,
) -> Result<Value, String> {
    let field = builder_field_for(scope, key).ok_or_else(|| format!("Unknown field {key}."))?;
    if !field.builder.types().contains(&kind) {
        return Err(format!(
            "{} can't use \u{201c}{}\u{201d}.",
            field.label,
            type_label(kind, field.builder == BuilderType::Date)
        ));
    }
    let text = text.trim();
    if field.builder == BuilderType::Date {
        let value = if matches!(kind, "lessThan" | "greaterThan") {
            if chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_err() {
                return Err(format!("{}: give a date as 2024-05-01.", field.label));
            }
            json!(text)
        } else {
            span(text).ok_or_else(|| {
                format!(
                    "{}: give an amount and a unit, as \u{201c}7 days\u{201d}.",
                    field.label
                )
            })?
        };
        return Ok(json!({"key": key, "value": value, "type": kind}));
    }
    let mut values = Vec::new();
    for part in text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        values.push(read_value(field, part, names)?);
    }
    if values.is_empty() {
        return Err(format!("{}: give a value.", field.label));
    }
    Ok(json!({"key": key, "value": values, "type": kind}))
}

fn read_value(field: &BuilderField, part: &str, names: &Names) -> Result<Value, String> {
    let wrong = || {
        format!(
            "{}: \u{201c}{part}\u{201d} isn't a value it takes.",
            field.label
        )
    };
    match field.value {
        ValueKind::Text => Ok(json!(part)),
        ValueKind::Bool => match part.to_lowercase().as_str() {
            "true" | "yes" => Ok(json!(true)),
            "false" | "no" => Ok(json!(false)),
            _ => Err(wrong()),
        },
        ValueKind::Integer => int_prefix(part).map(|n| json!(n)).ok_or_else(wrong),
        ValueKind::Decimal => part
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| json!(n))
            .ok_or_else(wrong),
        ValueKind::Bytes => bytes(part).map(|n| json!(n)).ok_or_else(wrong),
        ValueKind::QualityProfile | ValueKind::Tag => names
            .list(field.value)
            .iter()
            .find(|(id, name)| name.eq_ignore_ascii_case(part) || id.to_string() == part)
            .map(|(id, _)| json!(id))
            .ok_or_else(wrong),
    }
}

/// JavaScript's `parseInt`: the leading integer.
fn int_prefix(text: &str) -> Option<i64> {
    let text = text.trim();
    let end = text
        .char_indices()
        .find(|(at, c)| !(c.is_ascii_digit() || (*at == 0 && (*c == '-' || *c == '+'))))
        .map_or(text.len(), |(at, _)| at);
    text[..end].parse().ok()
}

/// Upstream's `BYTES` input: `^(\d+)([kmgt](i?b)?)$`, any case, in powers
/// of 1024; anything else as `parseInt`.
fn bytes(text: &str) -> Option<i64> {
    let compact = text.split_whitespace().collect::<String>().to_lowercase();
    let digits = compact.bytes().take_while(u8::is_ascii_digit).count();
    let (amount, unit) = compact.split_at(digits);
    let letter = match unit.as_bytes() {
        [letter] | [letter, b'b'] | [letter, b'i', b'b'] if digits > 0 => *letter,
        _ => return int_prefix(text),
    };
    let power = match letter {
        b'k' => 1,
        b'm' => 2,
        b'g' => 3,
        b't' => 4,
        _ => return int_prefix(text),
    };
    amount.parse::<i64>().ok()?.checked_mul(1024_i64.pow(power))
}

/// `7 days` as upstream's `{time, value}`; units as moment's, singular
/// accepted.
fn span(text: &str) -> Option<Value> {
    let (amount, unit) = text.split_once(char::is_whitespace)?;
    let amount: i64 = amount.trim().parse().ok()?;
    let unit = unit.trim().to_lowercase();
    let unit = unit.trim_end_matches('s');
    let time = match unit {
        "second" => "seconds",
        "minute" => "minutes",
        "hour" => "hours",
        "day" => "days",
        "week" => "weeks",
        "month" => "months",
        _ => return None,
    };
    Some(json!({"time": time, "value": amount}))
}

/// A row in plain words for the list.
fn row_summary(scope: &Scope, row: &RowView) -> String {
    let (label, date) = builder_field_for(scope, &row.key)
        .map_or((row.key.as_str(), false), |field| {
            (field.label, field.builder == BuilderType::Date)
        });
    let or = if row.or { "or " } else { "" };
    format!("{or}{label} {} {}", type_label(&row.kind, date), row.value)
}

#[derive(Template)]
#[template(path = "series_filters.html")]
struct FilterListPage {
    frame: PageFrame,
    here: String,
    index: String,
    noun: &'static str,
    rows: Vec<(i32, String, Vec<String>)>,
}

async fn list(ui: &UiState, viewer: &Viewer, scope: &Scope) -> Response {
    let (saved, names) = match load(ui, scope).await {
        Ok(loaded) => loaded,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = saved
        .into_iter()
        .map(|filter| {
            let rows = row_views(scope, &filter.filters, &names)
                .iter()
                .map(|row| row_summary(scope, row))
                .collect();
            (filter.id, filter.label, rows)
        })
        .collect();
    let page = FilterListPage {
        frame: PageFrame::new(ui, viewer, "Custom Filters", scope.index),
        here: format!("{}{}/filters", ui.url_base, scope.index),
        index: format!("{}{}", ui.url_base, scope.index),
        noun: scope.noun,
        rows,
    };
    page_frame::render(&page, StatusCode::OK)
}

async fn load(
    ui: &UiState,
    scope: &Scope,
) -> Result<(Vec<denkeeper_db::custom_filter::CustomFilterRow>, Names), denkeeper_db::sqlx::Error> {
    let saved = denkeeper_db::custom_filter::custom_filters(&ui.pool)
        .await?
        .into_iter()
        .filter(|filter| filter.kind == scope.kind)
        .collect();
    Ok((saved, Names::load(ui, scope).await?))
}

#[derive(Template)]
#[template(path = "series_filter_form.html")]
struct FilterFormPage {
    frame: PageFrame,
    back: String,
    action: String,
    noun: &'static str,
    field_help: &'static str,
    id: i32,
    label: String,
    rows: Vec<RowView>,
    fields: Vec<(&'static str, &'static str)>,
    types: &'static [(&'static str, &'static str)],
    profiles: Vec<String>,
    tags: Vec<String>,
    errors: Vec<String>,
}

/// A filter as the form shows it: its id (0 for a new one), label and
/// rows.
struct Draft {
    id: i32,
    label: String,
    rows: Vec<RowView>,
}

fn form(
    ui: &UiState,
    viewer: &Viewer,
    scope: &Scope,
    draft: Draft,
    names: &Names,
    errors: Vec<String>,
) -> Response {
    let Draft {
        id,
        label,
        mut rows,
    } = draft;
    // Upstream starts a new filter with one row; a blank row adds one.
    rows.push(RowView {
        key: String::new(),
        kind: "equal".to_owned(),
        value: String::new(),
        or: false,
    });
    let page = FilterFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            if id > 0 {
                "Edit Custom Filter"
            } else {
                "Add Custom Filter"
            },
            scope.index,
        ),
        back: format!("{}{}/filters", ui.url_base, scope.index),
        action: format!("{}{}/filters/save", ui.url_base, scope.index),
        noun: scope.noun,
        field_help: scope.field_help,
        id,
        label,
        rows,
        fields: scope
            .fields
            .iter()
            .map(|field| (field.key, field.label))
            .collect(),
        types: &TYPE_MENU,
        profiles: names
            .profiles
            .iter()
            .map(|(_, name)| name.clone())
            .collect(),
        tags: names.tags.iter().map(|(_, name)| name.clone()).collect(),
        errors: errors.clone(),
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    page_frame::render(&page, status)
}

async fn new_filter(ui: &UiState, viewer: &Viewer, scope: &Scope) -> Response {
    match Names::load(ui, scope).await {
        Ok(names) => {
            let draft = Draft {
                id: 0,
                label: String::new(),
                rows: Vec::new(),
            };
            form(ui, viewer, scope, draft, &names, Vec::new())
        }
        Err(error) => page_frame::server_error(&error),
    }
}

async fn edit_filter(ui: &UiState, viewer: &Viewer, scope: &Scope, id: i32) -> Response {
    let (saved, names) = match load(ui, scope).await {
        Ok(loaded) => loaded,
        Err(error) => return page_frame::server_error(&error),
    };
    let Some(filter) = saved.into_iter().find(|filter| filter.id == id) else {
        return other_pages::not_found_page(ui, viewer, scope.index);
    };
    let rows = row_views(scope, &filter.filters, &names);
    let draft = Draft {
        id,
        label: filter.label,
        rows,
    };
    form(ui, viewer, scope, draft, &names, Vec::new())
}

/// The posted form's fields by name, the first of a repeated name
/// winning as `form::field`'s does. One map, so each row
/// costs a lookup rather than a scan of the whole form (D192).
fn form_fields(posted: &[(String, String)]) -> HashMap<&str, &str> {
    let mut fields = HashMap::with_capacity(posted.len());
    for (name, value) in posted {
        fields.entry(name.as_str()).or_insert(value.as_str());
    }
    fields
}

/// The posted rows `key_N`, `type_N`, `value_N` and `join_N` in order,
/// rows without a field dropped; reading stops after one row more than
/// [`MAX_FILTER_ROWS`], so a longer form shows as too long without being
/// read whole (D192).
fn posted_rows(sent: &HashMap<&str, &str>) -> Vec<RowView> {
    let mut rows = Vec::new();
    let mut index = 0_usize;
    while rows.len() <= MAX_FILTER_ROWS {
        let Some(key) = sent.get(format!("key_{index}").as_str()).copied() else {
            break;
        };
        let at = |name: &str| sent.get(format!("{name}_{index}").as_str()).copied();
        if !key.is_empty() {
            rows.push(RowView {
                key: key.to_owned(),
                kind: at("type").unwrap_or("equal").to_owned(),
                value: at("value").unwrap_or_default().to_owned(),
                or: !rows.is_empty() && at("join") == Some("or"),
            });
        }
        index += 1;
    }
    rows
}

fn too_many_rows() -> String {
    format!("A filter takes at most {MAX_FILTER_ROWS} rows.")
}

/// Saves the posted filter: rows `key_N`, `type_N`, `value_N` and
/// `join_N` (`and` or `or` before the row, D189); rows without a field
/// are dropped, and at most [`MAX_FILTER_ROWS`] are taken (D192). `add`
/// keeps the form open with another row; saving goes to the list with
/// the filter chosen. A posted `id` must be one of this list's filters.
async fn save_filter(
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    scope: &Scope,
    body: &Bytes,
) -> Response {
    let posted = posted(body);
    let sent = form_fields(&posted);
    let (saved, names) = match load(ui, scope).await {
        Ok(loaded) => loaded,
        Err(error) => return page_frame::server_error(&error),
    };
    let id = sent
        .get("id")
        .and_then(|text| text.trim().parse::<i32>().ok())
        .unwrap_or_default();
    // Only this list's filters: a movies form can't retype a series one
    // (D192).
    if id > 0 && !saved.iter().any(|filter| filter.id == id) {
        return other_pages::not_found_page(ui, viewer, scope.index);
    }
    let label = sent
        .get("label")
        .copied()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mut rows = posted_rows(&sent);
    let mut errors = Vec::new();
    if rows.len() > MAX_FILTER_ROWS {
        rows.truncate(MAX_FILTER_ROWS);
        errors.push(too_many_rows());
    }
    let mut filters = Vec::new();
    let mut group = 0_u64;
    for row in &rows {
        group += u64::from(row.or);
        match read_row(scope, &row.key, &row.kind, &row.value, &names) {
            // Only OR rows carry a group, so an all-AND filter keeps
            // upstream's shape.
            Ok(mut filter) => {
                if group > 0 {
                    filter["group"] = json!(group);
                }
                filters.push(filter);
            }
            Err(error) => errors.push(error),
        }
    }
    if sent.get("action").copied() == Some("add") {
        // The rows' own errors wait for the save; the cap doesn't.
        let errors = if rows.len() >= MAX_FILTER_ROWS {
            vec![too_many_rows()]
        } else {
            Vec::new()
        };
        let draft = Draft { id, label, rows };
        return form(ui, viewer, scope, draft, &names, errors);
    }
    if label.is_empty() {
        errors.insert(0, "Give the filter a label.".to_owned());
    }
    if rows.is_empty() {
        errors.push("Add at least one row.".to_owned());
    }
    if !errors.is_empty() {
        let draft = Draft { id, label, rows };
        return form(ui, viewer, scope, draft, &names, errors);
    }
    let body = json!({"id": id, "type": scope.kind, "label": label, "filters": filters});
    let (method, path) = if id > 0 {
        (Method::PUT, format!("{}/{id}", scope.api))
    } else {
        (Method::POST, scope.api.to_owned())
    };
    match ui
        .api()
        .send(method, &path, Some(&body), Some(client))
        .await
    {
        Ok(saved) => {
            let id = saved["id"].as_i64().unwrap_or(i64::from(id));
            Redirect::to(&format!("{}{}?filter={id}", ui.url_base, scope.index)).into_response()
        }
        Err(ApiCallError::NotFound) => other_pages::not_found_page(ui, viewer, scope.index),
        Err(error) => {
            let draft = Draft { id, label, rows };
            form(ui, viewer, scope, draft, &names, vec![error.summary()])
        }
    }
}

/// Deletes one of this list's filters; another list's id is not found
/// (D192).
async fn delete_filter(
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    scope: &Scope,
    id: i32,
) -> Response {
    let saved = match denkeeper_db::custom_filter::custom_filters(&ui.pool).await {
        Ok(saved) => saved,
        Err(error) => return page_frame::server_error(&error),
    };
    if !saved
        .iter()
        .any(|filter| filter.id == id && filter.kind == scope.kind)
    {
        return other_pages::not_found_page(ui, viewer, scope.index);
    }
    let path = format!("{}/{id}", scope.api);
    if let Err(error) = ui
        .api()
        .send(Method::DELETE, &path, None, Some(client))
        .await
    {
        return page_frame::server_error(&error);
    }
    Redirect::to(&format!("{}{}/filters", ui.url_base, scope.index)).into_response()
}

macro_rules! filter_routes {
    ($scope:expr, $path:literal, $list:ident, $new:ident, $edit:ident, $save:ident, $delete:ident) => {
        #[doc = concat!("`GET ", $path, "`: the saved filters.")]
        pub async fn $list(
            State(ui): State<UiState>,
            Extension(viewer): Extension<Viewer>,
        ) -> Response {
            list(&ui, &viewer, &$scope).await
        }

        #[doc = concat!("`GET ", $path, "/new`.")]
        pub async fn $new(
            State(ui): State<UiState>,
            Extension(viewer): Extension<Viewer>,
        ) -> Response {
            new_filter(&ui, &viewer, &$scope).await
        }

        #[doc = concat!("`GET ", $path, "/{id}`.")]
        pub async fn $edit(
            State(ui): State<UiState>,
            Extension(viewer): Extension<Viewer>,
            Path(id): Path<i32>,
        ) -> Response {
            edit_filter(&ui, &viewer, &$scope, id).await
        }

        #[doc = concat!("`POST ", $path, "/save`.")]
        pub async fn $save(
            State(ui): State<UiState>,
            Extension(viewer): Extension<Viewer>,
            Extension(client): Extension<ClientInfo>,
            body: Bytes,
        ) -> Response {
            save_filter(&ui, &viewer, &client, &$scope, &body).await
        }

        #[doc = concat!("`POST ", $path, "/{id}/delete`.")]
        pub async fn $delete(
            State(ui): State<UiState>,
            Extension(viewer): Extension<Viewer>,
            Extension(client): Extension<ClientInfo>,
            Path(id): Path<i32>,
        ) -> Response {
            delete_filter(&ui, &viewer, &client, &$scope, id).await
        }
    };
}

filter_routes!(
    SERIES_SCOPE,
    "/series/filters",
    series_list,
    series_new,
    series_edit,
    series_save,
    series_delete
);
filter_routes!(
    MOVIE_SCOPE,
    "/movies/filters",
    movie_list,
    movie_new,
    movie_edit,
    movie_save,
    movie_delete
);

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        Names {
            profiles: vec![(1, "Any".to_owned()), (4, "HD-1080p".to_owned())],
            tags: vec![(7, "anime".to_owned())],
        }
    }

    #[test]
    fn rows_are_read_as_upstream_stores_them() {
        let names = names();
        let read = |key, kind, text| read_row(&SERIES_SCOPE, key, kind, text, &names);
        assert_eq!(
            read("monitored", "equal", "yes").unwrap(),
            json!({"key": "monitored", "value": [true], "type": "equal"})
        );
        assert_eq!(
            read("qualityProfileId", "notEqual", "hd-1080p, 1").unwrap()["value"],
            json!([4, 1])
        );
        assert_eq!(
            read("tags", "contains", "anime").unwrap()["value"],
            json!([7])
        );
        assert_eq!(
            read("sizeOnDisk", "greaterThan", "10G").unwrap()["value"],
            json!([10_737_418_240_i64])
        );
        assert_eq!(
            read("sizeOnDisk", "greaterThan", "5 MiB").unwrap()["value"],
            json!([5_242_880])
        );
        assert_eq!(
            read("year", "lessThan", "2010").unwrap()["value"],
            json!([2010])
        );
        assert_eq!(
            read("nextAiring", "inNext", "1 week").unwrap()["value"],
            json!({"time": "weeks", "value": 1})
        );
        assert_eq!(
            read("added", "greaterThan", "2024-05-01").unwrap()["value"],
            json!("2024-05-01")
        );
        assert!(
            read("title", "greaterThan", "x").is_err(),
            "not a text type"
        );
        assert!(
            read("tags", "contains", "nope").is_err(),
            "a tag that isn't an id is refused"
        );
        assert!(
            read("nextAiring", "inNext", "soon").is_err(),
            "a relative date that isn't one is refused"
        );
        assert!(read("title", "contains", " ").is_err(), "no value");
    }

    #[test]
    fn stored_rows_read_back_as_typed() {
        let names = names();
        let view = row_view(
            &SERIES_SCOPE,
            &json!({"key": "qualityProfileId", "value": [4, 9], "type": "equal"}),
            &names,
            false,
        );
        assert_eq!(view.value, "HD-1080p, 9");
        let view = row_view(
            &SERIES_SCOPE,
            &json!({"key": "added", "value": {"time": "days", "value": 30}, "type": "inLast"}),
            &names,
            false,
        );
        assert_eq!(view.value, "30 days");
        assert_eq!(
            row_summary(&SERIES_SCOPE, &view),
            "Added in the last 30 days"
        );
    }

    #[test]
    fn posted_rows_are_read_once_and_capped() {
        let posted: Vec<(String, String)> = [
            ("label", "Mine"),
            ("key_0", "title"),
            ("type_0", "contains"),
            ("value_0", "a"),
            ("key_1", ""),
            ("key_2", "title"),
            ("value_2", "b"),
            ("join_2", "or"),
            ("key_0", "later"),
        ]
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
        let sent = form_fields(&posted);
        assert_eq!(sent.get("key_0").copied(), Some("title"), "the first wins");
        let rows = posted_rows(&sent);
        let read: Vec<(&str, &str, &str, bool)> = rows
            .iter()
            .map(|row| {
                (
                    row.key.as_str(),
                    row.kind.as_str(),
                    row.value.as_str(),
                    row.or,
                )
            })
            .collect();
        assert_eq!(
            read,
            [
                ("title", "contains", "a", false),
                ("title", "equal", "b", true)
            ]
        );
        let many: Vec<(String, String)> = (0..MAX_FILTER_ROWS + 50)
            .map(|at| (format!("key_{at}"), "title".to_owned()))
            .collect();
        assert_eq!(
            posted_rows(&form_fields(&many)).len(),
            MAX_FILTER_ROWS + 1,
            "one past the cap shows the form is too long"
        );
    }

    #[test]
    fn a_new_group_reads_back_as_or() {
        let names = names();
        let rows = row_views(
            &SERIES_SCOPE,
            &json!([
                {"key": "title", "value": ["a"], "type": "contains"},
                {"key": "title", "value": ["b"], "type": "contains"},
                {"key": "title", "value": ["c"], "type": "contains", "group": 1},
                {"key": "title", "value": ["d"], "type": "contains", "group": 1}
            ]),
            &names,
        );
        let joins: Vec<bool> = rows.iter().map(|row| row.or).collect();
        assert_eq!(joins, [false, false, true, false]);
        assert_eq!(row_summary(&SERIES_SCOPE, &rows[2]), "or Title contains c");
    }
}

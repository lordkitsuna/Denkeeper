//! Custom filters on the series index (D110): upstream's
//! `clientSideFilterAndSort` filter step with `useSeries.ts`'
//! `FILTER_PREDICATES`, `getFilterTypePredicate` and `dateFilterPredicate`
//! (Sonarr frontend, GPLv3), run on the server over the series resources
//! as the frontend sees them (camelCase JSON).
//!
//! JavaScript's comparisons are kept: `equal` is `===` (a number and a
//! string never match), the ordering types compare numbers as numbers and
//! two strings as strings, and a key the series doesn't have rejects it.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Local, Months, NaiveDate, TimeZone, Utc};
use serde_json::Value;

/// The `type` of the series index's custom filters (upstream's
/// `customFilterType`, after its migration 151 merged `seriesIndex` and
/// `seriesEditor`).
pub const SERIES_TYPE: &str = "series";

/// Radarr's custom filter type for the movie index (its `movieIndex`
/// section; D189).
pub const MOVIE_TYPE: &str = "movieIndex";

/// What a custom filter is applied to: each has its own special keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    Series,
    /// Radarr's `filterPredicates` (`movieActions.js`, GPLv3).
    Movie,
}

/// Whether `series` (a series resource as JSON) passes a custom filter's
/// `filters` list; filters that aren't objects reject.
///
/// Upstream keeps a series that passes every filter. Denkeeper's OR
/// (D189): a filter may carry a `group` number (0 when absent); the
/// series passes when it passes every filter of any one group, so a list
/// without groups is upstream's.
pub fn keeps(filters: &[Value], series: &Value, now: DateTime<Utc>) -> bool {
    keeps_as(Subject::Series, filters, series, now)
}

/// [`keeps`] for an item of `subject` (a movie resource for movies).
pub fn keeps_as(subject: Subject, filters: &[Value], item: &Value, now: DateTime<Utc>) -> bool {
    Groups::new(filters).keeps(subject, item, now)
}

/// A custom filter's rows bucketed by OR group (D189), built once per
/// list rather than per item, so an item costs one pass over the rows
/// (D192).
#[derive(Debug)]
pub struct Groups<'a> {
    /// Each group's rows in their stored order, the groups by number.
    groups: Vec<Vec<&'a Value>>,
}

impl<'a> Groups<'a> {
    pub fn new(filters: &'a [Value]) -> Self {
        let mut buckets: BTreeMap<u64, Vec<&'a Value>> = BTreeMap::new();
        for filter in filters {
            buckets.entry(group_of(filter)).or_default().push(filter);
        }
        Self {
            groups: buckets.into_values().collect(),
        }
    }

    /// Whether `item` passes every row of any one group; a filter
    /// without rows keeps everything.
    pub fn keeps(&self, subject: Subject, item: &Value, now: DateTime<Utc>) -> bool {
        self.groups.is_empty()
            || self.groups.iter().any(|group| {
                group
                    .iter()
                    .all(|filter| passes(subject, filter, item, now))
            })
    }
}

/// A filter's OR group (D189); 0 without one.
pub fn group_of(filter: &Value) -> u64 {
    filter.get("group").and_then(Value::as_u64).unwrap_or(0)
}

fn passes(subject: Subject, filter: &Value, series: &Value, now: DateTime<Utc>) -> bool {
    let Some(key) = filter.get("key").and_then(Value::as_str) else {
        return false;
    };
    let value = filter.get("value").unwrap_or(&Value::Null);
    let kind = filter
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("equal");
    let test = |one: &Value| -> bool {
        let special = match subject {
            Subject::Series => special(key, series, one, kind, now),
            Subject::Movie => movie_special(key, series, one, kind, now),
        };
        match special {
            Some(result) => result,
            None => series
                .get(key)
                .is_some_and(|item| predicate(kind, item, one)),
        }
    };
    let is_special = match subject {
        Subject::Series => SPECIAL.contains(&key),
        Subject::Movie => MOVIE_SPECIAL.contains(&key),
    };
    if !is_special && series.get(key).is_none() {
        // "Default to false if the filter can't be tested."
        return false;
    }
    match value {
        Value::Array(values) if matches!(kind, "notContains" | "notEqual") => {
            values.iter().all(test)
        }
        Value::Array(values) => values.iter().any(test),
        one => test(one),
    }
}

const SPECIAL: [&str; 17] = [
    "episodeProgress",
    "missing",
    "nextAiring",
    "previousAiring",
    "added",
    "ratings",
    "ratingVotes",
    "originalLanguage",
    "releaseGroups",
    "releaseTypes",
    "episodeFileQualities",
    "seasonCount",
    "sizeOnDisk",
    "averageSizePerEpisode",
    "hasMissingSeason",
    "seasonsMonitoredStatus",
    "episodesMonitoredStatus",
];

const MOVIE_SPECIAL: [&str; 17] = [
    "added",
    "collection",
    "originalLanguage",
    "releaseGroups",
    "sizeOnDisk",
    "inCinemas",
    "physicalRelease",
    "digitalRelease",
    "releaseDate",
    "tmdbRating",
    "tmdbVotes",
    "imdbRating",
    "imdbVotes",
    "rottenTomatoesRating",
    "traktRating",
    "traktVotes",
    "qualityCutoffNotMet",
];

/// Radarr's `filterPredicates` for the movies; `None` for other keys.
///
/// Radarr's `qualityCutoffNotMet` returns the movie file's flag whatever
/// the filter says, so "is false" kept the same movies as "is true";
/// here the flag is compared with the value.
fn movie_special(
    key: &str,
    movie: &Value,
    value: &Value,
    kind: &str,
    now: DateTime<Utc>,
) -> Option<bool> {
    let number = |n: f64| serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number);
    let statistics = movie.get("statistics").unwrap_or(&Value::Null);
    let rating = |source: &str, field: &str| {
        movie
            .get("ratings")
            .and_then(|ratings| ratings.get(source))
            .and_then(|rating| rating.get(field))
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
    };
    let name_of = |object: &str, field: &str| {
        movie
            .get(object)
            .and_then(|inner| inner.get(field))
            .and_then(Value::as_str)
            .map_or_else(
                || Value::String(String::new()),
                |name| Value::String(name.to_owned()),
            )
    };
    Some(match key {
        "added" | "inCinemas" | "physicalRelease" | "digitalRelease" | "releaseDate" => {
            date_predicate(movie.get(key).unwrap_or(&Value::Null), value, kind, now)
        }
        "collection" => predicate(kind, &name_of("collection", "title"), value),
        "originalLanguage" => predicate(kind, &name_of("originalLanguage", "name"), value),
        "releaseGroups" => {
            let groups = statistics
                .get("releaseGroups")
                .cloned()
                .unwrap_or(Value::Array(Vec::new()));
            predicate(kind, &groups, value)
        }
        "sizeOnDisk" => {
            let size = statistics
                .get("sizeOnDisk")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            predicate(kind, &number(size), value)
        }
        "tmdbRating" => predicate(kind, &number(rating("tmdb", "value") * 10.0), value),
        "traktRating" => predicate(kind, &number(rating("trakt", "value") * 10.0), value),
        "imdbRating" => predicate(kind, &number(rating("imdb", "value")), value),
        "rottenTomatoesRating" => {
            predicate(kind, &number(rating("rottenTomatoes", "value")), value)
        }
        "tmdbVotes" => predicate(kind, &number(rating("tmdb", "votes")), value),
        "imdbVotes" => predicate(kind, &number(rating("imdb", "votes")), value),
        "traktVotes" => predicate(kind, &number(rating("trakt", "votes")), value),
        "qualityCutoffNotMet" => {
            let flag = movie
                .get("movieFile")
                .and_then(|file| file.get("qualityCutoffNotMet"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            predicate(kind, &Value::Bool(flag), value)
        }
        _ => return None,
    })
}

/// Upstream's `FILTER_PREDICATES` for the series; `None` for other keys.
fn special(
    key: &str,
    series: &Value,
    value: &Value,
    kind: &str,
    now: DateTime<Utc>,
) -> Option<bool> {
    let statistics = series.get("statistics").unwrap_or(&Value::Null);
    let stat = |name: &str| statistics.get(name).and_then(Value::as_f64).unwrap_or(0.0);
    let number = |n: f64| serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number);
    let list = |name: &str| {
        statistics
            .get(name)
            .cloned()
            .unwrap_or(Value::Array(Vec::new()))
    };
    Some(match key {
        "episodeProgress" => {
            let count = stat("episodeCount");
            let progress = if count == 0.0 {
                100.0
            } else {
                stat("episodeFileCount") / count * 100.0
            };
            predicate(kind, &number(progress), value)
        }
        "missing" => stat("episodeCount") - stat("episodeFileCount") > 0.0,
        "nextAiring" | "previousAiring" | "added" => {
            date_predicate(series.get(key).unwrap_or(&Value::Null), value, kind, now)
        }
        "ratings" | "ratingVotes" => {
            let field = if key == "ratings" { "value" } else { "votes" };
            let raw = series
                .get("ratings")
                .and_then(|ratings| ratings.get(field))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let scaled = if key == "ratings" { raw * 10.0 } else { raw };
            predicate(kind, &number(scaled), value)
        }
        "originalLanguage" => {
            let name = series
                .get("originalLanguage")
                .and_then(|language| language.get("name"))
                .cloned()
                .unwrap_or_else(|| Value::String(String::new()));
            predicate(kind, &name, value)
        }
        "releaseGroups" | "releaseTypes" => predicate(kind, &list(key), value),
        "episodeFileQualities" => {
            let ids = match list(key) {
                Value::Array(items) => items
                    .into_iter()
                    .map(|item| item.get("id").cloned().unwrap_or(item))
                    .collect(),
                _ => Vec::new(),
            };
            predicate(kind, &Value::Array(ids), value)
        }
        "seasonCount" | "sizeOnDisk" => predicate(kind, &number(stat(key)), value),
        "averageSizePerEpisode" => {
            let files = stat("episodeFileCount");
            let average = if files > 0.0 {
                stat("sizeOnDisk") / files
            } else {
                0.0
            };
            predicate(kind, &number(average), value)
        }
        "hasMissingSeason" => {
            let missing = seasons(series).iter().any(|season| {
                let count = |name| season_stat(season, name);
                season_number(season) > 0
                    && count("totalEpisodeCount") > 0.0
                    && count("episodeCount") == count("totalEpisodeCount")
                    && count("episodeFileCount") == 0.0
            });
            predicate(kind, &Value::Bool(missing), value)
        }
        "seasonsMonitoredStatus" => {
            let (mut monitored, mut unmonitored) = (0, 0);
            for season in seasons(series) {
                if season_number(season) <= 0 {
                    continue;
                }
                if season.get("monitored").and_then(Value::as_bool) == Some(true) {
                    monitored += 1;
                } else {
                    unmonitored += 1;
                }
            }
            let status = monitored_status(monitored == 0, unmonitored == 0);
            predicate(kind, &Value::String(status.to_owned()), value)
        }
        "episodesMonitoredStatus" => {
            let specials = seasons(series)
                .iter()
                .find(|season| season_number(season) == 0);
            let special_stat = |name| specials.map_or(0.0, |season| season_stat(season, name));
            let monitored = stat("monitoredEpisodeCount") - special_stat("monitoredEpisodeCount");
            let total = stat("totalEpisodeCount") - special_stat("totalEpisodeCount");
            let status = monitored_status(monitored == 0.0, total - monitored == 0.0);
            predicate(kind, &Value::String(status.to_owned()), value)
        }
        _ => return None,
    })
}

fn monitored_status(none: bool, all: bool) -> &'static str {
    if none {
        "none"
    } else if all {
        "all"
    } else {
        "partial"
    }
}

fn seasons(series: &Value) -> &[Value] {
    series
        .get("seasons")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn season_number(season: &Value) -> i64 {
    season
        .get("seasonNumber")
        .and_then(Value::as_i64)
        .unwrap_or(0)
}

fn season_stat(season: &Value, name: &str) -> f64 {
    season
        .get("statistics")
        .and_then(|statistics| statistics.get(name))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

/// Upstream's `getFilterTypePredicate(type)(item, filter)`; an unknown type
/// rejects.
pub fn predicate(kind: &str, item: &Value, filter: &Value) -> bool {
    let strings = || match (item, filter) {
        (Value::String(item), Value::String(filter)) => {
            Some((item.to_lowercase(), filter.to_lowercase()))
        }
        _ => None,
    };
    match kind {
        "contains" | "notContains" => {
            let found = match item {
                Value::Array(items) => Some(items.iter().any(|one| strict_equal(one, filter))),
                _ => strings().map(|(item, filter)| item.contains(&filter)),
            };
            match found {
                Some(found) => found == (kind == "contains"),
                None => false,
            }
        }
        "equal" => strict_equal(item, filter),
        "notEqual" => !strict_equal(item, filter),
        "greaterThan" => js_compare(item, filter).is_some_and(|o| o.is_gt()),
        "greaterThanOrEqual" => js_compare(item, filter).is_some_and(|o| o.is_ge()),
        "lessThan" => js_compare(item, filter).is_some_and(|o| o.is_lt()),
        "lessThanOrEqual" => js_compare(item, filter).is_some_and(|o| o.is_le()),
        "startsWith" => strings().is_some_and(|(item, filter)| item.starts_with(&filter)),
        "notStartsWith" => strings().is_some_and(|(item, filter)| !item.starts_with(&filter)),
        "endsWith" => strings().is_some_and(|(item, filter)| item.ends_with(&filter)),
        "notEndsWith" => strings().is_some_and(|(item, filter)| !item.ends_with(&filter)),
        _ => false,
    }
}

/// JavaScript's `===` on JSON values: objects and arrays are never equal
/// (they would be different references).
fn strict_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::String(a), Value::String(b)) => a == b,
        _ => false,
    }
}

/// JavaScript's relational comparison: two strings by code units,
/// anything else as numbers (`None` where one is `NaN`).
fn js_compare(a: &Value, b: &Value) -> Option<std::cmp::Ordering> {
    if let (Value::String(a), Value::String(b)) = (a, b) {
        return Some(a.encode_utf16().cmp(b.encode_utf16()));
    }
    js_number(a)?.partial_cmp(&js_number(b)?)
}

fn js_number(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Null => 0.0,
        Value::Bool(flag) => f64::from(u8::from(*flag)),
        Value::Number(number) => number.as_f64()?,
        Value::String(text) if text.trim().is_empty() => 0.0,
        Value::String(text) => text.trim().parse().ok()?,
        Value::Array(_) | Value::Object(_) => return None,
    };
    (!number.is_nan()).then_some(number)
}

/// Upstream's `dateFilterPredicate`: a date (`is before`, `is after`) or
/// `{time, value}` relative to now (`in the last`, `in the next` and their
/// negations). A series without the date never passes.
///
/// Upstream's `lessThan` ("is before") tests `isSame`, so it only keeps
/// series whose date is exactly the one given; here it is "before", as
/// the builder says (D110).
fn date_predicate(item: &Value, filter: &Value, kind: &str, now: DateTime<Utc>) -> bool {
    let Some(date) = item
        .as_str()
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map(|date| date.with_timezone(&Utc))
    else {
        return false;
    };
    if let Value::String(text) = filter {
        let Some(limit) = parse_date(text) else {
            return false;
        };
        return match kind {
            "lessThan" => date < limit,
            "greaterThan" => date > limit,
            _ => false,
        };
    }
    let Some(span) = Span::read(filter) else {
        return false;
    };
    match kind {
        "inLast" => date > span.before(now) && date < now,
        "notInLast" => date < span.before(now),
        "inNext" => date > now && date < span.after(now),
        "notInNext" => date > span.after(now),
        _ => false,
    }
}

/// A date as the builder's date input gives it (`2024-05-01`, local
/// midnight, as moment reads it) or a full timestamp.
fn parse_date(text: &str) -> Option<DateTime<Utc>> {
    if let Ok(date) = DateTime::parse_from_rfc3339(text) {
        return Some(date.with_timezone(&Utc));
    }
    let day = NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok()?;
    Local
        .from_local_datetime(&day.and_hms_opt(0, 0, 0)?)
        .earliest()
        .map(|date| date.with_timezone(&Utc))
}

/// `{time, value}`: an amount of moment's units.
struct Span {
    unit: String,
    amount: i64,
}

impl Span {
    fn read(filter: &Value) -> Option<Self> {
        Some(Self {
            unit: filter.get("time")?.as_str()?.to_owned(),
            // moment adds nothing for a null amount.
            amount: filter.get("value").and_then(Value::as_i64).unwrap_or(0),
        })
    }

    fn shift(&self, now: DateTime<Utc>, sign: i64) -> DateTime<Utc> {
        let amount = self.amount.saturating_mul(sign);
        let duration = match self.unit.as_str() {
            "seconds" => Duration::try_seconds(amount),
            "minutes" => Duration::try_minutes(amount),
            "hours" => Duration::try_hours(amount),
            "days" => Duration::try_days(amount),
            "weeks" => Duration::try_weeks(amount),
            "months" => {
                let months = Months::new(u32::try_from(amount.unsigned_abs()).unwrap_or(u32::MAX));
                let shifted = if amount < 0 {
                    now.checked_sub_months(months)
                } else {
                    now.checked_add_months(months)
                };
                return shifted.unwrap_or(now);
            }
            _ => None,
        };
        duration
            .and_then(|duration| now.checked_add_signed(duration))
            .unwrap_or(now)
    }

    fn before(&self, now: DateTime<Utc>) -> DateTime<Utc> {
        self.shift(now, -1)
    }

    fn after(&self, now: DateTime<Utc>) -> DateTime<Utc> {
        self.shift(now, 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn movies_use_radarrs_predicates() {
        let now = Utc::now();
        let movie = json!({
            "title": "A Film",
            "year": 2020,
            "added": "2026-01-01T00:00:00Z",
            "collection": {"title": "The Films"},
            "ratings": {"tmdb": {"value": 7.2, "votes": 900}, "imdb": {"value": 7.5, "votes": 12000}},
            "statistics": {"sizeOnDisk": 5000, "releaseGroups": ["GRP"]},
            "movieFile": {"qualityCutoffNotMet": true}
        });
        let keeps = |key: &str, kind: &str, value: Value| {
            keeps_as(
                Subject::Movie,
                &[json!({"key": key, "value": value, "type": kind})],
                &movie,
                now,
            )
        };
        assert!(keeps("tmdbRating", "greaterThan", json!([70])), "×10");
        assert!(
            !keeps("imdbRating", "greaterThan", json!([7.5])),
            "an IMDb rating of 7.5 isn't greater than 7.5"
        );
        assert!(
            keeps("imdbRating", "greaterThanOrEqual", json!([7.5])),
            "an IMDb rating of 7.5 passes greaterThanOrEqual 7.5"
        );
        assert!(
            keeps("collection", "contains", json!(["films"])),
            "the collection matches by part of its title, case ignored"
        );
        assert!(
            keeps("releaseGroups", "contains", json!(["GRP"])),
            "the movie's release groups come from its statistics"
        );
        assert!(
            keeps("sizeOnDisk", "lessThan", json!([6000])),
            "the size on disk comes from the movie's statistics"
        );
        assert!(
            keeps("qualityCutoffNotMet", "equal", json!([true])),
            "the cutoff flag comes from the movie file"
        );
        assert!(
            !keeps("qualityCutoffNotMet", "equal", json!([false])),
            "compared, unlike Radarr"
        );
        assert!(
            keeps("added", "greaterThan", json!("2025-06-01")),
            "a movie added in 2026 passes a date filter after 2025-06-01"
        );
        assert!(!keeps("traktRating", "greaterThan", json!([0])), "none: 0");
        assert!(!keeps("studio", "equal", json!(["X"])), "a key it lacks");
    }

    #[test]
    fn groups_are_ored_and_their_rows_anded() {
        let now = Utc::now();
        let row = |key: &str, value: Value, group: Option<u64>| {
            let mut row = json!({"key": key, "value": value, "type": "equal"});
            if let Some(group) = group {
                row["group"] = json!(group);
            }
            row
        };
        let show = series();
        let bbc = row("network", json!(["BBC"]), None);
        let itv = row("network", json!(["ITV"]), None);
        let monitored = row("monitored", json!([true]), None);
        assert!(keeps(&[], &show, now), "no rows: all");
        assert!(
            keeps(&[bbc, monitored.clone()], &show, now),
            "a BBC series that is monitored passes both rows of group 0"
        );
        assert!(!keeps(&[itv.clone(), monitored.clone()], &show, now), "and");
        let itv_or_bbc = [itv.clone(), row("network", json!(["BBC"]), Some(1))];
        assert!(keeps(&itv_or_bbc, &show, now), "or");
        // (ITV and monitored) or (BBC and unmonitored): neither group.
        let neither = [
            itv,
            monitored,
            row("network", json!(["BBC"]), Some(2)),
            row("monitored", json!([false]), Some(2)),
        ];
        assert!(
            !keeps(&neither, &show, now),
            "a series failing one row in each group passes no group"
        );
    }

    #[test]
    fn groups_are_bucketed_once_whatever_their_order() {
        let now = now();
        let show = series();
        // Group 1's rows split by group 0's: still one group of two.
        let rows = [
            json!({"key": "network", "value": ["ITV"], "group": 1}),
            json!({"key": "network", "value": ["ITV"]}),
            json!({"key": "monitored", "value": [true], "group": 1}),
        ];
        let groups = Groups::new(&rows);
        assert_eq!(groups.groups.len(), 2, "{groups:?}");
        assert_eq!(groups.groups[1].len(), 2, "{groups:?}");
        assert!(
            !groups.keeps(Subject::Series, &show, now),
            "group 0 (ITV) and group 1 (ITV, monitored) both fail on the BBC series"
        );
        let rows = [
            json!({"key": "network", "value": ["ITV"]}),
            json!({"key": "network", "value": ["BBC"], "group": 3}),
            json!({"key": "monitored", "value": [true], "group": 3}),
        ];
        let groups = Groups::new(&rows);
        assert!(groups.keeps(Subject::Series, &show, now), "group 3 passes");
        assert!(
            Groups::new(&[]).keeps(Subject::Series, &show, now),
            "no rows: all"
        );
    }

    fn series() -> Value {
        json!({
            "title": "The Show",
            "status": "continuing",
            "monitored": true,
            "network": "BBC",
            "qualityProfileId": 1,
            "genres": ["Drama", "Comedy"],
            "tags": [3],
            "nextAiring": "2026-12-20T20:00:00Z",
            "previousAiring": null,
            "added": "2026-01-01T00:00:00Z",
            "ratings": {"value": 7.5, "votes": 120},
            "seasons": [
                {"seasonNumber": 0, "monitored": false,
                 "statistics": {"episodeCount": 0, "episodeFileCount": 0,
                                "totalEpisodeCount": 2, "monitoredEpisodeCount": 0}},
                {"seasonNumber": 1, "monitored": true,
                 "statistics": {"episodeCount": 10, "episodeFileCount": 10,
                                "totalEpisodeCount": 10, "monitoredEpisodeCount": 10}},
                {"seasonNumber": 2, "monitored": false,
                 "statistics": {"episodeCount": 8, "episodeFileCount": 0,
                                "totalEpisodeCount": 8, "monitoredEpisodeCount": 0}}
            ],
            "statistics": {"seasonCount": 2, "episodeCount": 18, "episodeFileCount": 10,
                           "totalEpisodeCount": 20, "monitoredEpisodeCount": 10,
                           "sizeOnDisk": 10_000, "releaseGroups": ["GRP"]}
        })
    }

    fn now() -> DateTime<Utc> {
        "2026-12-16T12:00:00Z".parse().unwrap()
    }

    fn keeps_one(filter: Value) -> bool {
        keeps(&[filter], &series(), now())
    }

    #[test]
    fn plain_keys_use_the_type_predicates() {
        assert!(
            keeps_one(json!({"key": "monitored", "value": [true], "type": "equal"})),
            "a monitored series passes monitored equal true"
        );
        assert!(
            !keeps_one(json!({"key": "monitored", "value": [false], "type": "equal"})),
            "a monitored series fails monitored equal false"
        );
        assert!(
            keeps_one(json!({"key": "status", "value": ["ended", "continuing"]})),
            "a filter without a type matches any of its values"
        );
        assert!(
            keeps_one(json!({"key": "title", "value": ["SHOW"], "type": "contains"})),
            "contains matches part of the title, case ignored"
        );
        assert!(
            keeps_one(json!({"key": "title", "value": ["the"], "type": "startsWith"})),
            "startsWith matches the title's start, case ignored"
        );
        assert!(
            keeps_one(json!({"key": "genres", "value": ["Drama"], "type": "contains"})),
            "contains on a list matches one of its entries"
        );
        assert!(
            !keeps_one(
                json!({"key": "genres", "value": ["Drama", "Horror"], "type": "notContains"})
            ),
            "the negations need every value"
        );
        assert!(
            keeps_one(json!({"key": "qualityProfileId", "value": [2], "type": "notEqual"})),
            "profile 1 passes notEqual 2"
        );
        assert!(
            !keeps_one(json!({"key": "qualityProfileId", "value": ["1"], "type": "equal"})),
            "=== keeps a string from matching a number"
        );
        assert!(
            !keeps_one(json!({"key": "nothing", "value": [1]})),
            "unknown keys reject"
        );
        assert!(
            keeps_one(json!({"key": "tags", "value": [3], "type": "contains"})),
            "contains on the tag ids finds tag 3"
        );
    }

    #[test]
    fn the_series_predicates() {
        assert!(
            keeps_one(json!({"key": "missing", "value": true})),
            "8 of the 18 episodes have no file, so the series is missing some"
        );
        assert!(
            keeps_one(json!({"key": "episodeProgress", "value": 50, "type": "greaterThan"})),
            "10 of 18 episodes on file is a progress above 50%"
        );
        assert!(
            !keeps_one(json!({"key": "episodeProgress", "value": 60, "type": "greaterThan"})),
            "10 of 18 episodes on file is a progress below 60%"
        );
        assert!(
            keeps_one(json!({"key": "ratings", "value": 75, "type": "equal"})),
            "a rating of 7.5 compares as 75"
        );
        assert!(
            keeps_one(json!({"key": "ratingVotes", "value": 100, "type": "greaterThan"})),
            "120 votes is more than 100"
        );
        assert!(
            keeps_one(json!({"key": "averageSizePerEpisode", "value": 1000, "type": "equal"})),
            "10000 bytes over 10 files is 1000 per episode"
        );
        assert!(
            keeps_one(json!({"key": "releaseGroups", "value": ["GRP"], "type": "contains"})),
            "the series' release groups come from its statistics"
        );
        assert!(
            keeps_one(json!({"key": "hasMissingSeason", "value": [true], "type": "equal"})),
            "season 2 has no files, so a season is missing"
        );
        assert!(
            keeps_one(
                json!({"key": "seasonsMonitoredStatus", "value": ["partial"], "type": "equal"})
            ),
            "one of seasons 1 and 2 monitored is partial; specials don't count"
        );
        assert!(
            keeps_one(
                json!({"key": "episodesMonitoredStatus", "value": ["partial"], "type": "equal"})
            ),
            "10 of 20 episodes monitored is partial"
        );
    }

    #[test]
    fn dates_by_day_and_relative_to_now() {
        let next = |value: Value, kind: &str| {
            keeps_one(json!({"key": "nextAiring", "value": value, "type": kind}))
        };
        assert!(
            next(json!({"time": "days", "value": 7}), "inNext"),
            "the next airing, four days ahead, is within the next 7 days"
        );
        assert!(
            !next(json!({"time": "days", "value": 2}), "inNext"),
            "the next airing, four days ahead, is not within the next 2 days"
        );
        assert!(
            next(json!({"time": "days", "value": 2}), "notInNext"),
            "the next airing, four days ahead, passes notInNext 2 days"
        );
        assert!(
            next(json!("2026-12-01"), "greaterThan"),
            "a day given as a date compares with the next airing"
        );
        assert!(
            next(json!("2027-01-01"), "lessThan"),
            "the next airing falls before 2027-01-01"
        );
        assert!(
            keeps_one(
                json!({"key": "added", "value": {"time": "months", "value": 12}, "type": "inLast"})
            ),
            "a series added in January is within the last 12 months"
        );
        assert!(
            !keeps_one(
                json!({"key": "previousAiring", "value": {"time": "weeks", "value": 1}, "type": "notInLast"})
            ),
            "no date never passes"
        );
    }

    #[test]
    fn every_filter_must_pass() {
        let filters = [
            json!({"key": "monitored", "value": [true]}),
            json!({"key": "network", "value": ["ITV"], "type": "contains"}),
        ];
        assert!(
            !keeps(&filters, &series(), now()),
            "the series is monitored but not on ITV, so both filters don't pass"
        );
        assert!(
            keeps(&filters[..1], &series(), now()),
            "the monitored filter alone passes"
        );
        assert!(keeps(&[], &series(), now()), "no filters keep every series");
    }
}

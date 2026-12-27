//! Custom formats (upstream's `CustomFormat`, `CustomFormatInput`,
//! `SpecificationMatchesGroup` and its eight `Specifications`; D27).

use std::sync::Arc;

use denkeeper_parser::language::Language;
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_quality::{Modifier, MovieQualitySource};
use denkeeper_parser::parsed_episode_info::{ParsedEpisodeInfo, ReleaseType};
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;
use denkeeper_parser::quality::QualitySource;
use denkeeper_parser::upstream_regex::{Options, UpstreamRegex};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::Library;

/// A .NET pattern, case ignored, as upstream's `RegexSpecificationBase`.
#[derive(Debug, Clone)]
pub struct Pattern {
    raw: String,
    regex: Arc<UpstreamRegex>,
}

impl Pattern {
    /// # Errors
    /// The pattern is empty or not a pattern.
    pub fn new(raw: &str) -> Result<Self, String> {
        if raw.trim().is_empty() {
            return Err("Regex Pattern must not be empty".to_owned());
        }
        let regex = crate::regex_cache::compiled(raw, Options::IGNORE_CASE)
            .map_err(|error| format!("Invalid regex pattern: {error}"))?;
        Ok(Self {
            raw: raw.to_owned(),
            regex,
        })
    }

    #[must_use]
    pub fn raw(&self) -> &str {
        &self.raw
    }

    fn matches(&self, text: Option<&str>) -> bool {
        text.is_some_and(|text| self.regex.is_match(text))
    }
}

impl PartialEq for Pattern {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}

/// What a condition tests. Numbers are upstream's enum values.
#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    ReleaseTitle(Pattern),
    ReleaseGroup(Pattern),
    /// `QualitySource`: 0 unknown to 7 bluray raw.
    Source(i32),
    /// `Resolution`: lines, 0 unknown.
    Resolution(i32),
    /// Gigabytes: more than `min`, at most `max`.
    Size {
        min: f64,
        max: f64,
    },
    /// `ReleaseType`: 0 unknown to 4 multi-season pack.
    ReleaseType(i32),
    /// A language id, Sonarr's for the shows and Radarr's for the movies
    /// (D126; `-2` is the series' or movie's original language); with
    /// `except`, any other language matches.
    Language {
        value: i32,
        except: bool,
    },
    /// One `IndexerFlags` bit.
    IndexerFlag(i32),
    /// Movies only (Radarr, D104): the parsed edition.
    Edition(Pattern),
    /// Movies only: Radarr's `Modifier`, 0 none to 5 remux.
    QualityModifier(i32),
    /// Movies only: the movie's year, `min` to `max` inclusive.
    Year {
        min: i32,
        max: i32,
    },
    /// Denkeeper's own (D191; Radarr #6697), series and movies: the
    /// name of the indexer a release comes from, or a file was grabbed
    /// from.
    Indexer(Pattern),
}

/// The formats of each library differ: the shows' take Sonarr's
/// conditions, the movies' Radarr's (D104), in implementations, the
/// values of source and indexer flags, and validation.
impl Library {
    /// The implementations in upstream's `schema` order.
    #[must_use]
    pub fn implementations(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Series => &SERIES_IMPLEMENTATIONS,
            Self::Movies => &MOVIE_IMPLEMENTATIONS,
            Self::Music => &MUSIC_IMPLEMENTATIONS,
        }
    }
}

/// Lidarr's implementations in its `schema` order (`Order`; D177): four
/// of the shows' kinds, with Lidarr's indexer flags.
pub const MUSIC_IMPLEMENTATIONS: [(&str, &str); 4] = [
    ("ReleaseTitleSpecification", "Release Title"),
    ("IndexerFlagSpecification", "Indexer Flag"),
    ("SizeSpecification", "Size"),
    ("ReleaseGroupSpecification", "Release Group"),
];

/// The shows' `schema`: upstream's, then Denkeeper's Indexer (D191).
pub const SERIES_IMPLEMENTATIONS: [(&str, &str); 9] = [
    ("ReleaseTitleSpecification", "Release Title"),
    ("LanguageSpecification", "Language"),
    ("IndexerFlagSpecification", "Indexer Flag"),
    ("SourceSpecification", "Source"),
    ("ResolutionSpecification", "Resolution"),
    ("SizeSpecification", "Size"),
    ("ReleaseGroupSpecification", "Release Group"),
    ("ReleaseTypeSpecification", "Release Type"),
    INDEXER_IMPLEMENTATION,
];

/// Denkeeper's own condition (D191), last in the series' and movies'
/// `schema`.
const INDEXER_IMPLEMENTATION: (&str, &str) = ("IndexerSpecification", "Indexer");

/// Radarr's implementations in its `schema` order (`Order`), then
/// Denkeeper's Indexer (D191).
pub const MOVIE_IMPLEMENTATIONS: [(&str, &str); 11] = [
    ("ReleaseTitleSpecification", "Release Title"),
    ("EditionSpecification", "Edition"),
    ("LanguageSpecification", "Language"),
    ("IndexerFlagSpecification", "Indexer Flag"),
    ("SourceSpecification", "Source"),
    ("ResolutionSpecification", "Resolution"),
    ("QualityModifierSpecification", "Quality Modifier"),
    ("SizeSpecification", "Size"),
    ("ReleaseGroupSpecification", "Release Group"),
    ("YearSpecification", "Year"),
    INDEXER_IMPLEMENTATION,
];

/// The kinds after upstream's eight: the movie-only ones, then Indexer.
const EXTRA_IMPLEMENTATIONS: [(&str, &str); 4] = [
    ("EditionSpecification", "Edition"),
    ("QualityModifierSpecification", "Quality Modifier"),
    ("YearSpecification", "Year"),
    INDEXER_IMPLEMENTATION,
];

/// Radarr's `QualitySource` members.
const MOVIE_SOURCES: [&str; 10] = [
    "UNKNOWN",
    "CAM",
    "TELESYNC",
    "TELECINE",
    "WORKPRINT",
    "DVD",
    "TV",
    "WEBDL",
    "WEBRIP",
    "BLURAY",
];

/// Radarr's `Modifier` members.
const MODIFIERS: [&str; 6] = ["NONE", "REGIONAL", "SCREENER", "RAWHD", "BRDISK", "REMUX"];

/// Radarr's `IndexerFlags` members, by value.
const MOVIE_INDEXER_FLAGS: [(i32, &str); 12] = [
    (1, "G_Freeleech"),
    (2, "G_Halfleech"),
    (4, "G_DoubleUpload"),
    (8, "PTP_Golden"),
    (16, "PTP_Approved"),
    (32, "G_Internal"),
    (64, "AHD_Internal"),
    (128, "G_Scene"),
    (256, "G_Freeleech75"),
    (512, "G_Freeleech25"),
    (1024, "AHD_UserRelease"),
    (2048, "Nuked"),
];

/// Upstream's implementations in `schema` order (`Order`).
pub const IMPLEMENTATIONS: [(&str, &str); 8] = [
    ("ReleaseTitleSpecification", "Release Title"),
    ("LanguageSpecification", "Language"),
    ("IndexerFlagSpecification", "Indexer Flag"),
    ("SourceSpecification", "Source"),
    ("ResolutionSpecification", "Resolution"),
    ("SizeSpecification", "Size"),
    ("ReleaseGroupSpecification", "Release Group"),
    ("ReleaseTypeSpecification", "Release Type"),
];

const SOURCES: [&str; 8] = [
    "Unknown",
    "Television",
    "TelevisionRaw",
    "Web",
    "WebRip",
    "DVD",
    "Bluray",
    "BlurayRaw",
];
const RESOLUTIONS: [(i32, &str); 8] = [
    (0, "Unknown"),
    (360, "R360p"),
    (480, "R480p"),
    (540, "R540p"),
    (576, "R576p"),
    (720, "R720p"),
    (1080, "R1080p"),
    (2160, "R2160p"),
];
/// Upstream's `IndexerFlags` members, by value.
const INDEXER_FLAGS: [(i32, &str); 9] = [
    (1, "Freeleech"),
    (2, "Halfleech"),
    (4, "DoubleUpload"),
    (8, "Internal"),
    (16, "Scene"),
    (32, "Freeleech75"),
    (64, "Freeleech25"),
    (128, "Nuked"),
    (256, "Subtitles"),
];

/// Lidarr's `IndexerFlags` members, by value: the shows' first seven.
const MUSIC_INDEXER_FLAGS: [(i32, &str); 7] = [
    (1, "Freeleech"),
    (2, "Halfleech"),
    (4, "DoubleUpload"),
    (8, "Internal"),
    (16, "Scene"),
    (32, "Freeleech75"),
    (64, "Freeleech25"),
];

/// Lidarr's one built-in preset (its `GetPresets`); the shows' and
/// movies' schemas offer all of [`PRESETS`].
pub const MUSIC_PRESET: &str = "Preferred Words";

const RELEASE_TYPES: [&str; 5] = [
    "Unknown",
    "Single Episode",
    "Multi-Episode",
    "Season Pack",
    "Multi-Season Pack",
];

/// A condition with upstream's flags.
#[derive(Debug, Clone, PartialEq)]
pub struct Specification {
    pub name: String,
    pub negate: bool,
    pub required: bool,
    pub condition: Condition,
}

/// A custom format.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomFormat {
    pub id: i32,
    pub name: String,
    pub include_when_renaming: bool,
    pub specifications: Vec<Specification>,
}

/// What a format is tested against (upstream's `CustomFormatInput`).
#[derive(Debug, Clone, Copy, Default)]
pub struct FormatInput<'a> {
    pub release_title: Option<&'a str>,
    /// A file's name, also tested by release title conditions.
    pub filename: Option<&'a str>,
    pub release_group: Option<&'a str>,
    pub source: Option<QualitySource>,
    pub resolution: i32,
    /// Bytes.
    pub size: i64,
    pub release_type: Option<ReleaseType>,
    /// The release's or file's languages, as aggregated.
    pub languages: &'a [Language],
    /// The series' original language, when the series is known (upstream
    /// resolves the `Original` condition only then).
    pub original_language: Option<Language>,
    /// `IndexerFlags` bits.
    pub indexer_flags: i32,
    /// The release's indexer, or the one a file was grabbed from (D191).
    pub indexer: Option<&'a str>,
    /// A movie release's or file's own parts; its conditions then read
    /// these instead of the shows' source and languages (D133).
    pub movie: Option<MovieFormatInput<'a>>,
}

/// What Radarr's conditions read beyond the shows' (its
/// `CustomFormatInput.MovieInfo` and `Movie`): numbers in Radarr's enums.
#[derive(Debug, Clone, Copy, Default)]
pub struct MovieFormatInput<'a> {
    /// Radarr's `Source`: 0 unknown to 9 bluray.
    pub source: i32,
    /// Radarr's `Modifier`: 0 none to 5 remux.
    pub modifier: i32,
    pub edition: Option<&'a str>,
    /// The parsed year, else the movie's (Radarr's `YearSpecification`).
    pub year: Option<i32>,
    /// Radarr's language ids, as aggregated.
    pub languages: &'a [i32],
    /// The movie's original language id, when the movie is known.
    pub original_language: Option<i32>,
}

impl<'a> FormatInput<'a> {
    /// A release as the parser read it (upstream's `ParseCustomFormat` for a
    /// remote episode); `size` in bytes, 0 when unknown.
    #[must_use]
    pub fn from_parsed(parsed: &'a ParsedEpisodeInfo, size: i64) -> Self {
        Self {
            release_title: Some(parsed.release_title.as_str()),
            filename: None,
            release_group: parsed.release_group.as_deref(),
            source: Some(parsed.quality.quality.source),
            resolution: parsed.quality.quality.resolution,
            size,
            release_type: Some(parsed.release_type()),
            languages: &parsed.languages,
            original_language: None,
            indexer_flags: 0,
            indexer: None,
            movie: None,
        }
    }

    /// A movie release as Radarr's parser read it (Radarr's
    /// `ParseCustomFormat` for a remote movie): `languages` are Radarr's ids
    /// as aggregated, `movie_year` and `original_language` the movie's.
    #[must_use]
    pub fn from_movie(
        parsed: &'a ParsedMovieInfo,
        size: i64,
        languages: &'a [i32],
        movie_year: Option<i32>,
        original_language: Option<i32>,
    ) -> Self {
        Self {
            // Radarr's `ReleaseTitleSpecification` reads the simple title.
            release_title: Some(parsed.simple_release_title.as_str()),
            release_group: parsed.release_group.as_deref(),
            resolution: parsed.quality.quality.resolution,
            size,
            movie: Some(MovieFormatInput {
                source: movie_source_number(parsed.quality.quality.source),
                modifier: modifier_number(parsed.quality.quality.modifier),
                edition: Some(parsed.edition.as_str()),
                year: Some(parsed.year).filter(|year| *year > 0).or(movie_year),
                languages,
                original_language,
            }),
            ..Self::default()
        }
    }
}

/// Radarr's `Source` numbers.
#[must_use]
pub fn movie_source_number(source: MovieQualitySource) -> i32 {
    match source {
        MovieQualitySource::Unknown => 0,
        MovieQualitySource::Cam => 1,
        MovieQualitySource::Telesync => 2,
        MovieQualitySource::Telecine => 3,
        MovieQualitySource::Workprint => 4,
        MovieQualitySource::Dvd => 5,
        MovieQualitySource::Tv => 6,
        MovieQualitySource::Webdl => 7,
        MovieQualitySource::Webrip => 8,
        MovieQualitySource::Bluray => 9,
    }
}

/// Radarr's `Modifier` numbers.
#[must_use]
pub fn modifier_number(modifier: Modifier) -> i32 {
    match modifier {
        Modifier::None => 0,
        Modifier::Regional => 1,
        Modifier::Screener => 2,
        Modifier::Rawhd => 3,
        Modifier::Brdisk => 4,
        Modifier::Remux => 5,
    }
}

fn source_number(source: QualitySource) -> i32 {
    match source {
        QualitySource::Unknown => 0,
        QualitySource::Television => 1,
        QualitySource::TelevisionRaw => 2,
        QualitySource::Web => 3,
        QualitySource::WebRip => 4,
        QualitySource::Dvd => 5,
        QualitySource::Bluray => 6,
        QualitySource::BlurayRaw => 7,
    }
}

fn release_type_number(release_type: ReleaseType) -> i32 {
    match release_type {
        ReleaseType::Unknown => 0,
        ReleaseType::SingleEpisode => 1,
        ReleaseType::MultiEpisode => 2,
        ReleaseType::SeasonPack => 3,
        ReleaseType::MultiSeasonPack => 4,
    }
}

/// Upstream's `Gigabytes()`: a double times 1024³, truncated.
#[expect(clippy::cast_possible_truncation, reason = "sizes in GB fit an i64")]
fn gigabytes(value: f64) -> i64 {
    (value * 1024.0 * 1024.0 * 1024.0) as i64
}

impl Specification {
    fn kind(&self) -> usize {
        match self.condition {
            Condition::ReleaseTitle(_) => 0,
            Condition::Language { .. } => 1,
            Condition::IndexerFlag(_) => 2,
            Condition::Source(_) => 3,
            Condition::Resolution(_) => 4,
            Condition::Size { .. } => 5,
            Condition::ReleaseGroup(_) => 6,
            Condition::ReleaseType(_) => 7,
            Condition::Edition(_) => 8,
            Condition::QualityModifier(_) => 9,
            Condition::Year { .. } => 10,
            Condition::Indexer(_) => 11,
        }
    }

    /// `IsSatisfiedBy`: the condition, negated when asked.
    #[must_use]
    pub fn is_satisfied_by(&self, input: &FormatInput<'_>) -> bool {
        let matched = match &self.condition {
            Condition::ReleaseTitle(pattern) => {
                pattern.matches(input.release_title) || pattern.matches(input.filename)
            }
            Condition::ReleaseGroup(pattern) => pattern.matches(input.release_group),
            Condition::Source(value) => match input.movie {
                Some(movie) => movie.source == *value,
                None => input.source.map_or(0, source_number) == *value,
            },
            Condition::Resolution(value) => input.resolution == *value,
            Condition::Size { min, max } => {
                input.size > gigabytes(*min) && input.size <= gigabytes(*max)
            }
            Condition::ReleaseType(value) => {
                input.release_type.map_or(0, release_type_number) == *value
            }
            Condition::Language { value, except } if input.movie.is_some() => {
                let movie = input.movie.unwrap_or_default();
                // Radarr's: `Original` is the movie's language when known.
                let compared = match movie.original_language {
                    Some(original) if *value == Language::ORIGINAL.id && original != 0 => original,
                    _ => *value,
                };
                if *except {
                    movie.languages.iter().any(|id| *id != compared)
                } else {
                    movie.languages.contains(&compared)
                }
            }
            Condition::Language { value, except } => {
                // `Original` is the series' language when that is known.
                let compared = match input.original_language {
                    Some(original)
                        if *value == Language::ORIGINAL.id && original != Language::UNKNOWN =>
                    {
                        original.id
                    }
                    _ => *value,
                };
                if *except {
                    input
                        .languages
                        .iter()
                        .any(|language| language.id != compared)
                } else {
                    input
                        .languages
                        .iter()
                        .any(|language| language.id == compared)
                }
            }
            Condition::IndexerFlag(flag) => input.indexer_flags & flag == *flag,
            // Radarr's own conditions; never on a show's release.
            Condition::Edition(pattern) => input
                .movie
                .is_some_and(|movie| pattern.matches(movie.edition)),
            Condition::QualityModifier(value) => {
                input.movie.map_or(0, |movie| movie.modifier) == *value
            }
            Condition::Year { min, max } => input
                .movie
                .and_then(|movie| movie.year)
                .is_some_and(|year| year >= *min && year <= *max),
            Condition::Indexer(pattern) => pattern.matches(input.indexer),
        };
        matched != self.negate
    }

    #[must_use]
    pub fn implementation(&self) -> (&'static str, &'static str) {
        let kind = self.kind();
        IMPLEMENTATIONS
            .get(kind)
            .or_else(|| EXTRA_IMPLEMENTATIONS.get(kind - IMPLEMENTATIONS.len()))
            .copied()
            .unwrap_or(("", ""))
    }
}

impl CustomFormat {
    /// Upstream's rule: per kind of condition, a required one failing or
    /// none matching fails the kind; the format matches when no kind fails.
    #[must_use]
    pub fn matches(&self, input: &FormatInput<'_>) -> bool {
        (0..IMPLEMENTATIONS.len() + EXTRA_IMPLEMENTATIONS.len()).all(|kind| {
            let group: Vec<(&Specification, bool)> = self
                .specifications
                .iter()
                .filter(|specification| specification.kind() == kind)
                .map(|specification| (specification, specification.is_satisfied_by(input)))
                .collect();
            group.is_empty()
                || !(group
                    .iter()
                    .any(|(specification, matched)| specification.required && !matched)
                    || group.iter().all(|(_, matched)| !matched))
        })
    }
}

/// The formats `input` matches, by name (upstream's order).
#[must_use]
pub fn matching_formats<'a>(
    formats: &'a [CustomFormat],
    input: &FormatInput<'_>,
) -> Vec<&'a CustomFormat> {
    let mut matched: Vec<&CustomFormat> = formats
        .iter()
        .filter(|format| format.matches(input))
        .collect();
    matched.sort_by(|a, b| a.name.cmp(&b.name));
    matched
}

/// The stored and API shape of a condition: upstream's schema without the
/// field metadata, `fields` by name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredSpecification {
    pub name: String,
    pub implementation: String,
    #[serde(default)]
    pub negate: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub fields: Map<String, Value>,
}

fn int_field(fields: &Map<String, Value>, name: &str) -> Result<i32, String> {
    let value = fields.get(name).unwrap_or(&Value::Null);
    match value {
        Value::Null => Ok(0),
        Value::Number(number) => number
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .ok_or_else(|| format!("Invalid value for {name}: {number}")),
        Value::String(text) => text
            .trim()
            .parse()
            .map_err(|_| format!("Invalid value for {name}: {text}")),
        other => Err(format!("Invalid value for {name}: {other}")),
    }
}

fn float_field(fields: &Map<String, Value>, name: &str) -> Result<f64, String> {
    match fields.get(name).unwrap_or(&Value::Null) {
        Value::Null => Ok(0.0),
        Value::Number(number) => number
            .as_f64()
            .ok_or_else(|| format!("Invalid value for {name}: {number}")),
        Value::String(text) => text
            .trim()
            .parse()
            .map_err(|_| format!("Invalid value for {name}: {text}")),
        other => Err(format!("Invalid value for {name}: {other}")),
    }
}

impl StoredSpecification {
    /// The shows' condition, checked by Sonarr's validators.
    ///
    /// # Errors
    /// Upstream's message for the first rule that fails.
    pub fn to_specification(&self) -> Result<Specification, String> {
        self.to_specification_in(Library::Series)
    }

    /// The condition in `library`, checked by its upstream's validators.
    ///
    /// # Errors
    /// Upstream's message for the first rule that fails, or an
    /// implementation the library doesn't have.
    pub fn to_specification_in(&self, library: Library) -> Result<Specification, String> {
        if !library
            .implementations()
            .iter()
            .any(|(implementation, _)| *implementation == self.implementation)
        {
            return Err(format!(
                "{} is not a valid specification implementation",
                self.implementation
            ));
        }
        let movies = library == Library::Movies;
        let fields = &self.fields;
        let pattern = || {
            let raw = fields
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Pattern::new(raw)
        };
        let condition = match self.implementation.as_str() {
            "ReleaseTitleSpecification" => Condition::ReleaseTitle(pattern()?),
            "ReleaseGroupSpecification" => Condition::ReleaseGroup(pattern()?),
            "EditionSpecification" => Condition::Edition(pattern()?),
            "IndexerSpecification" => Condition::Indexer(pattern()?),
            "QualityModifierSpecification" => {
                let value = int_field(fields, "value")?;
                if !(0..6).contains(&value) {
                    return Err(format!("Invalid quality modifier condition value: {value}"));
                }
                Condition::QualityModifier(value)
            }
            "YearSpecification" => {
                let min = int_field(fields, "min")?;
                let max = int_field(fields, "max")?;
                if min == 0 {
                    return Err("'Min' must not be empty.".to_owned());
                }
                if min < 0 {
                    return Err("'Min' must be greater than '0'.".to_owned());
                }
                if max == 0 {
                    return Err("'Max' must not be empty.".to_owned());
                }
                if max < min {
                    return Err(format!("'Max' must be greater than or equal to '{min}'."));
                }
                Condition::Year { min, max }
            }
            "SourceSpecification" => {
                let value = int_field(fields, "value")?;
                let sources = if movies {
                    MOVIE_SOURCES.len()
                } else {
                    SOURCES.len()
                };
                if !(0..i32::try_from(sources).unwrap_or(0)).contains(&value) {
                    return Err(format!("Invalid source condition value: {value}"));
                }
                Condition::Source(value)
            }
            "ResolutionSpecification" => {
                let value = int_field(fields, "value")?;
                if !RESOLUTIONS.iter().any(|(lines, _)| *lines == value) {
                    return Err(format!("Invalid resolution condition value: {value}"));
                }
                Condition::Resolution(value)
            }
            "SizeSpecification" => {
                let min = float_field(fields, "min")?;
                let max = float_field(fields, "max")?;
                if min < 0.0 {
                    return Err("'Min' must be greater than or equal to '0'.".to_owned());
                }
                if max <= min {
                    return Err(format!("'Max' must be greater than '{min}'."));
                }
                Condition::Size { min, max }
            }
            "ReleaseTypeSpecification" => {
                let value = int_field(fields, "value")?;
                if !(0..5).contains(&value) {
                    return Err(format!("Invalid release type condition value: {value}"));
                }
                Condition::ReleaseType(value)
            }
            "LanguageSpecification" => {
                let value = int_field(fields, "value")?;
                // Radarr's ids differ from Sonarr's from 26 on and go further.
                let known = if movies {
                    MovieLanguage::by_id(value).is_some()
                } else {
                    Language::by_id(value).is_some()
                };
                if !known {
                    return Err(format!("Invalid Language condition value: {value}"));
                }
                let except = match fields.get("exceptLanguage") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(except)) => *except,
                    Some(Value::String(text)) => text.trim().eq_ignore_ascii_case("true"),
                    Some(other) => {
                        return Err(format!("Invalid value for exceptLanguage: {other}"));
                    }
                };
                Condition::Language { value, except }
            }
            "IndexerFlagSpecification" => {
                let value = int_field(fields, "value")?;
                if value == 0 {
                    return Err("'Value' must not be empty.".to_owned());
                }
                let flags: &[(i32, &str)] = match library {
                    Library::Series => &INDEXER_FLAGS,
                    Library::Movies => &MOVIE_INDEXER_FLAGS,
                    Library::Music => &MUSIC_INDEXER_FLAGS,
                };
                if !flags.iter().any(|(flag, _)| *flag == value) {
                    return Err(format!("Invalid indexer flag condition value: {value}"));
                }
                Condition::IndexerFlag(value)
            }
            other => {
                return Err(format!(
                    "{other} is not a valid specification implementation"
                ));
            }
        };
        Ok(Specification {
            name: self.name.clone(),
            negate: self.negate,
            required: self.required,
            condition,
        })
    }
}

impl From<&Specification> for StoredSpecification {
    fn from(specification: &Specification) -> Self {
        let fields = match &specification.condition {
            Condition::ReleaseTitle(pattern)
            | Condition::ReleaseGroup(pattern)
            | Condition::Edition(pattern)
            | Condition::Indexer(pattern) => {
                json!({ "value": pattern.raw() })
            }
            Condition::Source(value)
            | Condition::Resolution(value)
            | Condition::ReleaseType(value)
            | Condition::IndexerFlag(value)
            | Condition::QualityModifier(value) => json!({ "value": value }),
            Condition::Year { min, max } => json!({ "min": min, "max": max }),
            Condition::Language { value, except } => {
                json!({ "value": value, "exceptLanguage": except })
            }
            Condition::Size { min, max } => json!({ "min": min, "max": max }),
        };
        Self {
            name: specification.name.clone(),
            implementation: specification.implementation().0.to_owned(),
            negate: specification.negate,
            required: specification.required,
            fields: fields.as_object().cloned().unwrap_or_default(),
        }
    }
}

/// One field of an implementation's schema: name, label, type, unit and
/// the select options (value, name) where it has them.
pub struct FieldShape {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: &'static str,
    pub unit: Option<&'static str>,
    pub help_text: Option<&'static str>,
    pub options: Vec<(i32, String)>,
}

/// Radarr's field definitions for an implementation: the shows' where they
/// are the same, Radarr's own values for source, languages and indexer
/// flags, and the movie-only conditions.
#[must_use]
pub fn movie_fields_of(implementation: &str) -> Vec<FieldShape> {
    let select = |label: &'static str, options: Vec<(i32, String)>| FieldShape {
        name: "value",
        label,
        kind: "select",
        unit: None,
        help_text: None,
        options,
    };
    let year = |name: &'static str, label: &'static str| FieldShape {
        name,
        label,
        kind: "number",
        unit: None,
        help_text: None,
        options: Vec::new(),
    };
    match implementation {
        "EditionSpecification" => fields_of("ReleaseTitleSpecification"),
        "SourceSpecification" => vec![select(
            "Source",
            (0..)
                .zip(MOVIE_SOURCES.iter().map(|name| (*name).to_owned()))
                .collect(),
        )],
        "QualityModifierSpecification" => vec![select(
            "Quality Modifier",
            (0..)
                .zip(MODIFIERS.iter().map(|name| (*name).to_owned()))
                .collect(),
        )],
        "IndexerFlagSpecification" => vec![select(
            "Flag",
            MOVIE_INDEXER_FLAGS
                .iter()
                .map(|(value, name)| (*value, (*name).to_owned()))
                .collect(),
        )],
        "YearSpecification" => vec![year("min", "Minimum Year"), year("max", "Maximum Year")],
        "ReleaseTypeSpecification" => Vec::new(),
        "LanguageSpecification" => language_fields(
            MovieLanguage::ALL
                .into_iter()
                .map(|language| (language.id, language.name))
                .collect(),
        ),
        other => fields_of(other),
    }
}

/// Lidarr's field definitions for an implementation: the shows', with
/// Lidarr's indexer flags.
#[must_use]
pub fn music_fields_of(implementation: &str) -> Vec<FieldShape> {
    let mut shapes = fields_of(implementation);
    if implementation == "IndexerFlagSpecification" {
        for shape in &mut shapes {
            shape.options = MUSIC_INDEXER_FLAGS
                .iter()
                .map(|(value, name)| (*value, (*name).to_owned()))
                .collect();
        }
    }
    shapes
}

/// Upstream's field definitions for an implementation (labels as its
/// English strings).
#[must_use]
pub fn fields_of(implementation: &str) -> Vec<FieldShape> {
    let select = |label: &'static str, options: Vec<(i32, String)>| FieldShape {
        name: "value",
        label,
        kind: "select",
        unit: None,
        help_text: None,
        options,
    };
    match implementation {
        "IndexerSpecification" => vec![FieldShape {
            name: "value",
            label: "Indexer",
            kind: "textbox",
            unit: None,
            help_text: Some(
                "Regular expression on the indexer's name, case insensitive: the release's indexer, or the one a file was grabbed from",
            ),
            options: Vec::new(),
        }],
        "ReleaseTitleSpecification" | "ReleaseGroupSpecification" => vec![FieldShape {
            name: "value",
            label: "Regular Expression",
            kind: "textbox",
            unit: None,
            help_text: Some("Custom Format RegEx is Case Insensitive"),
            options: Vec::new(),
        }],
        "SourceSpecification" => vec![select(
            "Source",
            (0..)
                .zip(SOURCES.iter().map(|name| (*name).to_owned()))
                .collect(),
        )],
        "ResolutionSpecification" => vec![select(
            "Resolution",
            RESOLUTIONS
                .iter()
                .map(|(lines, name)| (*lines, (*name).to_owned()))
                .collect(),
        )],
        "ReleaseTypeSpecification" => vec![select(
            "Release Type",
            (0..)
                .zip(RELEASE_TYPES.iter().map(|name| (*name).to_owned()))
                .collect(),
        )],
        "LanguageSpecification" => language_fields(
            Language::ALL
                .into_iter()
                .map(|language| (language.id, language.name))
                .collect(),
        ),
        "IndexerFlagSpecification" => vec![select(
            "Flag",
            INDEXER_FLAGS
                .iter()
                .map(|(value, name)| (*value, (*name).to_owned()))
                .collect(),
        )],
        "SizeSpecification" => vec![
            FieldShape {
                name: "min",
                label: "Minimum Size",
                kind: "number",
                unit: Some("GB"),
                help_text: Some("Release must be greater than this size"),
                options: Vec::new(),
            },
            FieldShape {
                name: "max",
                label: "Maximum Size",
                kind: "number",
                unit: Some("GB"),
                help_text: Some("Release must be less than or equal to this size"),
                options: Vec::new(),
            },
        ],
        _ => Vec::new(),
    }
}

/// The language condition's fields over `languages` (id, name), Sonarr's
/// or Radarr's. Upstream's `LanguageFieldConverter` order: the ids up to 0
/// (Radarr's Any, Original, Unknown) first, then by name.
fn language_fields(mut languages: Vec<(i32, &'static str)>) -> Vec<FieldShape> {
    languages.sort_by(|a, b| (a.0 > 0).cmp(&(b.0 > 0)).then(a.1.cmp(b.1)));
    vec![
        FieldShape {
            name: "value",
            label: "Language",
            kind: "select",
            unit: None,
            help_text: None,
            options: languages
                .into_iter()
                .map(|(id, name)| (id, name.to_owned()))
                .collect(),
        },
        FieldShape {
            name: "exceptLanguage",
            label: "Except Language",
            kind: "checkbox",
            unit: None,
            help_text: Some("Matches if any language other than the selected language is present"),
            options: Vec::new(),
        },
    ]
}

/// Upstream's built-in presets (release title patterns).
pub const PRESETS: [(&str, &str); 6] = [
    ("x264", r"(x|h)\.?264"),
    ("x265", r"(((x|h)\.?265)|(HEVC))"),
    ("Simple Hardcoded Subs", r"subs?"),
    (
        "Hardcoded Subs",
        r"\b(?<hcsub>(\w+SUBS?)\b)|(?<hc>(HC|SUBBED))\b",
    ),
    (
        "Surround Sound",
        r"DTS.?(HD|ES|X(?!\D))|TRUEHD|ATMOS|DD(\+|P).?([5-9])|EAC3.?([5-9])",
    ),
    ("Preferred Words", r"\b(SPARKS|Framestor)\b"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, condition: Condition, negate: bool, required: bool) -> Specification {
        Specification {
            name: name.to_owned(),
            negate,
            required,
            condition,
        }
    }

    fn format(specifications: Vec<Specification>) -> CustomFormat {
        CustomFormat {
            id: 1,
            name: "Test".to_owned(),
            include_when_renaming: false,
            specifications,
        }
    }

    fn group(pattern: &str) -> Condition {
        Condition::ReleaseGroup(Pattern::new(pattern).expect("pattern"))
    }

    fn title(pattern: &str) -> Condition {
        Condition::ReleaseTitle(Pattern::new(pattern).expect("pattern"))
    }

    fn input<'a>(release_title: &'a str, release_group: Option<&'a str>) -> FormatInput<'a> {
        FormatInput {
            release_title: Some(release_title),
            release_group,
            source: Some(QualitySource::Web),
            resolution: 1080,
            size: 2 * 1024 * 1024 * 1024,
            release_type: Some(ReleaseType::SingleEpisode),
            ..FormatInput::default()
        }
    }

    #[test]
    fn movie_conditions_are_radarrs() {
        let movie = |implementation: &str, fields: Value| {
            StoredSpecification {
                name: "c".to_owned(),
                implementation: implementation.to_owned(),
                negate: false,
                required: false,
                fields: fields.as_object().cloned().unwrap_or_default(),
            }
            .to_specification_in(Library::Movies)
        };
        assert_eq!(
            movie("YearSpecification", json!({"min": 1990, "max": 1999}))
                .unwrap()
                .condition,
            Condition::Year {
                min: 1990,
                max: 1999
            }
        );
        assert_eq!(
            movie("YearSpecification", json!({"min": 2000, "max": 1999})).unwrap_err(),
            "'Max' must be greater than or equal to '2000'."
        );
        assert_eq!(
            movie("QualityModifierSpecification", json!({"value": 6})).unwrap_err(),
            "Invalid quality modifier condition value: 6"
        );
        assert!(
            movie("SourceSpecification", json!({"value": 9})).is_ok(),
            "BLURAY"
        );
        assert!(
            stored("SourceSpecification", json!({"value": 9})).is_err(),
            "the shows' sources stop at 7"
        );
        assert!(
            movie("IndexerFlagSpecification", json!({"value": 2048})).is_ok(),
            "Nuked"
        );
        assert_eq!(
            movie("ReleaseTypeSpecification", json!({"value": 1})).unwrap_err(),
            "ReleaseTypeSpecification is not a valid specification implementation"
        );
        assert!(
            stored("EditionSpecification", json!({"value": "IMAX"})).is_err(),
            "not a shows' condition"
        );
        let edition = movie("EditionSpecification", json!({"value": "IMAX"})).unwrap();
        assert_eq!(
            edition.implementation(),
            ("EditionSpecification", "Edition")
        );
        assert_eq!(
            StoredSpecification::from(&edition).fields["value"],
            json!("IMAX")
        );
        assert_eq!(movie_fields_of("YearSpecification").len(), 2);
        assert_eq!(
            movie_fields_of("SourceSpecification")[0].options[9].1,
            "BLURAY"
        );
        assert_eq!(Library::Movies.implementations().len(), 11);
        assert_eq!(Library::Series.implementations().len(), 9);
        assert_eq!(Library::Music.implementations().len(), 4);
    }

    fn stored(implementation: &str, fields: Value) -> Result<Specification, String> {
        StoredSpecification {
            name: "c".to_owned(),
            implementation: implementation.to_owned(),
            negate: false,
            required: false,
            fields: fields.as_object().cloned().unwrap_or_default(),
        }
        .to_specification()
    }

    #[test]
    fn the_indexer_condition_reads_the_indexer_name() {
        let format = CustomFormat {
            id: 1,
            name: "Trusted".to_owned(),
            include_when_renaming: false,
            specifications: vec![
                stored("IndexerSpecification", json!({"value": "^nzb ?geek$"})).unwrap(),
            ],
        };
        let from = |indexer: Option<&'static str>| FormatInput {
            indexer,
            ..FormatInput::default()
        };
        assert!(format.matches(&from(Some("NZB Geek"))), "case insensitive");
        assert!(
            !format.matches(&from(Some("Other"))),
            "another indexer's release does not match"
        );
        assert!(!format.matches(&from(None)), "unknown never matches");
        let stored_back = StoredSpecification::from(&format.specifications[0]);
        assert_eq!(stored_back.implementation, "IndexerSpecification");
        assert_eq!(stored_back.fields["value"], json!("^nzb ?geek$"));
        assert_eq!(fields_of("IndexerSpecification")[0].kind, "textbox");
        assert_eq!(movie_fields_of("IndexerSpecification")[0].label, "Indexer");
        assert!(
            Library::Music
                .implementations()
                .iter()
                .all(|(name, _)| *name != "IndexerSpecification"),
            "series and movies only"
        );
    }

    #[test]
    fn language_conditions_follow_upstream() {
        let japanese = [Language::JAPANESE];
        let both = [Language::JAPANESE, Language::ENGLISH];
        let with = |languages: &'static [Language], original: Option<Language>| FormatInput {
            languages,
            original_language: original,
            ..FormatInput::default()
        };
        let language = |value: i32, except: bool| Condition::Language { value, except };
        let check = |condition: Condition, negate: bool, input: &FormatInput<'_>| {
            spec("Lang", condition, negate, false).is_satisfied_by(input)
        };
        let japanese: &'static [Language] = Box::leak(Box::new(japanese));
        let both: &'static [Language] = Box::leak(Box::new(both));
        assert!(
            check(language(8, false), false, &with(japanese, None)),
            "a Japanese release matches the Japanese condition"
        );
        assert!(
            !check(language(1, false), false, &with(japanese, None)),
            "a Japanese release does not match the English condition"
        );
        assert!(
            check(language(1, false), true, &with(japanese, None)),
            "negated"
        );
        // Except: any other language present.
        assert!(
            !check(language(8, true), false, &with(japanese, None)),
            "except Japanese fails when Japanese is the only language"
        );
        assert!(
            check(language(8, true), false, &with(both, None)),
            "except Japanese holds when English is present too"
        );
        // Original resolves to the series' language, only when known.
        assert!(
            check(
                language(-2, false),
                false,
                &with(japanese, Some(Language::JAPANESE))
            ),
            "Original matches the known original language"
        );
        assert!(
            !check(language(-2, false), false, &with(japanese, None)),
            "Original never matches when the original language is unknown"
        );
        assert!(
            !check(
                language(-2, false),
                false,
                &with(japanese, Some(Language::UNKNOWN))
            ),
            "Original never matches an original language of Unknown"
        );
    }

    #[test]
    fn movie_conditions_read_the_movie_input() {
        let edition = Pattern::new("imax").expect("pattern");
        let languages = [8, 1];
        let movie = |source: i32, modifier: i32, year: Option<i32>| FormatInput {
            movie: Some(MovieFormatInput {
                source,
                modifier,
                edition: Some("IMAX Enhanced"),
                year,
                languages: &languages,
                original_language: Some(8),
            }),
            ..FormatInput::default()
        };
        let input = movie(9, 5, Some(2005));
        let check = |condition: Condition, input: &FormatInput<'_>| {
            spec("x", condition, false, false).is_satisfied_by(input)
        };
        assert!(
            check(Condition::Edition(edition.clone()), &input),
            "the IMAX pattern matches the movie's edition"
        );
        assert!(
            !check(Condition::Edition(edition), &FormatInput::default()),
            "an edition condition fails without a movie"
        );
        assert!(
            check(Condition::QualityModifier(5), &input),
            "the movie's modifier matches"
        );
        assert!(
            check(Condition::Source(9), &input),
            "the movie's source matches"
        );
        assert!(!check(Condition::Source(6), &input), "Radarr's numbers");
        assert!(
            check(
                Condition::Year {
                    min: 2000,
                    max: 2005
                },
                &input
            ),
            "2005 falls inside the year range"
        );
        assert!(
            !check(
                Condition::Year {
                    min: 2000,
                    max: 2005
                },
                &movie(9, 5, None)
            ),
            "a movie without a year fails a year range"
        );
        assert!(
            check(
                Condition::Language {
                    value: -2,
                    except: false
                },
                &input
            ),
            "Original matches the movie's original language"
        );
        assert!(
            check(
                Condition::Language {
                    value: 8,
                    except: true
                },
                &input
            ),
            "except Japanese holds with English present"
        );
        assert!(
            !check(
                Condition::Language {
                    value: 3,
                    except: false
                },
                &input
            ),
            "a language the movie lacks does not match"
        );
    }

    #[test]
    fn movie_languages_are_radarrs() {
        let language = |library: Library, value: i32| {
            StoredSpecification {
                name: "l".to_owned(),
                implementation: "LanguageSpecification".to_owned(),
                negate: false,
                required: false,
                fields: json!({"value": value, "exceptLanguage": false})
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            }
            .to_specification_in(library)
        };
        // Mongolian and Any are Radarr's only; 59 is no one's.
        for value in [MovieLanguage::MONGOLIAN.id, MovieLanguage::ANY.id] {
            assert!(
                language(Library::Movies, value).is_ok(),
                "Radarr's language {value}"
            );
            assert_eq!(
                language(Library::Series, value).unwrap_err(),
                format!("Invalid Language condition value: {value}"),
                "not Sonarr's"
            );
        }
        assert_eq!(
            language(Library::Movies, 59).unwrap_err(),
            "Invalid Language condition value: 59"
        );
        // Every stored Sonarr id still loads as a movie condition.
        for known in Language::ALL {
            assert!(
                language(Library::Movies, known.id).is_ok(),
                "id {} is Radarr's too",
                known.id
            );
        }

        let mongolian = language(Library::Movies, MovieLanguage::MONGOLIAN.id).unwrap();
        let languages = [MovieLanguage::MONGOLIAN.id];
        let input = FormatInput {
            movie: Some(MovieFormatInput {
                languages: &languages,
                ..MovieFormatInput::default()
            }),
            ..FormatInput::default()
        };
        assert!(
            mongolian.is_satisfied_by(&input),
            "compared with the release's Radarr ids"
        );

        let movie_fields = movie_fields_of("LanguageSpecification");
        assert_eq!(movie_fields[1].name, "exceptLanguage");
        let options = &movie_fields[0].options;
        assert_eq!(options.len(), MovieLanguage::ALL.len());
        assert_eq!(
            options[..3],
            [
                (-1, "Any".to_owned()),
                (-2, "Original".to_owned()),
                (0, "Unknown".to_owned())
            ]
        );
        assert!(
            options.contains(&(45, "Telugu".to_owned())),
            "Radarr's 45: {options:?}"
        );
        let series_options = &fields_of("LanguageSpecification")[0].options;
        assert_eq!(series_options.len(), Language::ALL.len());
        assert!(
            series_options.contains(&(45, "Macedonian".to_owned())),
            "Sonarr's 45: {series_options:?}"
        );
    }

    #[test]
    fn music_flags_are_lidarrs() {
        let flag = |value: i32| {
            StoredSpecification {
                name: "f".to_owned(),
                implementation: "IndexerFlagSpecification".to_owned(),
                negate: false,
                required: false,
                fields: json!({"value": value}).as_object().unwrap().clone(),
            }
            .to_specification_in(Library::Music)
            .map(|_| ())
        };
        assert!(flag(64).is_ok(), "64 is a valid Lidarr indexer flag");
        assert_eq!(
            flag(128),
            Err("Invalid indexer flag condition value: 128".to_owned()),
            "Nuked is Sonarr's, not Lidarr's"
        );
        let options = &music_fields_of("IndexerFlagSpecification")[0].options;
        assert_eq!(options.len(), 7);
        assert_eq!(options[6], (64, "Freeleech25".to_owned()));
        assert_eq!(music_fields_of("SizeSpecification").len(), 2);
    }

    #[test]
    fn indexer_flags_test_one_bit() {
        let input = FormatInput {
            indexer_flags: 1 | 8,
            ..FormatInput::default()
        };
        assert!(
            spec("FL", Condition::IndexerFlag(1), false, false).is_satisfied_by(&input),
            "the freeleech bit is set"
        );
        assert!(
            spec("Int", Condition::IndexerFlag(8), false, false).is_satisfied_by(&input),
            "the internal bit is set"
        );
        assert!(
            !spec("Scene", Condition::IndexerFlag(16), false, false).is_satisfied_by(&input),
            "the scene bit is not set"
        );
    }

    #[test]
    fn new_conditions_validate_as_upstream() {
        assert_eq!(
            stored("LanguageSpecification", json!({"value": 999})).unwrap_err(),
            "Invalid Language condition value: 999"
        );
        assert_eq!(
            stored(
                "LanguageSpecification",
                json!({"value": -2, "exceptLanguage": true})
            )
            .unwrap()
            .condition,
            Condition::Language {
                value: -2,
                except: true
            }
        );
        assert_eq!(
            stored("IndexerFlagSpecification", json!({"value": 0})).unwrap_err(),
            "'Value' must not be empty."
        );
        assert_eq!(
            stored("IndexerFlagSpecification", json!({"value": 3})).unwrap_err(),
            "Invalid indexer flag condition value: 3"
        );
        let flag = stored("IndexerFlagSpecification", json!({"value": 256})).unwrap();
        assert_eq!(StoredSpecification::from(&flag).fields["value"], 256);
        let options = &fields_of("LanguageSpecification")[0].options;
        assert_eq!(options[0], (-2, "Original".to_owned()));
        assert_eq!(options[1], (0, "Unknown".to_owned()));
        assert_eq!(options[2].1, "Arabic");
    }

    #[test]
    fn group_patterns_are_case_insensitive_dotnet_regexes() {
        let preferred = format(vec![spec("Groups", group(r"^(NTb|FLUX)$"), false, false)]);
        assert!(
            preferred.matches(&input("Show.S01E01.1080p.WEB-DL-ntb", Some("ntb"))),
            "the group pattern ignores case"
        );
        assert!(
            !preferred.matches(&input("Show.S01E01.1080p.WEB-DL-NTbX", Some("NTbX"))),
            "an anchored pattern rejects a longer group"
        );
        assert!(
            !preferred.matches(&input("Show.S01E01.1080p.WEB-DL", None)),
            "no group"
        );
        let lookahead = format(vec![spec("x", title(r"DTS.?X(?!\D)"), false, false)]);
        assert!(
            lookahead.matches(&input("Show.DTS-X7.1", None)),
            "a .NET negative lookahead compiles and matches"
        );
    }

    #[test]
    fn any_of_a_kind_all_kinds_required_and_negated() {
        let either = format(vec![
            spec("a", group("^A$"), false, false),
            spec("b", group("^B$"), false, false),
        ]);
        assert!(
            either.matches(&input("t", Some("B"))),
            "one of a kind is enough"
        );
        let both_kinds = format(vec![
            spec("a", group("^A$"), false, false),
            spec("web", Condition::Source(3), false, false),
        ]);
        assert!(
            both_kinds.matches(&input("t", Some("A"))),
            "a release from group A on the web satisfies both kinds"
        );
        assert!(
            !both_kinds.matches(&input("t", Some("C"))),
            "every kind must match"
        );
        let required = format(vec![
            spec("a", group("^A$"), false, false),
            spec("b", group("^B$"), false, true),
        ]);
        assert!(
            !required.matches(&input("t", Some("A"))),
            "a required one failed"
        );
        let not_hdtv = format(vec![spec("x", Condition::Source(1), true, false)]);
        assert!(
            not_hdtv.matches(&input("t", None)),
            "negated: not television"
        );
    }

    #[test]
    fn sizes_and_types() {
        let small = format(vec![spec(
            "s",
            Condition::Size { min: 1.0, max: 2.0 },
            false,
            false,
        )]);
        assert!(small.matches(&input("t", None)), "2 GB is at most 2 GB");
        let pack = format(vec![spec("p", Condition::ReleaseType(3), false, false)]);
        assert!(
            !pack.matches(&input("t", None)),
            "a single episode is not a season pack"
        );
        let resolution = format(vec![spec("r", Condition::Resolution(1080), false, false)]);
        assert!(
            resolution.matches(&input("t", None)),
            "a 1080p release matches the 1080p condition"
        );
    }

    #[test]
    fn stored_shape_round_trips_and_is_validated() {
        let original = spec("Groups", group("^NTb$"), true, true);
        let stored = StoredSpecification::from(&original);
        assert_eq!(stored.implementation, "ReleaseGroupSpecification");
        assert_eq!(stored.fields["value"], "^NTb$");
        assert_eq!(stored.to_specification(), Ok(original));
        let empty = StoredSpecification {
            name: "x".to_owned(),
            implementation: "ReleaseTitleSpecification".to_owned(),
            negate: false,
            required: false,
            fields: Map::new(),
        };
        assert_eq!(
            empty.to_specification(),
            Err("Regex Pattern must not be empty".to_owned())
        );
        let broken = StoredSpecification {
            fields: json!({"value": "("})
                .as_object()
                .cloned()
                .unwrap_or_default(),
            ..empty.clone()
        };
        assert!(
            broken.to_specification().is_err(),
            "an invalid regex is refused when stored"
        );
        let unknown = StoredSpecification {
            implementation: "MediaInfoSpecification".to_owned(),
            ..empty
        };
        assert_eq!(
            unknown.to_specification(),
            Err("MediaInfoSpecification is not a valid specification implementation".to_owned())
        );
        for (_, pattern) in PRESETS {
            assert!(Pattern::new(pattern).is_ok(), "{pattern}");
        }
    }
}

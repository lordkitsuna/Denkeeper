//! Upstream's `FileNameValidation` rules and `FileNameValidationService`:
//! what a format must hold, and that its samples parse back.

use std::sync::LazyLock;

use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::title_parser;
use denkeeper_parser::upstream_regex::{Options, UpstreamRegex};

use crate::file_name_builder::{
    ABSOLUTE_EPISODE_PATTERN, AIR_DATE, EPISODE, SEASON, SEASON_EPISODE_PATTERN, SERIES_TITLE,
};
use crate::file_name_sample::{self, SampleResult};
use crate::naming_config::{ColonReplacement, NamingConfig};
use crate::title_forms;

static SEASON_FOLDER: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"(\{season(\:\d+)?\})", Options::IGNORE_CASE));
static ORIGINAL_TOKEN: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(\{original[- ._](?:title|filename)\})",
        Options::IGNORE_CASE,
    )
});

/// Which format a rule checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatKind {
    StandardEpisode,
    DailyEpisode,
    AnimeEpisode,
    SeriesFolder,
    SeasonFolder,
    SpecialsFolder,
}

/// One rule's failure: FluentValidation's validator name and message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatFailure {
    pub error_code: &'static str,
    pub message: String,
}

fn failure(error_code: &'static str, message: impl Into<String>) -> FormatFailure {
    FormatFailure {
        error_code,
        message: message.into(),
    }
}

/// The failures of a format's rules, in upstream's order (every rule runs).
#[must_use]
pub fn format_failures(kind: FormatKind, value: &str, property_label: &str) -> Vec<FormatFailure> {
    let mut failures = Vec::new();
    if value.trim().is_empty() {
        failures.push(failure(
            "NotEmptyValidator",
            format!("'{property_label}' must not be empty."),
        ));
    }
    // .NET's `Path.GetInvalidPathChars()` on Linux: only NUL.
    if value.contains('\0') {
        failures.push(failure(
            "IllegalCharactersValidator",
            "Contains illegal characters: \0",
        ));
    }
    let both = SEASON.is_match(value) && EPISODE.is_match(value);
    let original = ORIGINAL_TOKEN.is_match(value);
    let season_episode = SEASON_EPISODE_PATTERN.is_match(value);
    match kind {
        FormatKind::StandardEpisode if !(season_episode || both || original) => {
            failures.push(failure(
                "ValidStandardEpisodeFormatValidator",
                "Must contain season and episode numbers OR Original Title",
            ))
        }
        FormatKind::DailyEpisode
            if !(season_episode || both || AIR_DATE.is_match(value) || original) =>
        {
            failures.push(failure(
                "ValidDailyEpisodeFormatValidator",
                "Must contain Air Date OR Season and Episode OR Original Title",
            ));
        }
        FormatKind::AnimeEpisode
            if !(season_episode
                || both
                || ABSOLUTE_EPISODE_PATTERN.is_match(value)
                || original) =>
        {
            failures.push(failure(
                "ValidAnimeEpisodeFormatValidator",
                "Must contain Absolute Episode number OR Season and Episode OR Original Title",
            ));
        }
        FormatKind::SeriesFolder if !SERIES_TITLE.is_match(value) => {
            failures.push(failure(
                "RegularExpressionValidator",
                "Must contain series title",
            ));
        }
        FormatKind::SeasonFolder if !SEASON_FOLDER.is_match(value) => {
            failures.push(failure(
                "RegularExpressionValidator",
                "Must contain season number",
            ));
        }
        FormatKind::SpecialsFolder => {
            if let Some(matched) = filtered_subfolder(value) {
                failures.push(failure(
                    "FilteredSubfolderValidator",
                    format!("Matches excluded subfolder pattern: {matched}"),
                ));
            }
        }
        _ => {}
    }
    failures
}

/// Upstream's `ValidCustomColonReplacement`: none of the characters a name
/// can't hold.
#[must_use]
pub fn custom_colon_failures(value: &str) -> Vec<FormatFailure> {
    let found: String = title_forms::ILLEGAL_COLON_CHARACTERS
        .iter()
        .filter(|bad| value.contains(**bad))
        .copied()
        .collect();
    let mut failures = Vec::new();
    if !found.is_empty() {
        failures.push(failure(
            "IllegalColonCharactersValidator",
            format!("Contains illegal characters: {found}"),
        ));
    }
    if value.contains('\0') {
        failures.push(failure(
            "IllegalCharactersValidator",
            "Contains illegal characters: \0",
        ));
    }
    failures
}

/// Upstream's `DiskScanService.FilteredSubFolderMatches` on `value/`:
/// the folders and extras a disk scan skips, joined.
fn filtered_subfolder(value: &str) -> Option<String> {
    static EXCLUDED: LazyLock<[UpstreamRegex; 3]> = LazyLock::new(|| {
        [
            UpstreamRegex::fixed(
                r"(?:\\|\/|^)(?:@eadir|\.@__thumb|plex versions|\.[^\\/]+)(?:\\|\/)",
                Options::IGNORE_CASE,
            ),
            UpstreamRegex::fixed(
                r"(?:\\|\/|^)(?:extras|extrafanart|behind the scenes|deleted scenes|featurettes|interviews|other|scenes|samples|shorts|trailers|theme[-_. ]music|backdrops)(?:\\|\/)",
                Options::IGNORE_CASE,
            ),
            UpstreamRegex::fixed(
                r"(-(trailer|other|behindthescenes|deleted|featurette|interview|scene|short)\.[^.]+$)",
                Options::IGNORE_CASE,
            ),
        ]
    });
    let subfolder = format!("{value}/");
    let mut found = String::new();
    for regex in EXCLUDED.iter() {
        for matched in regex.captures_all(&subfolder) {
            found.push_str(matched.whole().as_str().trim_end_matches('/'));
        }
    }
    (!found.is_empty()).then_some(found)
}

/// A failure of a whole configuration: the setting's API property name
/// (`StandardEpisodeFormat`) and the rule's failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFailure {
    pub property: &'static str,
    pub failure: FormatFailure,
}

/// Upstream's validators for the naming settings, in its order: each
/// format's rules and the custom colon replacement's (when used); then,
/// when those pass, that each sample parses back (one failure per format,
/// upstream's `ValidateFormatResult`).
#[must_use]
pub fn config_failures(config: &NamingConfig) -> Vec<ConfigFailure> {
    let mut failures = Vec::new();
    for (kind, property, label, value) in [
        (
            FormatKind::StandardEpisode,
            "StandardEpisodeFormat",
            "Standard Episode Format",
            &config.standard_episode_format,
        ),
        (
            FormatKind::DailyEpisode,
            "DailyEpisodeFormat",
            "Daily Episode Format",
            &config.daily_episode_format,
        ),
        (
            FormatKind::AnimeEpisode,
            "AnimeEpisodeFormat",
            "Anime Episode Format",
            &config.anime_episode_format,
        ),
        (
            FormatKind::SeriesFolder,
            "SeriesFolderFormat",
            "Series Folder Format",
            &config.series_folder_format,
        ),
        (
            FormatKind::SeasonFolder,
            "SeasonFolderFormat",
            "Season Folder Format",
            &config.season_folder_format,
        ),
        (
            FormatKind::SpecialsFolder,
            "SpecialsFolderFormat",
            "Specials Folder Format",
            &config.specials_folder_format,
        ),
    ] {
        for failure in format_failures(kind, value, label) {
            failures.push(ConfigFailure { property, failure });
        }
    }
    if config.colon_replacement == ColonReplacement::Custom {
        for failure in custom_colon_failures(&config.custom_colon_replacement) {
            failures.push(ConfigFailure {
                property: "CustomColonReplacementFormat",
                failure,
            });
        }
    }
    if !failures.is_empty() {
        return failures;
    }
    let invalid = |property| ConfigFailure {
        property,
        failure: failure("", INVALID_NAMES),
    };
    if !standard_name_parses(&file_name_sample::standard_sample(config))
        || !standard_name_parses(&file_name_sample::multi_episode_sample(config))
    {
        failures.push(invalid("StandardEpisodeFormat"));
    }
    if !daily_name_parses(&file_name_sample::daily_sample(config)) {
        failures.push(invalid("DailyEpisodeFormat"));
    }
    if !anime_name_parses(&file_name_sample::anime_sample(config))
        || !anime_name_parses(&file_name_sample::anime_multi_episode_sample(config))
    {
        failures.push(invalid("AnimeEpisodeFormat"));
    }
    failures
}

/// The message upstream's sample checks give.
pub const INVALID_NAMES: &str = "Produces invalid file names";

fn parse(sample: &SampleResult) -> Option<ParsedEpisodeInfo> {
    if sample.file_name.contains('/') {
        title_parser::parse_path(&sample.file_name)
    } else {
        title_parser::parse_title(&sample.file_name)
    }
}

fn numbers_match(sample: &SampleResult, parsed: &ParsedEpisodeInfo) -> bool {
    let Some(first) = sample.episodes.first() else {
        return false;
    };
    let mut parsed_numbers = parsed.episode_numbers.clone();
    parsed_numbers.sort_unstable();
    let mut expected: Vec<i32> = sample.episodes.iter().map(|e| e.episode_number).collect();
    expected.sort_unstable();
    parsed.season_numbers.contains(&first.season_number) && parsed_numbers == expected
}

/// Upstream's `ValidateStandardFilename`: the sample parses back to its
/// season and episodes.
#[must_use]
pub fn standard_name_parses(sample: &SampleResult) -> bool {
    parse(sample).is_some_and(|parsed| numbers_match(sample, &parsed))
}

/// Upstream's `ValidateDailyFilename`: its air date, or its numbers.
#[must_use]
pub fn daily_name_parses(sample: &SampleResult) -> bool {
    let Some(parsed) = parse(sample) else {
        return false;
    };
    if parsed.is_daily() {
        return sample.episodes.len() == 1
            && parsed.air_date.as_deref() == sample.episodes[0].air_date.as_deref();
    }
    numbers_match(sample, &parsed)
}

/// Upstream's `ValidateAnimeFilename`: its first absolute number, or its
/// numbers.
#[must_use]
pub fn anime_name_parses(sample: &SampleResult) -> bool {
    let Some(parsed) = parse(sample) else {
        return false;
    };
    if let Some(first) = parsed.absolute_episode_numbers.first() {
        return sample
            .episodes
            .first()
            .and_then(|e| e.absolute_episode_number)
            == Some(*first);
    }
    numbers_match(sample, &parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_name_files_that_parse_back() {
        let config = NamingConfig {
            rename_episodes: true,
            ..NamingConfig::default()
        };
        let standard = file_name_sample::standard_sample(&config);
        assert_eq!(
            standard.file_name,
            "The Series Title's! - S01E01 - Episode Title (1) WEBDL-1080p Proper"
        );
        assert!(standard_name_parses(&standard), "{}", standard.file_name);
        let multi = file_name_sample::multi_episode_sample(&config);
        assert_eq!(
            multi.file_name,
            "The Series Title's! - S01E01-E03 - Episode Title WEBDL-1080p Proper"
        );
        assert!(standard_name_parses(&multi), "{}", multi.file_name);
        let daily = file_name_sample::daily_sample(&config);
        assert!(daily_name_parses(&daily), "{}", daily.file_name);
        assert!(
            anime_name_parses(&file_name_sample::anime_sample(&config)),
            "the default anime name parses back: {}",
            file_name_sample::anime_sample(&config).file_name
        );
        assert!(
            anime_name_parses(&file_name_sample::anime_multi_episode_sample(&config)),
            "the default anime multi-episode name parses back: {}",
            file_name_sample::anime_multi_episode_sample(&config).file_name
        );
        assert_eq!(
            file_name_sample::series_folder_sample(&config),
            "The Series Title's!"
        );
        assert_eq!(file_name_sample::season_folder_sample(&config), "Season 1");
        assert_eq!(
            file_name_sample::specials_folder_sample(&config),
            "Specials"
        );

        let bare = NamingConfig {
            rename_episodes: true,
            standard_episode_format: "{Series Title}".to_owned(),
            ..NamingConfig::default()
        };
        assert!(
            !standard_name_parses(&file_name_sample::standard_sample(&bare)),
            "a name without season and episode numbers does not parse back"
        );
    }

    #[test]
    fn formats_need_their_tokens() {
        assert!(
            format_failures(
                FormatKind::StandardEpisode,
                "{Series Title} {Original Title}",
                "Standard Episode Format"
            )
            .is_empty(),
            "an Original Title is enough for a standard format"
        );
        assert_eq!(
            format_failures(FormatKind::StandardEpisode, "", "Standard Episode Format")
                .iter()
                .map(|f| f.message.as_str())
                .collect::<Vec<_>>(),
            [
                "'Standard Episode Format' must not be empty.",
                "Must contain season and episode numbers OR Original Title"
            ]
        );
        assert!(
            format_failures(FormatKind::DailyEpisode, "{Air-Date}", "x").is_empty(),
            "an air date is enough for a daily format"
        );
        assert!(
            format_failures(FormatKind::AnimeEpisode, "{absolute:000}", "x").is_empty(),
            "an absolute number is enough for an anime format"
        );
        assert_eq!(
            format_failures(FormatKind::SeriesFolder, "Shows", "x")[0].message,
            "Must contain series title"
        );
        assert_eq!(
            format_failures(FormatKind::SeasonFolder, "Season", "x")[0].message,
            "Must contain season number"
        );
        assert_eq!(
            format_failures(FormatKind::SpecialsFolder, "Extras", "x")[0].message,
            "Matches excluded subfolder pattern: Extras"
        );
        assert_eq!(
            custom_colon_failures(" /:")[0].message,
            "Contains illegal characters: /:"
        );
    }
}

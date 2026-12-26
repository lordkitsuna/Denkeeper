//! Upstream's `FileNameBuilder`: episode file names and season and series
//! folder names from the naming formats.

use std::sync::LazyLock;

use denkeeper_parser::upstream_regex::{Captures, Options, UpstreamRegex};

use crate::naming_config::{MultiEpisodeStyle, NamingConfig};
use crate::naming_input::{
    NamingEpisode, NamingFile, NamingFormat, NamingSeries, NamingSeriesType,
};
use crate::title_forms;
use crate::token_match::{TokenMatch, Tokens};

/// Upstream's `LongPathSupport` on Linux: a name's and a path's longest.
pub const MAX_FILE_NAME_BYTES: usize = 255;
pub const MAX_FILE_PATH_BYTES: usize = 4096;

static TITLE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?<escaped>\{\{|\}\})|\{(?<prefix>[- ._\[(]*)(?<token>(?:[a-z0-9]+)(?:(?<separator>[- ._]+)(?:[a-z0-9]+))?)(?::(?<customFormat>[ ,a-z0-9+-]+(?<![- ])))?(?<suffix>[- ._)\]]*)\}",
        Options::IGNORE_CASE,
    )
});
pub(crate) static EPISODE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(r"(?<episode>\{episode(?:\:0+)?})", Options::IGNORE_CASE)
});
pub(crate) static SEASON: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"(?<season>\{season(?:\:0+)?})", Options::IGNORE_CASE));
pub(crate) static ABSOLUTE_EPISODE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(r"(?<absolute>\{absolute(?:\:0+)?})", Options::IGNORE_CASE)
});
pub(crate) static SEASON_EPISODE_PATTERN: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?<separator>(?<=})[- ._]+?)?(?<seasonEpisode>s?{season(?:\:0+)?}(?<episodeSeparator>[- ._]?[ex])(?<episode>{episode(?:\:0+)?}))(?<separator>[- ._]+?(?={))?",
        Options::IGNORE_CASE,
    )
});
pub(crate) static ABSOLUTE_EPISODE_PATTERN: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?<separator>(?<=})[- ._]+?)?(?<absolute>{absolute(?:\:0+)?})(?<separator>[- ._]+?(?={))?",
        Options::IGNORE_CASE,
    )
});
pub(crate) static AIR_DATE: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"\{Air(\s|\W|_)Date\}", Options::IGNORE_CASE));
pub(crate) static SERIES_TITLE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?<token>\{(?:Series)(?<separator>[- ._])(Clean)?Title(The)?(Without)?(Year)?(?::(?<customFormat>[0-9-]+))?\})",
        Options::IGNORE_CASE,
    )
});
static TRIM_SEPARATORS: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"[- ._]+$", Options::NONE));
static MULTI_PART_CLEANUP: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?:\:?\s?(?:\(\d+\)|(Part|Pt\.?)\s?\d+))$",
        Options::IGNORE_CASE,
    )
});

/// A format the series needs is empty (upstream's `NamingFormatException`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamingFormatError(pub &'static str);

impl std::fmt::Display for NamingFormatError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for NamingFormatError {}

/// What a name is built from.
#[derive(Debug, Clone, Copy)]
pub struct NameInput<'a> {
    pub config: &'a NamingConfig,
    pub series: &'a NamingSeries,
    pub episodes: &'a [NamingEpisode],
    pub file: &'a NamingFile,
    /// The custom formats the file matches.
    pub formats: &'a [NamingFormat],
}

/// Upstream's `BuildFileName`: the name (folders from the format included,
/// `/` between them) with `extension` (`.mkv`, or empty).
///
/// # Errors
/// The series type's format is empty.
pub fn build_file_name(
    input: &NameInput<'_>,
    extension: &str,
) -> Result<String, NamingFormatError> {
    build_file_name_within(input, extension, MAX_FILE_PATH_BYTES)
}

/// Upstream's `BuildFilePath`: under the series folder (`series_path`) and
/// its season folder when it uses them.
///
/// # Errors
/// The series type's format is empty.
pub fn build_file_path(
    input: &NameInput<'_>,
    series_path: &str,
    season_folders: bool,
    extension: &str,
) -> Result<String, NamingFormatError> {
    let season = input
        .episodes
        .iter()
        .map(|e| e.season_number)
        .min()
        .unwrap_or(0);
    let season_path = season_path(
        input.config,
        input.series,
        series_path,
        season_folders,
        season,
    );
    let remaining = MAX_FILE_PATH_BYTES.saturating_sub(season_path.len() + 1);
    let name = build_file_name_within(input, extension, remaining)?;
    Ok(format!("{}/{name}", season_path.trim_end_matches('/')))
}

/// Upstream's `BuildSeasonPath`.
#[must_use]
pub fn season_path(
    config: &NamingConfig,
    series: &NamingSeries,
    series_path: &str,
    season_folders: bool,
    season_number: i32,
) -> String {
    if !season_folders {
        return series_path.to_owned();
    }
    let folder = title_forms::clean_file_name(
        &season_folder(config, series, season_number),
        &NamingConfig::default(),
    );
    format!("{}/{folder}", series_path.trim_end_matches('/'))
}

/// Upstream's `GetSeriesFolder`.
#[must_use]
pub fn series_folder(config: &NamingConfig, series: &NamingSeries) -> String {
    let mut tokens = Tokens::default();
    add_series_tokens(&mut tokens, series, &series.title);
    add_id_tokens(&mut tokens, series);
    let name = replace_tokens(&config.series_folder_format, &tokens, config, Escape::No);
    let name = title_forms::clean_folder_name(&name);
    let name = title_forms::replace_reserved_device_names(&name);
    name.replace("{ellipsis}", "...")
}

/// Upstream's `GetSeasonFolder`: the specials folder for season 0.
#[must_use]
pub fn season_folder(config: &NamingConfig, series: &NamingSeries, season_number: i32) -> String {
    let title = series
        .season_titles
        .iter()
        .find(|(number, _)| *number == season_number)
        .map(|(_, title)| title.clone());
    let mut tokens = Tokens::default();
    add_series_tokens(&mut tokens, series, &series.title);
    add_id_tokens(&mut tokens, series);
    tokens.set("{Season}", move |m| {
        Some(format_number(season_number, m.custom_format.as_deref()))
    });
    let season_title = title.clone();
    tokens.set("{Season Title}", move |m| {
        Some(
            season_title
                .as_deref()
                .map_or_else(String::new, |t| truncate(t, m)),
        )
    });
    tokens.set("{Season CleanTitle}", move |m| {
        Some(
            title
                .as_deref()
                .map_or_else(String::new, |t| truncate(&title_forms::clean_title(t), m)),
        )
    });
    let format = if season_number == 0 {
        &config.specials_folder_format
    } else {
        &config.season_folder_format
    };
    let name = replace_tokens(format, &tokens, config, Escape::No);
    let name = title_forms::clean_folder_name(&name);
    let name = name.trim_matches([' ', '.', '-', '_']);
    let name = title_forms::replace_reserved_device_names(name);
    name.replace("{ellipsis}", "...")
}

/// Upstream's `RequiresEpisodeTitle`: renaming is on and the series type's
/// format names the episode title.
#[must_use]
pub fn requires_episode_title(
    config: &NamingConfig,
    series: &NamingSeries,
    episodes: &[NamingEpisode],
) -> bool {
    if !config.rename_episodes {
        return false;
    }
    let pattern = match series.series_type {
        NamingSeriesType::Daily => &config.daily_episode_format,
        NamingSeriesType::Anime if episodes.iter().all(|e| e.absolute_episode_number.is_some()) => {
            &config.anime_episode_format
        }
        _ => &config.standard_episode_format,
    };
    TITLE.captures_all(pattern).iter().any(|found| {
        let token = crate::token_match::simplify(found.value("token"));
        token == "episodetitle" || token == "episodecleantitle"
    })
}

/// Upstream's `RequiresAbsoluteEpisodeNumber`.
#[must_use]
pub fn requires_absolute_episode_number(config: &NamingConfig) -> bool {
    ABSOLUTE_EPISODE.is_match(&config.anime_episode_format)
}

/// Whether the format pieces' replacement text keeps `{` and `}` doubled
/// for a second pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Escape {
    Yes,
    No,
}

fn build_file_name_within(
    input: &NameInput<'_>,
    extension: &str,
    max_path: usize,
) -> Result<String, NamingFormatError> {
    let config = input.config;
    if !config.rename_episodes {
        return Ok(format!(
            "{}{extension}",
            original_title(original_file(input.file), OriginalFileName::Given)
        ));
    }
    let series = input.series;
    match series.series_type {
        NamingSeriesType::Standard if config.standard_episode_format.trim().is_empty() => {
            return Err(NamingFormatError("Standard episode format cannot be empty"));
        }
        NamingSeriesType::Daily if config.daily_episode_format.trim().is_empty() => {
            return Err(NamingFormatError("Daily episode format cannot be empty"));
        }
        NamingSeriesType::Anime if config.anime_episode_format.trim().is_empty() => {
            return Err(NamingFormatError("Anime episode format cannot be empty"));
        }
        _ => {}
    }
    let mut episodes = input.episodes.to_vec();
    episodes.sort_by_key(|e| (e.season_number, e.episode_number));
    let Some(first) = episodes.first() else {
        return Ok(format!(
            "{}{extension}",
            original_title(original_file(input.file), OriginalFileName::Given)
        ));
    };
    let mut pattern = config.standard_episode_format.as_str();
    if series.series_type == NamingSeriesType::Daily && first.season_number > 0 {
        pattern = &config.daily_episode_format;
    }
    if series.series_type == NamingSeriesType::Anime
        && (episodes.iter().all(|e| e.absolute_episode_number.is_some())
            || !requires_absolute_episode_number(config))
    {
        pattern = &config.anime_episode_format;
    }
    let pieces: Vec<&str> = pattern
        .split(['\\', '/'])
        .filter(|p| !p.is_empty())
        .collect();
    let mut components = Vec::with_capacity(pieces.len());
    for (index, piece) in pieces.iter().enumerate() {
        let has_episode_identifier = SEASON_EPISODE_PATTERN.is_match(piece)
            || ABSOLUTE_EPISODE_PATTERN.is_match(piece)
            || AIR_DATE.is_match(piece);
        let mut tokens = Tokens::default();
        let piece = add_season_episode_tokens(piece, &mut tokens, &episodes, config);
        let piece = add_absolute_tokens(&piece, &mut tokens, series, &episodes, config);
        let piece = piece.replace("...", "{{ellipsis}}");
        add_series_tokens(&mut tokens, series, &series.title);
        add_id_tokens(&mut tokens, series);
        let air_date = first
            .air_date
            .as_deref()
            .filter(|date| !date.trim().is_empty())
            .map_or_else(|| "Unknown".to_owned(), |date| date.replace('-', " "));
        tokens.text("{Air Date}", air_date);
        tokens.set("{Episode Title}", |_| None);
        tokens.set("{Episode CleanTitle}", |_| None);
        add_file_tokens(
            &mut tokens,
            input.file,
            !has_episode_identifier || input.file.id == 0,
        );
        add_quality_tokens(&mut tokens, series, input.file);
        add_custom_format_tokens(&mut tokens, input.formats);

        let component = replace_tokens(&piece, &tokens, config, Escape::Yes);
        let component = component.trim();
        let mut max_segment = MAX_FILE_NAME_BYTES.min(max_path);
        if index == pieces.len() - 1 {
            max_segment = max_segment.saturating_sub(extension.len());
        }
        let max_title = i64::try_from(max_segment).unwrap_or(i64::MAX)
            - i64::try_from(length_without_episode_title(component, config)).unwrap_or(0);
        let titles = episode_titles(&episodes);
        let clean_titles: Vec<String> =
            titles.iter().map(|t| title_forms::clean_title(t)).collect();
        tokens.set("{Episode Title}", move |m| {
            Some(episode_title(&titles, "+", max_title, m))
        });
        tokens.set("{Episode CleanTitle}", move |m| {
            Some(episode_title(&clean_titles, "and", max_title, m))
        });
        let component = replace_tokens(component, &tokens, config, Escape::No);
        let component = title_forms::collapse_separators(component.trim());
        let component = TRIM_SEPARATORS.replace_all(&component, "");
        let component = component.replace("{ellipsis}", "...");
        components.push(title_forms::replace_reserved_device_names(&component));
    }
    Ok(format!("{}{extension}", components.join("/")))
}

pub(crate) fn truncate(input: &str, matched: &TokenMatch) -> String {
    if input.trim().is_empty() {
        return String::new();
    }
    let max = matched.max_length();
    let length = i64::try_from(input.chars().count()).unwrap_or(i64::MAX);
    if max == 0 || length <= max.abs() {
        return input.to_owned();
    }
    let keep = usize::try_from(max.abs() - 3).unwrap_or(0);
    if max < 0 {
        let reversed: String = input.chars().rev().collect();
        let kept: String = title_forms::truncate_bytes(&reversed, keep)
            .trim_end_matches([' ', '.'])
            .chars()
            .rev()
            .collect();
        return format!("{{ellipsis}}{kept}");
    }
    format!(
        "{}{{ellipsis}}",
        title_forms::truncate_bytes(input, keep).trim_end_matches([' ', '.'])
    )
}

fn add_series_tokens<'a>(tokens: &mut Tokens<'a>, series: &'a NamingSeries, title: &'a str) {
    let year = series.year;
    tokens.set("{Series Title}", move |m| Some(truncate(title, m)));
    tokens.set("{Series CleanTitle}", move |m| {
        Some(truncate(&title_forms::clean_title(title), m))
    });
    tokens.set("{Series TitleYear}", move |m| {
        Some(truncate(&title_forms::title_year(title, year), m))
    });
    tokens.set("{Series CleanTitleYear}", move |m| {
        Some(truncate(
            &title_forms::clean_title(&title_forms::title_year(title, year)),
            m,
        ))
    });
    tokens.set("{Series TitleWithoutYear}", move |m| {
        Some(truncate(&title_forms::title_without_year(title), m))
    });
    tokens.set("{Series CleanTitleWithoutYear}", move |m| {
        Some(truncate(
            &title_forms::clean_title(&title_forms::title_without_year(title)),
            m,
        ))
    });
    tokens.set("{Series TitleThe}", move |m| {
        Some(truncate(&title_forms::title_the(title), m))
    });
    tokens.set("{Series CleanTitleThe}", move |m| {
        Some(truncate(&title_forms::clean_title_the(title), m))
    });
    tokens.set("{Series TitleTheYear}", move |m| {
        Some(truncate(
            &title_forms::title_year(&title_forms::title_the(title), year),
            m,
        ))
    });
    tokens.set("{Series CleanTitleTheYear}", move |m| {
        Some(truncate(&title_forms::clean_title_the_year(title, year), m))
    });
    tokens.set("{Series TitleTheWithoutYear}", move |m| {
        Some(truncate(
            &title_forms::title_without_year(&title_forms::title_the(title)),
            m,
        ))
    });
    tokens.set("{Series CleanTitleTheWithoutYear}", move |m| {
        Some(truncate(
            &title_forms::clean_title_the(&title_forms::title_without_year(title)),
            m,
        ))
    });
    tokens.set("{Series TitleFirstCharacter}", move |m| {
        Some(truncate(
            &title_forms::title_first_character(&title_forms::title_the(title)),
            m,
        ))
    });
    tokens.text("{Series Year}", year.to_string());
}

fn add_id_tokens(tokens: &mut Tokens<'_>, series: &NamingSeries) {
    tokens.text("{ImdbId}", series.imdb_id.clone().unwrap_or_default());
    tokens.text("{TvdbId}", series.tvdb_id.to_string());
    let positive = |id: i64| {
        if id > 0 {
            id.to_string()
        } else {
            String::new()
        }
    };
    tokens.text("{TvMazeId}", positive(series.tvmaze_id));
    tokens.text("{TmdbId}", positive(series.tmdb_id));
}

fn add_file_tokens(tokens: &mut Tokens<'_>, file: &NamingFile, current_name_fallback: bool) {
    let file_name = if current_name_fallback {
        OriginalFileName::Given
    } else {
        OriginalFileName::Empty
    };
    tokens.text(
        "{Original Title}",
        original_title(original_file(file), file_name),
    );
    tokens.text(
        "{Original Filename}",
        original_file_name(original_file(file), file_name),
    );
    let group = file.release_group.clone().filter(|g| !g.trim().is_empty());
    tokens.set("{Release Group}", move |m| {
        Some(match &group {
            Some(group) => truncate(group, m),
            None => m.default_value("Sonarr"),
        })
    });
    tokens.text(
        "{Release Hash}",
        file.release_hash.clone().unwrap_or_default(),
    );
}

fn add_quality_tokens(tokens: &mut Tokens<'_>, series: &NamingSeries, file: &NamingFile) {
    let proper = if file.revision_version > 1 {
        if series.series_type == NamingSeriesType::Anime {
            format!("v{}", file.revision_version)
        } else {
            "Proper".to_owned()
        }
    } else {
        String::new()
    };
    let real = if file.revision_real > 0 { "REAL" } else { "" };
    tokens.text(
        "{Quality Full}",
        format!("{} {proper} {real}", file.quality_title),
    );
    tokens.text("{Quality Title}", file.quality_title.clone());
    tokens.text("{Quality Proper}", proper);
    tokens.text("{Quality Real}", real.to_owned());
}

/// `{Custom Formats}` (the file's formats shown in names, or only those a
/// `:A,B` filter lists, or all but those a `:-A,B` filter lists) and
/// `{Custom Format:Name}`. Sonarr's and Radarr's are the same; Lidarr's
/// ignores the filter.
pub(crate) fn add_custom_format_tokens<'a>(tokens: &mut Tokens<'a>, formats: &'a [NamingFormat]) {
    tokens.set("{Custom Formats}", move |m| {
        let included = formats.iter().filter(|f| f.include_when_renaming);
        let names: Vec<&str> = match m.custom_format.as_deref() {
            Some(filter) => match filter.strip_prefix('-') {
                Some(excluded) => {
                    let excluded: Vec<&str> = excluded.split(',').collect();
                    included
                        .filter(|f| !excluded.contains(&f.name.as_str()))
                        .map(|f| f.name.as_str())
                        .collect()
                }
                None => {
                    let wanted: Vec<&str> = filter.split(',').collect();
                    included
                        .filter(|f| wanted.contains(&f.name.as_str()))
                        .map(|f| f.name.as_str())
                        .collect()
                }
            },
            None => included.map(|f| f.name.as_str()).collect(),
        };
        Some(names.join(" "))
    });
    tokens.set("{Custom Format}", move |m| {
        Some(m.custom_format.as_deref().map_or_else(String::new, |name| {
            formats
                .iter()
                .find(|f| f.include_when_renaming && f.name == name)
                .map_or_else(String::new, |f| f.name.clone())
        }))
    });
}

/// What upstream's `GetOriginalTitle` and `GetOriginalFileName` read of a
/// file; Radarr's builder fills it from its movie file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OriginalFile<'a> {
    pub(crate) scene_name: Option<&'a str>,
    /// Relative to the series or movie folder; `path` stands in without
    /// one.
    pub(crate) relative_path: Option<&'a str>,
    pub(crate) path: Option<&'a str>,
}

/// Whether the file's own name is given or left empty: Sonarr gives it
/// with a current-name fallback, Radarr when no other token is beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OriginalFileName {
    Given,
    Empty,
}

fn original_file(file: &NamingFile) -> OriginalFile<'_> {
    OriginalFile {
        scene_name: file.scene_name.as_deref(),
        relative_path: file.relative_path.as_deref(),
        path: file.path.as_deref(),
    }
}

/// Upstream's `GetOriginalTitle`: the scene name, else the file name.
pub(crate) fn original_title(file: OriginalFile<'_>, file_name: OriginalFileName) -> String {
    let defaults = NamingConfig::default();
    match file.scene_name.filter(|n| !n.trim().is_empty()) {
        Some(scene) => title_forms::clean_file_name(scene, &defaults),
        None => title_forms::clean_file_name(&original_file_name(file, file_name), &defaults),
    }
}

/// The file's name without its extension or folders (upstream's
/// `GetOriginalFileName`); empty when `file_name` says so.
pub(crate) fn original_file_name(file: OriginalFile<'_>, file_name: OriginalFileName) -> String {
    if file_name == OriginalFileName::Empty {
        return String::new();
    }
    let path = file
        .relative_path
        .filter(|p| !p.trim().is_empty())
        .or(file.path)
        .unwrap_or_default();
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[..dot].to_owned(),
        _ => name.to_owned(),
    }
}

/// `.NET`'s `int.ToString(format)` for the formats naming uses: zeros pad.
fn format_number(value: i32, format: Option<&str>) -> String {
    match format {
        Some(zeros) if !zeros.is_empty() && zeros.chars().all(|c| c == '0') => {
            format!("{value:0width$}", width = zeros.len())
        }
        _ => value.to_string(),
    }
}

/// `{season:00}` or `{episode}` with its value (`ReplaceNumberToken`).
pub(crate) fn replace_number_token(token: &str, value: i32) -> String {
    let inner = token.trim_matches(['{', '}']);
    format_number(value, inner.split_once(':').map(|(_, format)| format))
}

fn replace_season_tokens(pattern: &str, season: i32) -> String {
    SEASON.replace_with(pattern, |found| {
        replace_number_token(found.value("season"), season)
    })
}

fn format_number_tokens(base: &str, format: &str, episodes: &[&NamingEpisode]) -> String {
    let mut pattern = String::new();
    for (index, episode) in episodes.iter().enumerate() {
        let source = if index == 0 { base } else { format };
        pattern.push_str(&EPISODE.replace_with(source, |found| {
            replace_number_token(found.value("episode"), episode.episode_number)
        }));
    }
    replace_season_tokens(&pattern, episodes.first().map_or(0, |e| e.season_number))
}

fn format_absolute_tokens(base: &str, format: &str, episodes: &[&NamingEpisode]) -> String {
    let mut pattern = String::new();
    for (index, episode) in episodes.iter().enumerate() {
        let source = if index == 0 { base } else { format };
        pattern.push_str(&ABSOLUTE_EPISODE.replace_with(source, |found| {
            replace_number_token(
                found.value("absolute"),
                episode.absolute_episode_number.unwrap_or(0),
            )
        }));
    }
    replace_season_tokens(&pattern, episodes.first().map_or(0, |e| e.season_number))
}

/// The first and last episodes (one when there's one).
fn range<'a>(episodes: &[&'a NamingEpisode]) -> Vec<&'a NamingEpisode> {
    let mut ends: Vec<&NamingEpisode> = episodes.first().copied().into_iter().collect();
    if episodes.len() > 1 {
        ends.extend(episodes.last().copied());
    }
    ends
}

/// One season and episode pattern of a format (upstream's `EpisodeFormat`).
struct EpisodeFormat {
    separator: String,
    episode_separator: String,
    episode_pattern: String,
    season_episode_pattern: String,
}

fn episode_formats(pattern: &str) -> Vec<EpisodeFormat> {
    let mut formats: Vec<EpisodeFormat> = Vec::new();
    for found in SEASON_EPISODE_PATTERN.captures_all(pattern) {
        let season_episode = found.value("seasonEpisode");
        if formats
            .iter()
            .any(|f| f.season_episode_pattern == season_episode)
        {
            continue;
        }
        formats.push(EpisodeFormat {
            separator: found.value("separator").to_owned(),
            episode_separator: found.value("episodeSeparator").to_owned(),
            episode_pattern: found.value("episode").to_owned(),
            season_episode_pattern: season_episode.to_owned(),
        });
    }
    formats
}

fn add_season_episode_tokens(
    pattern: &str,
    tokens: &mut Tokens<'_>,
    episodes: &[NamingEpisode],
    config: &NamingConfig,
) -> String {
    let all: Vec<&NamingEpisode> = episodes.iter().collect();
    let mut pattern = pattern.to_owned();
    let formats = episode_formats(&pattern);
    for (index, format) in formats.into_iter().enumerate() {
        let base = &format.season_episode_pattern;
        let value = match config.multi_episode_style {
            MultiEpisodeStyle::Duplicate => {
                format_number_tokens(base, &format!("{}{base}", format.separator), &all)
            }
            MultiEpisodeStyle::Repeat => format_number_tokens(
                base,
                &format!("{}{}", format.episode_separator, format.episode_pattern),
                &all,
            ),
            MultiEpisodeStyle::Scene => format_number_tokens(
                base,
                &format!("-{}{}", format.episode_separator, format.episode_pattern),
                &all,
            ),
            MultiEpisodeStyle::Range => {
                format_number_tokens(base, &format!("-{}", format.episode_pattern), &range(&all))
            }
            MultiEpisodeStyle::PrefixedRange => format_number_tokens(
                base,
                &format!("-{}{}", format.episode_separator, format.episode_pattern),
                &range(&all),
            ),
            MultiEpisodeStyle::Extend => {
                format_number_tokens(base, &format!("-{}", format.episode_pattern), &all)
            }
        };
        let token = format!("{{Season Episode{}}}", index + 1);
        pattern = pattern.replace(base, &token);
        tokens.text(&token, value);
    }
    let season = episodes.first().map_or(0, |e| e.season_number);
    tokens.set("{Season}", move |m| {
        Some(format_number(season, m.custom_format.as_deref()))
    });
    let first = episodes.first().map_or(0, |e| e.episode_number);
    let last = episodes.last().map_or(0, |e| e.episode_number);
    let several = episodes.len() > 1;
    tokens.set("{Episode}", move |m| {
        let format = m.custom_format.as_deref();
        Some(if several {
            format!(
                "{}-{}",
                format_number(first, format),
                format_number(last, format)
            )
        } else {
            format_number(first, format)
        })
    });
    pattern
}

fn add_absolute_tokens(
    pattern: &str,
    tokens: &mut Tokens<'_>,
    series: &NamingSeries,
    episodes: &[NamingEpisode],
    config: &NamingConfig,
) -> String {
    let all: Vec<&NamingEpisode> = episodes.iter().collect();
    let mut formats: Vec<(String, String)> = Vec::new();
    for found in ABSOLUTE_EPISODE_PATTERN.captures_all(pattern) {
        let absolute = found.value("absolute").to_owned();
        if formats.iter().any(|(known, _)| *known == absolute) {
            continue;
        }
        let separator = Some(found.value("separator"))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("-")
            .to_owned();
        formats.push((absolute, separator));
    }
    let mut pattern = pattern.to_owned();
    let mut index = 1;
    for (base, separator) in formats {
        if series.series_type != NamingSeriesType::Anime
            || episodes.iter().any(|e| e.absolute_episode_number.is_none())
        {
            pattern = pattern.replace(&base, "");
            continue;
        }
        let value = match config.multi_episode_style {
            MultiEpisodeStyle::Duplicate => {
                format_absolute_tokens(&base, &format!("{separator}{base}"), &all)
            }
            MultiEpisodeStyle::Repeat => {
                let trimmed = separator.trim();
                let repeat = if trimmed.is_empty() { " " } else { trimmed };
                format_absolute_tokens(&base, &format!("{repeat}{base}"), &all)
            }
            MultiEpisodeStyle::Range | MultiEpisodeStyle::PrefixedRange => {
                format_absolute_tokens(&base, &format!("-{base}"), &range(&all))
            }
            MultiEpisodeStyle::Scene | MultiEpisodeStyle::Extend => {
                format_absolute_tokens(&base, &format!("-{base}"), &all)
            }
        };
        let token = format!("{{Absolute Pattern{index}}}");
        index += 1;
        pattern = pattern.replace(&base, &token);
        tokens.text(&token, value);
    }
    pattern
}

/// Upstream's `GetEpisodeTitles`: one title, or each distinct title
/// without its "(1)" or "Part 1" ending (unless that leaves them all
/// empty).
fn episode_titles(episodes: &[NamingEpisode]) -> Vec<String> {
    let titles: Vec<&str> = episodes.iter().map(|e| e.title.as_str()).collect();
    distinct_titles(&titles, &MULTI_PART_CLEANUP)
}

/// The body of Sonarr's `GetEpisodeTitles` and Lidarr's `GetTrackTitles`,
/// each with its own `multi_part_cleanup` pattern: the one title without
/// trailing spaces, dots and question marks, or each distinct title
/// without them and without what `multi_part_cleanup` removes (unless
/// that leaves them all empty, when the titles only trimmed are kept).
pub(crate) fn distinct_titles(titles: &[&str], multi_part_cleanup: &UpstreamRegex) -> Vec<String> {
    let trimmed = |title: &str| title.trim_end_matches([' ', '.', '?']).to_owned();
    if titles.len() == 1 {
        return titles.iter().copied().map(trimmed).collect();
    }
    let mut distinct: Vec<String> = Vec::new();
    for &title in titles {
        let title = multi_part_cleanup
            .replace_all(&trimmed(title), "")
            .trim()
            .to_owned();
        if !distinct.contains(&title) {
            distinct.push(title);
        }
    }
    if distinct.iter().all(|t| t.trim().is_empty()) {
        distinct.clear();
        for &title in titles {
            let title = trimmed(title);
            if !distinct.contains(&title) {
                distinct.push(title);
            }
        }
    }
    distinct
}

/// Upstream's `GetEpisodeTitle`: joined, or shortened with an ellipsis to
/// fit `max_length` bytes (and the token's own length).
pub(crate) fn episode_title(
    titles: &[String],
    separator: &str,
    max_length: i64,
    matched: &TokenMatch,
) -> String {
    let mut max_length = max_length;
    let formatter = matched.max_length();
    if formatter > 0 {
        max_length = max_length.min(formatter);
    }
    let byte_len = |text: &str| i64::try_from(text.len()).unwrap_or(i64::MAX);
    let joined = titles.join(&format!(" {} ", separator.trim()));
    if byte_len(&joined) <= max_length {
        return joined;
    }
    let first = titles.first().map_or("", String::as_str);
    if titles.len() >= 2 {
        let last = titles.last().map_or("", String::as_str);
        if byte_len(first) + byte_len(last) + 3 <= max_length {
            return format!("{}{{ellipsis}}{last}", first.trim_end_matches([' ', '.']));
        }
    }
    if titles.len() > 1 && byte_len(first) + 3 <= max_length {
        return format!("{}{{ellipsis}}", first.trim_end_matches([' ', '.']));
    }
    if titles.len() == 1 && byte_len(first) <= max_length {
        return first.to_owned();
    }
    let keep = usize::try_from(max_length - 3).unwrap_or(0);
    format!(
        "{}{{ellipsis}}",
        title_forms::truncate_bytes(first, keep).trim_end_matches([' ', '.'])
    )
}

fn length_without_episode_title(pattern: &str, config: &NamingConfig) -> usize {
    let mut tokens = Tokens::default();
    tokens.text("{Episode Title}", String::new());
    tokens.text("{Episode CleanTitle}", String::new());
    tokens.text("{ellipsis}", "...".to_owned());
    replace_tokens(pattern, &tokens, config, Escape::No).len()
}

fn replace_tokens(
    pattern: &str,
    tokens: &Tokens<'_>,
    config: &NamingConfig,
    escape: Escape,
) -> String {
    TITLE.replace_with(pattern, |found| {
        replace_token(found, tokens, config, escape)
    })
}

pub(crate) fn replace_token(
    found: &Captures<'_>,
    tokens: &Tokens<'_>,
    config: &NamingConfig,
    escape: Escape,
) -> String {
    let whole = found.whole().as_str();
    if found.success("escaped") {
        return match (escape, whole) {
            (Escape::Yes, _) => whole.to_owned(),
            (Escape::No, "{{") => "{".to_owned(),
            _ => "}".to_owned(),
        };
    }
    let matched = TokenMatch {
        prefix: found.value("prefix").to_owned(),
        separator: found.value("separator").to_owned(),
        suffix: found.value("suffix").to_owned(),
        token: found.value("token").to_owned(),
        custom_format: Some(found.value("customFormat"))
            .filter(|format| !format.trim().is_empty())
            .map(str::to_owned),
    };
    let Some(text) = tokens.value(&matched) else {
        return whole.to_owned();
    };
    let mut text = text.trim().to_owned();
    let letters = || matched.token.chars().filter(|c| c.is_alphabetic());
    if letters().all(char::is_lowercase) {
        text = text.to_lowercase();
    } else if letters().all(char::is_uppercase) {
        text = text.to_uppercase();
    }
    if !matched.separator.trim().is_empty() {
        text = text.replace(' ', &matched.separator);
    }
    let mut text = title_forms::clean_file_name(&text, config);
    if !text.trim().is_empty() {
        text = format!("{}{text}{}", matched.prefix, matched.suffix);
    }
    if escape == Escape::Yes {
        text = text.replace('{', "{{").replace('}', "}}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::naming_config::ColonReplacement;

    struct Case {
        config: NamingConfig,
        series: NamingSeries,
        episodes: Vec<NamingEpisode>,
        file: NamingFile,
    }

    /// Upstream's `FileNameBuilderFixture` setup: South Park 15x06 "City
    /// Sushi", absolute 100, HDTV-720p by SonarrTest, renaming on.
    fn south_park() -> Case {
        Case {
            config: NamingConfig {
                rename_episodes: true,
                ..NamingConfig::default()
            },
            series: NamingSeries {
                title: "South Park".to_owned(),
                ..NamingSeries::default()
            },
            episodes: vec![NamingEpisode {
                season_number: 15,
                episode_number: 6,
                absolute_episode_number: Some(100),
                title: "City Sushi".to_owned(),
                air_date: None,
            }],
            file: NamingFile {
                quality_title: "HDTV-720p".to_owned(),
                release_group: Some("SonarrTest".to_owned()),
                ..NamingFile::default()
            },
        }
    }

    impl Case {
        fn name(&self) -> String {
            let input = NameInput {
                config: &self.config,
                series: &self.series,
                episodes: &self.episodes,
                file: &self.file,
                formats: &[],
            };
            build_file_name(&input, "").unwrap()
        }

        fn standard(mut self, format: &str) -> Self {
            self.config.standard_episode_format = format.to_owned();
            self
        }

        fn anime(mut self, format: &str) -> Self {
            self.series.series_type = NamingSeriesType::Anime;
            self.config.anime_episode_format = format.to_owned();
            self
        }
    }

    #[test]
    fn series_title_tokens_take_separators_and_case() {
        for (format, expected) in [
            ("{Series Title}", "South Park"),
            ("{Series_Title}", "South_Park"),
            ("{Series.Title}", "South.Park"),
            ("{Series-Title}", "South-Park"),
            ("{SERIES TITLE}", "SOUTH PARK"),
            ("{sErIES-tItLE}", "South-Park"),
            ("{series title}", "south park"),
            ("{ePisOde-TitLe}", "City-Sushi"),
        ] {
            assert_eq!(south_park().standard(format).name(), expected, "{format}");
        }
        let mut case = south_park().standard("{Series.CleanTitle}");
        case.series.title = "South Park (1997)".to_owned();
        assert_eq!(case.name(), "South.Park.1997");
    }

    #[test]
    fn numbers_and_quality() {
        let mut case = south_park().standard("{season}x{episode}");
        case.episodes[0].season_number = 1;
        assert_eq!(case.name(), "1x6");
        case.config.standard_episode_format = "{season:00}x{episode:00}".to_owned();
        assert_eq!(case.name(), "01x06");
        assert_eq!(south_park().standard("{Quality Title}").name(), "HDTV-720p");
        assert_eq!(
            south_park()
                .standard(
                    "{Series Title} - S{season:00}E{episode:00} - {Episode Title} [{Quality Title}]"
                )
                .name(),
            "South Park - S15E06 - City Sushi [HDTV-720p]"
        );
        let mut proper = south_park().standard(
            "{Series Title} - S{season:00}E{episode:00} [{Quality Title}] {[Quality Proper]}",
        );
        assert_eq!(proper.name(), "South Park - S15E06 [HDTV-720p]");
        proper.file.revision_version = 2;
        assert_eq!(proper.name(), "South Park - S15E06 [HDTV-720p] [Proper]");
        proper.config.standard_episode_format =
            "{Series Title} - S{season:00}E{episode:00} [{Quality Full}]".to_owned();
        assert_eq!(proper.name(), "South Park - S15E06 [HDTV-720p Proper]");
        for separator in [' ', '.', '_', '-'] {
            let format = format!(
                "{{Quality{separator}Title}}{separator}{{Quality{separator}Proper}}{separator}{{Episode{separator}Title}}"
            );
            assert_eq!(
                south_park().standard(&format).name(),
                format!("HDTV-720p{separator}City{separator}Sushi"),
                "{format}"
            );
        }
    }

    #[test]
    fn escapes_affixes_and_cleanup() {
        assert_eq!(
            south_park().standard("{{Series Title}}").name(),
            "{Series Title}"
        );
        let mut case = south_park().standard("Some Unescaped {Series Title} String");
        case.series.title = "My {Quality Full} Title".to_owned();
        assert_eq!(case.name(), "Some Unescaped My {Quality Full} Title String");
        assert_eq!(
            south_park()
                .standard(
                    "{Series.Title}.S{season:00}E{episode:00}{_Episode.Title_}{Quality.Title}"
                )
                .name(),
            "South.Park.S15E06_City.Sushi_HDTV-720p"
        );
        let mut empty =
            south_park().standard("{Series.Title}.S{season:00}E{episode:00}{_Episode.Title_}");
        empty.episodes[0].title = String::new();
        assert_eq!(empty.name(), "South.Park.S15E06");
        let mut dots =
            south_park().standard("{Series.Title}.S{season:00}E{episode:00}.{Episode.Title}");
        dots.series.title = "Chicago P.D..".to_owned();
        dots.episodes[0] = NamingEpisode {
            season_number: 6,
            episode_number: 6,
            title: "Part 1".to_owned(),
            ..NamingEpisode::default()
        };
        assert_eq!(dots.name(), "Chicago.P.D.S06E06.Part.1");
        let mut venture = south_park().standard("{Series.Title}.{season}x{episode:00}");
        venture.series.title = "Venture Bros.".to_owned();
        assert_eq!(venture.name(), "Venture.Bros.15x06");
        let mut trimmed =
            south_park().standard("{Series Title} - S{season:00}E{episode:00} - {Episode Title}");
        trimmed.episodes[0].title = "Part 1?".to_owned();
        assert_eq!(trimmed.name(), "South Park - S15E06 - Part 1");
    }

    #[test]
    fn anime_absolute_numbers() {
        assert_eq!(
            south_park()
                .standard("{Series.Title}.S{season:00}E{episode:00}.{absolute:00}.{Episode.Title}")
                .name(),
            "South.Park.S15E06.City.Sushi",
            "not anime"
        );
        assert_eq!(
            south_park()
                .anime("{Series.Title}.S{season:00}E{episode:00}.{absolute:00}.{Episode.Title}")
                .name(),
            "South.Park.S15E06.100.City.Sushi"
        );
        assert_eq!(
            south_park()
                .anime("{Series.Title}.{absolute:00}.{Episode.Title}")
                .name(),
            "South.Park.100.City.Sushi"
        );
        assert_eq!(
            south_park()
                .anime("{Series.Title}.{season}x{episode:00}.{absolute:000}\\{Series.Title}.S{season:00}E{episode:00}.{absolute:00}.{Episode.Title}")
                .name(),
            "South.Park.15x06.100/South.Park.S15E06.100.City.Sushi"
        );
        let mut no_absolute = south_park()
            .standard("{Series Title} - {season:0}x{episode:00} - {Episode Title}")
            .anime("{Series Title} - {absolute:000} - {Episode Title}");
        no_absolute.episodes[0].absolute_episode_number = None;
        assert_eq!(no_absolute.name(), "South Park - 15x06 - City Sushi");
        assert_eq!(
            south_park()
                .anime("[{Release Group}]{Series.CleanTitle}.{absolute:000}")
                .name(),
            "[SonarrTest]South.Park.100"
        );
        let mut v2 = south_park().anime("{Quality Proper}");
        v2.file.revision_version = 2;
        assert_eq!(v2.name(), "v2");
    }

    #[test]
    fn daily_air_dates() {
        let mut daily = south_park();
        daily.series = NamingSeries {
            title: "The Daily Show with Jon Stewart".to_owned(),
            series_type: NamingSeriesType::Daily,
            ..NamingSeries::default()
        };
        daily.config.daily_episode_format =
            "{Series Title} - {air-date} - {Episode Title}".to_owned();
        daily.episodes[0] = NamingEpisode {
            season_number: 1,
            episode_number: 5,
            title: "Kristen Stewart".to_owned(),
            air_date: Some("2012-12-13".to_owned()),
            absolute_episode_number: None,
        };
        assert_eq!(
            daily.name(),
            "The Daily Show with Jon Stewart - 2012-12-13 - Kristen Stewart"
        );
        daily.config.daily_episode_format =
            "{Series Title} - {Air-Date} - {Episode Title}".to_owned();
        daily.episodes[0].air_date = None;
        assert_eq!(
            daily.name(),
            "The Daily Show with Jon Stewart - Unknown - Kristen Stewart"
        );
        daily.episodes[0].season_number = 0;
        daily.config.standard_episode_format =
            "{Series Title} - S{season:00}E{episode:00} - {Episode Title}".to_owned();
        assert_eq!(
            daily.name(),
            "The Daily Show with Jon Stewart - S00E05 - Kristen Stewart"
        );
    }

    #[test]
    fn original_names_and_release_groups() {
        let mut case = south_park().standard("{Series Title} - {Original Title}");
        case.series.title = "30 Rock".to_owned();
        case.file.scene_name = Some("30.Rock.S01E01.xvid-LOL".to_owned());
        case.file.relative_path = Some("30 Rock - S01E01 - Test".to_owned());
        assert_eq!(case.name(), "30 Rock - 30.Rock.S01E01.xvid-LOL");
        case.config.standard_episode_format = "{Original Filename}".to_owned();
        assert_eq!(case.name(), "30 Rock - S01E01 - Test");
        case.config.rename_episodes = false;
        case.file.scene_name = Some("30.Rock.S01E01.xvid:LOL".to_owned());
        assert_eq!(case.name(), "30.Rock.S01E01.xvid-LOL");
        case.file.scene_name = None;
        case.file.relative_path = Some("Season 1/existing.file.mkv".to_owned());
        assert_eq!(case.name(), "existing.file");

        let mut group = south_park().standard("{Release Group}");
        group.file.release_group = None;
        assert_eq!(group.name(), "Sonarr");
        group.config.standard_episode_format = "{Episode Title}{-Release Group}".to_owned();
        assert_eq!(group.name(), "City Sushi");
    }

    #[test]
    fn multi_episode_styles() {
        let mut case =
            south_park().standard("{Series Title} - S{season:00}E{episode:00} - {Episode Title}");
        case.episodes = (1..=3)
            .map(|number| NamingEpisode {
                season_number: 15,
                episode_number: number,
                absolute_episode_number: Some(number),
                title: format!("Strawberries ({number})"),
                air_date: None,
            })
            .collect();
        for (style, expected) in [
            (
                MultiEpisodeStyle::Extend,
                "South Park - S15E01-02-03 - Strawberries",
            ),
            (
                MultiEpisodeStyle::Duplicate,
                "South Park - S15E01 - S15E02 - S15E03 - Strawberries",
            ),
            (
                MultiEpisodeStyle::Repeat,
                "South Park - S15E01E02E03 - Strawberries",
            ),
            (
                MultiEpisodeStyle::Scene,
                "South Park - S15E01-E02-E03 - Strawberries",
            ),
            (
                MultiEpisodeStyle::Range,
                "South Park - S15E01-03 - Strawberries",
            ),
            (
                MultiEpisodeStyle::PrefixedRange,
                "South Park - S15E01-E03 - Strawberries",
            ),
        ] {
            case.config.multi_episode_style = style;
            assert_eq!(case.name(), expected, "{style:?}");
        }
        case.episodes[2].title = "Other".to_owned();
        case.config.multi_episode_style = MultiEpisodeStyle::Extend;
        assert_eq!(
            case.name(),
            "South Park - S15E01-02-03 - Strawberries + Other"
        );
    }

    #[test]
    fn colons_and_long_titles() {
        let mut case = south_park().standard("{Series Title}");
        case.series.title = "CSI: Vegas".to_owned();
        for (colon, expected) in [
            (ColonReplacement::Delete, "CSI Vegas"),
            (ColonReplacement::Dash, "CSI- Vegas"),
            (ColonReplacement::SpaceDash, "CSI - Vegas"),
            (ColonReplacement::SpaceDashSpace, "CSI - Vegas"),
            (ColonReplacement::Smart, "CSI - Vegas"),
        ] {
            case.config.colon_replacement = colon;
            assert_eq!(case.name(), expected, "{colon:?}");
        }
        let mut long = south_park().standard("{Episode Title}");
        long.episodes[0].title = "a".repeat(300);
        let name = long.name();
        assert!(
            name.len() <= MAX_FILE_NAME_BYTES && name.ends_with("..."),
            "{name}"
        );
        let mut short = south_park().standard("{Series Title:6}");
        short.series.title = "Lorem Ipsum".to_owned();
        assert_eq!(short.name(), "Lor...");
    }

    /// Upstream's `CleanTitleFixture`.
    #[test]
    fn clean_titles_through_the_token() {
        for (title, expected) in [
            ("Florence + the Machine", "Florence + the Machine"),
            ("Beyoncé X10", "Beyonce X10"),
            (
                "Girlfriends' Guide to Divorce",
                "Girlfriends Guide to Divorce",
            ),
            (
                "Rule #23: Never Lie to the Kids",
                "Rule #23 Never Lie to the Kids",
            ),
            (
                "Anne Hathaway/Florence + The Machine",
                "Anne Hathaway Florence + The Machine",
            ),
            ("Chris Rock/Prince", "Chris Rock Prince"),
            ("Karma's a B*tch!", "Karmas a B-tch!"),
            (
                "Ke$ha: My Crazy Beautiful Life",
                "Ke$ha My Crazy Beautiful Life",
            ),
            ("$#*! My Dad Says", "$#-! My Dad Says"),
            ("Free! - Iwatobi Swim Club", "Free! Iwatobi Swim Club"),
            (
                "Tamara Ecclestone: Billion $$ Girl",
                "Tamara Ecclestone Billion $$ Girl",
            ),
            (
                "Marvel's Agents of S.H.I.E.L.D.",
                "Marvels Agents of S.H.I.E.L.D",
            ),
            ("Castle (2009)", "Castle 2009"),
            ("Law & Order (UK)", "Law and Order UK"),
            ("Is this okay?", "Is this okay"),
            ("[a] title", "a title"),
            ("backslash \\ backlash", "backslash backlash"),
            ("I'm the Boss", "Im the Boss"),
            ("The Title's", "The Title's"),
            ("I'm after I'm", "Im after I'm"),
            ("I've Been Caught", "Ive Been Caught"),
            ("I'm Lost", "Im Lost"),
            ("That'll Be The Day", "Thatll Be The Day"),
            ("I'd Rather Be Alone", "Id Rather Be Alone"),
            ("I Can't Die", "I Cant Die"),
            ("Won`t Get Fooled Again", "Wont Get Fooled Again"),
            ("Don’t Blink", "Dont Blink"),
            ("The ` Legend of Kings", "The Legend of Kings"),
            ("Joker: Folie à deux", "Joker Folie a deux"),
        ] {
            let mut case = south_park().standard("{Series CleanTitle}");
            case.series.title = title.to_owned();
            assert_eq!(case.name(), expected, "{title}");
        }
    }

    #[test]
    fn folders() {
        let config = NamingConfig::default();
        let series = NamingSeries {
            title: "The Show: Name".to_owned(),
            year: 2010,
            ..NamingSeries::default()
        };
        assert_eq!(series_folder(&config, &series), "The Show - Name");
        for (title, folder) in [
            ("Star Trek: Picard", "Star Trek - Picard"),
            ("Who? What/Why *Now*", "Who! What+Why -Now-"),
            ("  ...Dots  and  spaces.  ", "Dots and spaces"),
            ("A -- B", "A - B"),
        ] {
            let named = NamingSeries {
                title: title.to_owned(),
                ..NamingSeries::default()
            };
            assert_eq!(series_folder(&config, &named), folder, "{title}");
        }
        assert_eq!(season_folder(&config, &series, 3), "Season 3");
        assert_eq!(season_folder(&config, &series, 0), "Specials");
        let custom = NamingConfig {
            series_folder_format: "{Series TitleTheYear}".to_owned(),
            season_folder_format: "S{season:00}".to_owned(),
            ..NamingConfig::default()
        };
        assert_eq!(series_folder(&custom, &series), "Show - Name, The (2010)");
        assert_eq!(
            season_path(&custom, &series, "/tv/Show/", true, 2),
            "/tv/Show/S02"
        );
        assert_eq!(
            season_path(&custom, &series, "/tv/Show", false, 2),
            "/tv/Show"
        );
    }
}

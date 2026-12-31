//! Release titles and file paths to episodes: upstream's `Parser` (and
//! `SceneChecker`), ported from Sonarr (GPLv3, Copyright Team Sonarr).
//!
//! The order of the report title patterns and of every check is upstream's
//! and decides which reading wins, so it is kept as is. Indices taken from the
//! simplified title and used on the release title are UTF-16 positions, as in
//! .NET, so a title with characters outside the BMP cuts where upstream cuts.

use chrono::{Datelike, NaiveDate, TimeDelta, Utc};

use crate::language_parser::parse_languages;
use crate::parsed_episode_info::{ParsedEpisodeInfo, SeriesTitleInfo};
use crate::patterns;
use crate::quality::{DetectionSource, Quality, QualityModel};
use crate::quality_parser::{parse_quality, parse_quality_name};
use crate::release_group_parser::{parse_release_group, remove_file_extension};
use crate::text::{
    byte_index_of_utf16, parse_decimal, parse_dotnet_int, parse_number, remove_diacritics,
    utf16_index,
};
use crate::upstream_regex::{Captures, UpstreamRegex};

/// Why a matched title was given up (upstream throws, then returns null).
#[derive(Debug)]
enum Rejected {
    /// An air date that can't be (upstream's `InvalidDateException`):
    /// upstream stops trying further patterns.
    InvalidDate,
    /// A number that doesn't parse or a reversed range.
    Unparsable,
}

/// Parses a release title (upstream's `Parser.ParseTitle`). `None` when no
/// pattern reads it.
#[must_use]
pub fn parse_title(title: &str) -> Option<ParsedEpisodeInfo> {
    parse_title_on(title, Utc::now().date_naive())
}

/// [`parse_title`] with `today` deciding which air dates are too far ahead.
#[must_use]
pub fn parse_title_on(title: &str, today: NaiveDate) -> Option<ParsedEpisodeInfo> {
    if !validate_before_parsing(title) {
        return None;
    }
    let title = unreverse(title);
    let mut release_title = remove_file_extension(&title)
        .replace('【', "[")
        .replace('】', "]");
    for replace in patterns::PRE_SUBSTITUTION.iter() {
        let (_, replaced) = replace.try_replace(&release_title);
        release_title = replaced;
    }

    let mut simple_title = patterns::SIMPLE_TITLE.replace(&release_title);
    simple_title = patterns::WEBSITE_PREFIX.replace(&simple_title);
    simple_title = patterns::WEBSITE_POSTFIX.replace(&simple_title);
    simple_title = patterns::CLEAN_TORRENT_SUFFIX.replace(&simple_title);
    simple_title = patterns::CLEAN_QUALITY_BRACKETS.replace_with(&simple_title, |found| {
        let text = found.whole().as_str();
        if parse_quality_name(text).quality == Quality::UNKNOWN {
            text.to_owned()
        } else {
            String::new()
        }
    });
    if let Some(found) = patterns::SIX_DIGIT_AIR_DATE.captures(&simple_title) {
        let (year, month, day) = (
            found.value("airyear"),
            found.value("airmonth"),
            found.value("airday"),
        );
        if month != "00" || day != "00" {
            let fixed = format!("20{year}.{month}.{day}");
            let air_date = found.value("airdate").to_owned();
            simple_title = simple_title.replace(&air_date, &fixed);
        }
    }

    for regex in patterns::REPORT_TITLE.iter() {
        let matches = regex.captures_all(&simple_title);
        if matches.is_empty() {
            continue;
        }
        let mut result =
            match parse_match_collection(&matches, &simple_title, &release_title, today) {
                Ok(Some(result)) => result,
                Ok(None) => continue,
                Err(Rejected::InvalidDate | Rejected::Unparsable) => return None,
            };
        let tokens = result.release_tokens.clone().unwrap_or_default();
        if result.full_season && tokens.to_lowercase().contains("special") {
            result.full_season = false;
            result.special = true;
        }
        result.languages = parse_languages(&tokens);
        result.quality = parse_quality(&title);
        result.release_group = parse_release_group(&release_title);
        let sub_group = matches[0].value("subgroup");
        if !sub_group.trim().is_empty() {
            result.release_group = Some(sub_group.to_owned());
        }
        result.release_hash = Some(release_hash(&matches[0]));
        return Some(result);
    }
    None
}

/// A title written backwards (`p027.50E10S...`) turned around, extension kept.
fn unreverse(title: &str) -> String {
    unreverse_with(title, &patterns::REVERSED_TITLE, remove_file_extension)
}

/// A title `reversed_title` finds written backwards turned around, the
/// extension `remove_extension` drops kept at the end; any other title as
/// it is. Each library passes its own pattern and extension list.
pub(crate) fn unreverse_with(
    title: &str,
    reversed_title: &UpstreamRegex,
    remove_extension: impl Fn(&str) -> String,
) -> String {
    if !reversed_title.is_match(title) {
        return title.to_owned();
    }
    let without_extension = remove_extension(title);
    let reversed: String = without_extension.chars().rev().collect();
    let rest = title.get(without_extension.len()..).unwrap_or_default();
    format!("{reversed}{rest}")
}

/// Upstream's `ValidateBeforeParsing`: password posts, titles without a
/// letter or digit, hashes and bare season folders are refused.
fn validate_before_parsing(title: &str) -> bool {
    let lower = title.to_lowercase();
    if lower.contains("password") && lower.contains("yenc") {
        return false;
    }
    if !title.chars().any(char::is_alphanumeric) {
        return false;
    }
    let without_extension = remove_file_extension(title);
    !patterns::REJECT_HASHED_RELEASES
        .iter()
        .any(|regex| regex.is_match(&without_extension))
        && !patterns::SEASON_FOLDERS
            .iter()
            .any(|regex| regex.is_match(&without_extension))
}

/// The end of a capture as a UTF-16 index into `simple_title`; 0 when the
/// group didn't match, as upstream's `EndIndex` of a failed group.
fn end_index(simple_title: &str, captures: &Captures<'_>, name: &str) -> usize {
    captures
        .get(name)
        .map_or(0, |capture| utf16_index(simple_title, capture.end))
}

/// Upstream's `ParseMatchCollection`.
fn parse_match_collection(
    matches: &[Captures<'_>],
    simple_title: &str,
    release_title: &str,
    today: NaiveDate,
) -> Result<Option<ParsedEpisodeInfo>, Rejected> {
    let first = &matches[0];
    let series_name = first.value("title").replace(['.', '_'], " ");
    let series_name = patterns::REQUEST_INFO
        .replace_all(&series_name, "")
        .trim_matches(' ')
        .to_owned();
    let air_year = parse_dotnet_int(first.value("airyear")).unwrap_or(0);
    let mut last_index = end_index(simple_title, first, "title");

    let mut result;
    if air_year < 1900 {
        result = ParsedEpisodeInfo::new(release_title);
        result.season_numbers = vec![0];
        for group in matches {
            let episodes = group.all("episode");
            let absolutes = group.all("absoluteepisode");
            if let (Some(first_episode), Some(last_episode)) = (episodes.first(), episodes.last()) {
                let low = parse_number(first_episode.as_str()).ok_or(Rejected::Unparsable)?;
                let high = parse_number(last_episode.as_str()).ok_or(Rejected::Unparsable)?;
                if low > high {
                    return Ok(None);
                }
                result.episode_numbers = (low..=high).collect();
                last_index = last_index.max(utf16_index(simple_title, last_episode.end));
                if group.success("special") {
                    result.special = true;
                }
                if group.success("splitepisode") {
                    result.is_split_episode = true;
                }
            }
            if let (Some(first_absolute), Some(last_absolute)) =
                (absolutes.first(), absolutes.last())
            {
                let low = parse_decimal(first_absolute.as_str()).ok_or(Rejected::Unparsable)?;
                let high = parse_decimal(last_absolute.as_str()).ok_or(Rejected::Unparsable)?;
                if low > high {
                    return Ok(None);
                }
                if low.fract() != 0.0 || high.fract() != 0.0 {
                    if absolutes.len() != 1 {
                        // Several numbers aren't allowed for specials.
                        return Ok(None);
                    }
                    result.special_absolute_episode_numbers = vec![low];
                    result.special = true;
                    last_index = last_index.max(utf16_index(simple_title, first_absolute.end));
                } else {
                    let (low, high) = (whole(low)?, whole(high)?);
                    result.absolute_episode_numbers = (low..=high).collect();
                    if group.success("special") {
                        result.special = true;
                    }
                    last_index = last_index.max(utf16_index(simple_title, last_absolute.end));
                }
            }
            if episodes.is_empty() && absolutes.is_empty() {
                // Extras and subpacks are flagged so they can be filtered out;
                // partial season packs carry their part.
                if !first.value("extras").trim().is_empty() {
                    result.is_season_extra = true;
                }
                let season_part = first.value("seasonpart");
                if !season_part.trim().is_empty() {
                    result.season_part =
                        parse_dotnet_int(season_part).ok_or(Rejected::Unparsable)?;
                    result.is_partial_season = true;
                } else if first.success("special") {
                    result.special = true;
                } else {
                    result.full_season = true;
                }
            }
            if episodes.len() == 2
                && first.success("episodecount")
                && episodes.last().map(|e| e.as_str()) == Some(first.value("episodecount"))
            {
                result.episode_numbers = Vec::new();
                result.full_season = true;
            }
        }

        let mut seasons = Vec::new();
        for season in first.all("season") {
            if let Some(number) = parse_dotnet_int(season.as_str()) {
                seasons.push(number);
                last_index = last_index.max(utf16_index(simple_title, season.end));
            }
        }
        seasons.sort_unstable();
        seasons.dedup();
        match seasons.as_slice() {
            [] => {
                // No season and not absolute-only: a mini series, season 1.
                if result.absolute_episode_numbers.is_empty() && !result.episode_numbers.is_empty()
                {
                    result.season_numbers = vec![1];
                    result.is_mini_series = true;
                }
            }
            [low, high] => result.season_numbers = (*low..=*high).collect(),
            _ => result.season_numbers = seasons,
        }
    } else {
        let (month, day) = daily_month_and_day(first)?;
        // Month above 12: day and month swapped (a scene mistake).
        let (month, day) = if month > 12 {
            (day, month)
        } else {
            (month, day)
        };
        let air_date = u32::try_from(month)
            .ok()
            .zip(u32::try_from(day).ok())
            .and_then(|(month, day)| NaiveDate::from_ymd_opt(air_year, month, day))
            .ok_or(Rejected::InvalidDate)?;
        // Early releases are fine; dates far ahead are parse errors.
        if air_date > today + TimeDelta::days(14) {
            return Err(Rejected::InvalidDate);
        }
        // Before 1970 only with a title year (Plex DVR format).
        if air_date.year() < 1970 && first.value("titleyear").trim().is_empty() {
            return Err(Rejected::InvalidDate);
        }
        for group in ["airyear", "airmonth", "airday"] {
            last_index = last_index.max(end_index(simple_title, first, group));
        }
        result = ParsedEpisodeInfo::new(release_title);
        result.season_numbers = vec![0];
        result.air_date = Some(air_date.format("%Y-%m-%d").to_string());
        if first.success("part") {
            result.daily_part =
                Some(parse_dotnet_int(first.value("part")).ok_or(Rejected::Unparsable)?);
        }
    }

    result.release_tokens = Some(match byte_index_of_utf16(release_title, last_index) {
        Some(at) if last_index < release_title.encode_utf16().count() => {
            release_title[at..].to_owned()
        }
        _ => release_title.to_owned(),
    });
    result.series_title_info = series_title_info(&series_name, first);
    result.series_title = series_name;
    Ok(Some(result))
}

fn whole(value: f64) -> Result<i32, Rejected> {
    if value.fract() == 0.0 && value >= f64::from(i32::MIN) && value <= f64::from(i32::MAX) {
        // In range and whole, so the conversion is exact.
        Ok(value as i32)
    } else {
        Err(Rejected::Unparsable)
    }
}

const SHORT_MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// Month and day of a daily match: ambiguous `MM-DD`/`DD-MM`, a short month
/// name, or plain groups.
fn daily_month_and_day(found: &Captures<'_>) -> Result<(i32, i32), Rejected> {
    let number = |name: &str| parse_dotnet_int(found.value(name)).ok_or(Rejected::Unparsable);
    if found.success("ambiguousairmonth") && found.success("ambiguousairday") {
        let (month, day) = (number("ambiguousairmonth")?, number("ambiguousairday")?);
        if day <= 12 && month <= 12 {
            return Err(Rejected::InvalidDate);
        }
        return Ok((month, day));
    }
    if found.success("shortairmonth") {
        let name = found.value("shortairmonth").to_lowercase();
        let month = SHORT_MONTHS
            .iter()
            .position(|short| *short == name)
            .ok_or(Rejected::InvalidDate)?;
        let month = i32::try_from(month + 1).map_err(|_| Rejected::InvalidDate)?;
        return Ok((month, number("airday")?));
    }
    Ok((number("airmonth")?, number("airday")?))
}

/// Upstream's `GetSeriesTitleInfo`.
fn series_title_info(title: &str, found: &Captures<'_>) -> SeriesTitleInfo {
    let mut info = SeriesTitleInfo {
        title: title.to_owned(),
        ..SeriesTitleInfo::default()
    };
    match patterns::YEAR_IN_TITLE.captures(title) {
        Some(year) => {
            info.title_without_year = year.value("title").to_owned();
            info.year = parse_dotnet_int(year.value("year")).unwrap_or(0);
        }
        None => info.title_without_year = title.to_owned(),
    }
    if let Some(components) = patterns::TITLE_COMPONENTS.captures(&info.title_without_year) {
        info.all_titles = Some(
            components
                .all("title")
                .iter()
                .map(|c| c.as_str().to_owned())
                .collect(),
        );
    } else {
        let titles = found.all("title");
        if titles.len() > 1 {
            info.all_titles = Some(
                titles
                    .iter()
                    .map(|c| c.as_str().replace(['.', '_'], " "))
                    .collect(),
            );
        }
    }
    info
}

/// Upstream's `GetReleaseHash`: `""` without one, as upstream.
fn release_hash(found: &Captures<'_>) -> String {
    let Some(hash) = found.get("hash") else {
        return String::new();
    };
    let value = hash.as_str().trim_matches(['[', ']', '(', ')']);
    if value == "1280x720" {
        String::new()
    } else {
        value.to_owned()
    }
}

/// A folder named as one season's release (`Show.S03.2160p-GROUP`): its
/// series title, followed by a space when there is one, the season, and
/// the folder's own reading (for its quality and group).
/// Upstream reads episode-only file names (`E01.Title.mkv`) only in
/// folders named for the season (`Season 3`); in a season pack's folder
/// it reads them as the whole season and refuses them (D253).
fn season_pack_folder(directory: &str) -> Option<(String, String, ParsedEpisodeInfo)> {
    let folder = parse_title(directory)?;
    let [season] = folder.season_numbers.as_slice() else {
        return None;
    };
    let pack = folder.full_season
        && !folder.is_partial_season
        && !folder.is_season_extra
        && !folder.special
        && folder.episode_numbers.is_empty()
        && folder.absolute_episode_numbers.is_empty();
    pack.then(|| {
        let title = if folder.series_title.is_empty() {
            String::new()
        } else {
            format!("{} ", folder.series_title)
        };
        (title, season.to_string(), folder.clone())
    })
}

/// A file name made of an episode and a title (`E03.4-5-1.mkv`,
/// `E04E05.Title.mkv`, `E04-05.mkv`): the first and last episode and the
/// rest. Unlike upstream's `SimpleEpisodeNumberRegex`, the `E` is needed
/// and the title may start with digits.
fn episode_only_name(file_name: &str) -> Option<(i32, i32, &str)> {
    fn number(text: &str) -> Option<(i32, &str)> {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=3).contains(&digits) {
            return None;
        }
        Some((text[..digits].parse().ok()?, &text[digits..]))
    }
    let rest = file_name
        .strip_prefix('E')
        .or_else(|| file_name.strip_prefix('e'))?;
    let (low, mut rest) = number(rest)?;
    let mut high = low;
    if let Some(next) = rest
        .strip_prefix(['E', 'e', '-'])
        .and_then(|after| after.strip_prefix(['E', 'e']).or(Some(after)))
        .and_then(number)
    {
        (high, rest) = next;
    }
    match rest.chars().next() {
        None => Some((low, high, "")),
        Some('.' | '_' | ' ') => Some((low, high, &rest[1..])),
        Some(_) => None,
    }
}

/// A file's episode info from its name, falling back on its folder
/// (upstream's `Parser.ParsePath`). Both `/` and `\` separate folders.
#[must_use]
pub fn parse_path(path: &str) -> Option<ParsedEpisodeInfo> {
    let (directory, file_name) = split_path(path);
    let mut file_name = file_name.to_owned();
    for replace in patterns::PATH_PRE_SUBSTITUTION.iter() {
        let (_, replaced) = replace.try_replace(&file_name);
        file_name = replaced;
    }
    let mut result = parse_title(&file_name);

    // Folder and file parsed apart, combined when both parse.
    if let (Some(numbers), Some(directory)) = (
        patterns::SIMPLE_EPISODE_NUMBER.captures(&file_name),
        directory,
    ) && result
        .as_ref()
        .is_none_or(|r| r.is_mini_series || !r.absolute_episode_numbers.is_empty())
        && let Some(season) = patterns::SEASON_FOLDER
            .captures(directory)
            .filter(|s| s.success("season"))
    {
        let episodes = numbers.all("episode");
        let low = episodes.first().and_then(|e| parse_number(e.as_str()));
        let high = episodes.last().and_then(|e| parse_number(e.as_str()));
        if let (Some(low), Some(high)) = (low, high) {
            let mut path_title = format!("S{}E{low:02}", season.value("season"));
            if low != high {
                path_title.push_str(&format!("-E{high:02}"));
            }
            if numbers.success("remaining") {
                path_title.push(' ');
                path_title.push_str(numbers.value("remaining"));
            }
            return parse_title(&path_title);
        }
    }

    let Some(directory) = directory else {
        return result;
    };
    // D253: an episode-only name in a season pack's folder.
    if result
        .as_ref()
        .is_none_or(|r| r.is_mini_series || !r.absolute_episode_numbers.is_empty())
        && let Some((low, high, rest)) = episode_only_name(&file_name)
        && let Some((title, season, folder)) = season_pack_folder(directory)
    {
        let mut path_title = format!("{title}S{season}E{low:02}");
        if low != high {
            path_title.push_str(&format!("-E{high:02}"));
        }
        if !rest.is_empty() {
            path_title.push(' ');
            path_title.push_str(rest);
        }
        // The name has no quality but its extension's; the pack's folder
        // names it, and its group.
        return parse_title(&path_title).map(|mut parsed| {
            let named = |quality: &QualityModel| {
                quality.source_detection_source == DetectionSource::Name
                    || quality.resolution_detection_source == DetectionSource::Name
            };
            if !named(&parsed.quality) && named(&folder.quality) {
                parsed.quality = folder.quality;
            }
            if folder.release_group.is_some() {
                parsed.release_group = folder.release_group;
            }
            parsed
        });
    }
    if result.is_none() {
        let stem = file_name
            .rfind('.')
            .map_or(file_name.as_str(), |at| &file_name[..at]);
        if let Some(number) = parse_dotnet_int(stem) {
            result = parse_title(directory).and_then(|mut parsed| {
                if parsed.absolute_episode_numbers.contains(&number) {
                    parsed.absolute_episode_numbers = vec![number];
                    Some(parsed)
                } else if parsed.episode_numbers.contains(&number) {
                    parsed.episode_numbers = vec![number];
                    Some(parsed)
                } else {
                    None
                }
            });
        }
    }
    if result.is_none() {
        result = parse_title(&format!("{directory} {file_name}"));
    }
    if result.is_none() {
        let extension = file_name.rfind('.').map_or("", |at| &file_name[at..]);
        result = parse_title(&format!("{directory}{extension}"));
    }
    result
}

/// The parent folder's name and the file name.
fn split_path(path: &str) -> (Option<&str>, &str) {
    let mut parts = path.rsplitn(3, ['/', '\\']);
    let file = parts.next().unwrap_or(path);
    let directory = parts.next().filter(|name| !name.is_empty());
    (directory, file)
}

/// The season a folder name stands for (`Season 2`, `S02`, a season pack name).
#[must_use]
pub fn parse_season_folder(folder_name: &str) -> Option<i32> {
    if let Some(found) = patterns::SEASON_FOLDER.captures(folder_name)
        && found.success("season")
    {
        return parse_number(found.value("season"));
    }
    parse_title(folder_name)
        .filter(|parsed| parsed.full_season && parsed.season_numbers.len() == 1)
        .map(|parsed| parsed.season_numbers[0])
}

/// A season pack named after the season's own title, with no numbers
/// (anime): the series is found later from scene mappings (upstream's
/// `ParseSeasonTitle`). `None` for specials or titles with leftover brackets.
#[must_use]
pub fn parse_season_title(title: &str) -> Option<ParsedEpisodeInfo> {
    let release_title = remove_file_extension(title);
    if patterns::ANIME_SPECIAL_MARKER.is_match(&release_title) {
        return None;
    }
    let series_title = patterns::ANIME_SEASON_RELEASE_METADATA.replace_all(&release_title, " ");
    let series_title = patterns::DUPLICATE_SPACES.replace_all(&series_title, " ");
    let series_title = series_title.trim();
    if series_title.is_empty() || series_title.contains(['[', ']', '(', ')', '{', '}']) {
        return None;
    }
    let mut result = ParsedEpisodeInfo::new(&release_title);
    result.series_title = series_title.to_owned();
    result.series_title_info = SeriesTitleInfo {
        title: series_title.to_owned(),
        title_without_year: series_title.to_owned(),
        year: 0,
        all_titles: None,
    };
    result.full_season = true;
    result.is_season_title = true;
    result.languages = parse_languages(&release_title);
    result.quality = parse_quality(title);
    result.release_group = parse_release_group(&release_title);
    Some(result)
}

/// The series title of a release, or the cleaned title when it doesn't parse.
#[must_use]
pub fn parse_series_name(title: &str) -> String {
    parse_title(title).map_or_else(|| clean_series_title(title), |parsed| parsed.series_title)
}

/// Upstream's `CleanSeriesTitle`: letters and digits only, lowercase, without
/// diacritics or inner articles; all-digit titles stay as they are.
#[must_use]
pub fn clean_series_title(title: &str) -> String {
    if title.trim().is_empty() {
        return title.to_owned();
    }
    let digits = title.strip_prefix(['+', '-']).unwrap_or(title);
    if !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
        && title.parse::<i64>().is_ok()
    {
        return title.to_owned();
    }
    let title = patterns::PERCENT.replace_all(title, "percent");
    remove_diacritics(&patterns::NORMALIZE.replace(&title).to_lowercase())
}

/// Upstream's `NormalizeEpisodeTitle`, for comparing episode titles.
#[must_use]
pub fn normalize_episode_title(title: &str) -> String {
    let mut title = title.to_owned();
    if let Some(found) = patterns::SPECIAL_EPISODE_TITLE
        .iter()
        .find_map(|regex| regex.captures(&title))
    {
        title = found.value("episodetitle").to_owned();
    }
    let title = patterns::PART.replace_all(&title, "");
    let title = patterns::PUNCTUATION.replace_all(&title, " ");
    let title = patterns::DUPLICATE_SPACES.replace_all(&title, " ");
    title.trim().to_lowercase()
}

/// Upstream's `NormalizeTitle`: no punctuation, no leading article, lowercase.
#[must_use]
pub fn normalize_title(title: &str) -> String {
    let title = patterns::PUNCTUATION.replace_all(title, "");
    let title = patterns::ARTICLE_WORD.replace_all(&title, "");
    let title = patterns::DUPLICATE_SPACES.replace_all(&title, " ");
    title.trim().to_lowercase()
}

/// `tt` plus at least seven digits, or `None` for anything that isn't an
/// IMDb id (upstream's `NormalizeImdbId`).
#[must_use]
pub fn normalize_imdb_id(imdb_id: &str) -> Option<String> {
    let digits = imdb_id.strip_prefix("tt").unwrap_or(imdb_id);
    let valid =
        !digits.is_empty() && digits.len() <= 10 && digits.chars().all(|c| c.is_ascii_digit());
    if !valid || imdb_id.len() <= 2 {
        return None;
    }
    Some(format!("tt{digits:0>7}"))
}

/// Whether the title marks several audio languages (`MULTi`).
#[must_use]
pub fn has_multiple_languages(title: &str) -> bool {
    patterns::MULTI.is_match(title)
}

/// Whether a title looks like an unaltered scene name (upstream's
/// `SceneChecker.IsSceneTitle`): dotted, no spaces, and parsing to a series,
/// a group and a quality. Prefers false negatives.
#[must_use]
pub fn is_scene_title(title: &str) -> bool {
    if !title.contains('.') || title.contains(' ') {
        return false;
    }
    parse_title(title).is_some_and(|parsed| {
        parsed.release_group.is_some()
            && parsed.quality.quality != Quality::UNKNOWN
            && !parsed.series_title.trim().is_empty()
    })
}

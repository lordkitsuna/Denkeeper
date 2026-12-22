//! Album releases and track files by name: Lidarr's `Parser`
//! (`ParseAlbumTitle`, `ParseAlbumTitleWithSearchCriteria`,
//! `ParseMusicTitle`, `ParseMusicPath`, `ParseReleaseGroup` and the title
//! cleaning the matching uses; D177). The patterns and the order they are
//! tried in are upstream's and decide ties, so they are kept as is.
//! Ported from Lidarr (GPLv3, Copyright Team Lidarr).

use std::sync::LazyLock;

use chrono::Datelike;

use crate::music_quality_parser::{MusicQualityModel, is_music_extension, parse_music_quality};
use crate::music_title::clean_artist_name;
use crate::text::{parse_dotnet_int, remove_accent};
use crate::upstream_regex::{Captures, Options, UpstreamRegex};

const IGNORE_CASE: Options = Options::IGNORE_CASE;

macro_rules! pattern {
    ($name:ident, $pattern:expr, $options:expr) => {
        static $name: LazyLock<UpstreamRegex> =
            LazyLock::new(|| UpstreamRegex::fixed($pattern, $options));
    };
}

/// Upstream's `ReportMusicTitleRegex`, in its order.
static REPORT_MUSIC_TITLE: LazyLock<Vec<UpstreamRegex>> = LazyLock::new(|| {
    [
        // Track with artist (01 - artist - trackName)
        r"(?<trackNumber>\d*){0,1}([-| ]{0,1})(?<artist>[a-zA-Z0-9, ().&_]*)[-| ]{0,1}(?<trackName>[a-zA-Z0-9, ().&_]+)",
        // Track without artist (01 - trackName)
        r"(?<trackNumber>\d*)[-| .]{0,1}(?<trackName>[a-zA-Z0-9, ().&_]+)",
        // Track without trackNumber or artist(trackName)
        r"(?<trackNumber>\d*)[-| .]{0,1}(?<trackName>[a-zA-Z0-9, ().&_]+)",
        // Track without trackNumber and  with artist(artist - trackName)
        r"(?<trackNumber>\d*)[-| .]{0,1}(?<trackName>[a-zA-Z0-9, ().&_]+)",
        // Track with artist and starting title (01 - artist - trackName)
        r"(?<trackNumber>\d*){0,1}[-| ]{0,1}(?<artist>[a-zA-Z0-9, ().&_]*)[-| ]{0,1}(?<trackName>[a-zA-Z0-9, ().&_]+)",
    ]
    .into_iter()
    .map(|pattern| UpstreamRegex::fixed(pattern, IGNORE_CASE))
    .collect()
});

/// Upstream's `ReportAlbumTitleRegex`, in its order.
static REPORT_ALBUM_TITLE: LazyLock<Vec<UpstreamRegex>> = LazyLock::new(|| {
    [
        // ruTracker - (Genre) [Source]? Artist - Discography
        r"^(?:\(.+?\))(?:\W*(?:\[(?<source>.+?)\]))?\W*(?<artist>.+?)(?: - )(?<discography>Discography|Discografia).+?(?<startyear>\d{4}).+?(?<endyear>\d{4})",
        // Artist - Discography with two years
        r"^(?<artist>.+?)(?: - )(?:.+?)?(?<discography>Discography|Discografia).+?(?<startyear>\d{4}).+?(?<endyear>\d{4})",
        // Artist - Discography with end year
        r"^(?<artist>.+?)(?: - )(?:.+?)?(?<discography>Discography|Discografia).+?(?<endyear>\d{4})",
        // Artist Discography with two years
        r"^(?<artist>.+?)\W*(?<discography>Discography|Discografia).+?(?<startyear>\d{4}).+?(?<endyear>\d{4})",
        // Artist Discography with end year
        r"^(?<artist>.+?)\W*(?<discography>Discography|Discografia).+?(?<endyear>\d{4})",
        // Artist Discography
        r"^(?<artist>.+?)\W*(?<discography>Discography|Discografia)",
        // ruTracker - (Genre) [Source]? Artist - Album - Year
        r"^(?:\(.+?\))(?:\W*(?:\[(?<source>.+?)\]))?\W*(?<artist>.+?)(?: - )(?<album>.+?)(?: - )(?<releaseyear>\d{4})",
        // Artist-Album-Version-Source-Year
        r"^(?<artist>.+?)[-](?<album>.+?)[-](?:[\(|\[]?)(?<version>.+?(?:Edition)?)(?:[\)|\]]?)[-](?<source>\d?CD|WEB).+?(?<releaseyear>\d{4})",
        // Artist-Album-Source-Year
        r"^(?<artist>.+?)[-](?<album>.+?)[-](?<source>\d?CD|WEB).+?(?<releaseyear>\d{4})",
        // Artist - Album (Year) Strict
        r"^(?:(?<artist>.+?)(?: - )+)(?<album>.+?)\W*\([^\[\]]*?(?<releaseyear>\d{4})",
        // Artist - Album (Year)
        r"^(?:(?<artist>.+?)(?: - )+)(?<album>.+?)\W*\((?<releaseyear>\d{4})",
        // Artist - Album - Year [something]
        r"^(?:(?<artist>.+?)(?: - )+)(?<album>.+?)\W*(?: - )(?<releaseyear>\d{4})\W*(?:\(|\[)",
        // Artist - Album [something] or Artist - Album (something)
        r"^(?:(?<artist>.+?)(?: - )+)(?<album>.+?)\W*(?:\(|\[)",
        // Artist - Album Year
        r"^(?:(?<artist>.+?)(?: - )+)(?<album>.+?)\W*(?<releaseyear>\d{4})",
        // Artist-Album (Year) Strict
        r"^(?:(?<artist>.+?)(?:-)+)(?<album>.+?)\W*\([^\[\]]*?(?<releaseyear>\d{4})",
        // Artist-Album (Year)
        r"^(?:(?<artist>.+?)(?:-)+)(?<album>.+?)\W*\((?<releaseyear>\d{4})",
        // Artist-Album [something] or Artist-Album (something)
        r"^(?:(?<artist>.+?)(?:-)+)(?<album>.+?)\W*(?:\(|\[)",
        // Artist-Album-something-Year
        r"^(?:(?<artist>.+?)(?:-)+)(?<album>.+?)(?:-.+?)(?<releaseyear>\d{4})",
        // Artist-Album Year
        r"^(?:(?<artist>.+?)(?:-)+)(?:(?<album>.+?)(?:-)+)(?<releaseyear>\d{4})",
        // Artist - Year - Album
        r"^(?:(?<artist>.+?)(?:-))(?<releaseyear>\d{4})(?:-)(?<album>[^-]+)",
        // Hyphen with spaces between artist - year - album
        r"^(?:(?<artist>.+?)(?:\s?-\s?))(?<releaseyear>\d{4})(?:\s?-\s?)(?<album>[^-]+)",
    ]
    .into_iter()
    .map(|pattern| UpstreamRegex::fixed(pattern, IGNORE_CASE))
    .collect()
});

/// Upstream's `RejectHashedReleasesRegex`.
static REJECT_HASHED_RELEASES: LazyLock<Vec<UpstreamRegex>> = LazyLock::new(|| {
    [
        (r"^[0-9a-zA-Z]{32}", Options::NONE),
        (r"^[a-z0-9]{24}$", Options::NONE),
        (r"^[A-Z]{11}\d{3}$", Options::NONE),
        (r"^[a-z]{12}\d{3}$", Options::NONE),
        (r"^Backup_\d{5,}S\d{2}-\d{2}$", Options::NONE),
        (r"^123$", Options::NONE),
        (r"^abc$", IGNORE_CASE),
        (r"^b00bs$", IGNORE_CASE),
    ]
    .into_iter()
    .map(|(pattern, options)| UpstreamRegex::fixed(pattern, options))
    .collect()
});

pattern!(FILE_EXTENSION, r"\.[a-z0-9]{2,4}$", IGNORE_CASE);
pattern!(
    SIMPLE_TITLE,
    r"(?:(480|720|1080|2160|320)[ip]|[xh][\W_]?26[45]|DD\W?5\W1|[<>*|]|848x480|1280x720|1920x1080|3840x2160|4096x2160|(8|10)b(it)?)\s*",
    IGNORE_CASE
);
pattern!(
    WEBSITE_PREFIX,
    r"^(?:\[\s*)?(?:www\.)?[-a-z0-9-]{1,256}\.(?:[a-z]{2,6}\.[a-z]{2,6}|xn--[a-z0-9-]{4,}|[a-z]{2,})\b(?:\s*\]|[ -]{2,})[ -]*",
    IGNORE_CASE
);
pattern!(
    WEBSITE_POSTFIX,
    r"(?:\[\s*)?(?:www\.)?[-a-z0-9-]{1,256}\.(?:xn--[a-z0-9-]{4,}|[a-z]{2,6})\b(?:\s*\])$",
    IGNORE_CASE
);
pattern!(RELEASE_TOKEN_PREFIX, r"^(\[(TR24|OF)\])*\s*", IGNORE_CASE);
pattern!(
    AIR_DATE,
    r"^(.*?)(?<!\d)((?<airyear>\d{4})[_.-](?<airmonth>[0-1][0-9])[_.-](?<airday>[0-3][0-9])|(?<airmonth>[0-1][0-9])[_.-](?<airday>[0-3][0-9])[_.-](?<airyear>\d{4}))(?!\d)",
    IGNORE_CASE
);
pattern!(
    SIX_DIGIT_AIR_DATE,
    r"(?<=[_.-])(?<airdate>(?<!\d)(?<airyear>[1-9]\d{1})(?<airmonth>[0-1][0-9])(?<airday>[0-3][0-9]))(?=[_.-])",
    IGNORE_CASE
);
pattern!(
    CLEAN_RELEASE_GROUP,
    r"^(.*?[-._ ])|(-(RP|1|NZBGeek|Obfuscated|Scrambled|sample|Pre|postbot|xpost|Rakuv[a-z0-9]*|WhiteRev|BUYMORE|AsRequested|AlternativeToRequested|GEROV|Z0iDS3N|Chamele0n|4P|4Planet|AlteZachen|RePACKPOST))+$",
    IGNORE_CASE
);
pattern!(
    CLEAN_TORRENT_SUFFIX,
    r"\[(?:ettv|rartv|rarbg|cttv)\]$",
    IGNORE_CASE
);
pattern!(
    RELEASE_GROUP,
    r"-(?<releasegroup>[a-z0-9]+(?!.+?(?:MP3|ALAC|FLAC|WEB)))(?<!.*?MP3|ALAC|FLAC|WEB)(?:\b|[-._ ]|$)|[-._ ]\[(?<releasegroup>[a-z0-9]+)\]$",
    IGNORE_CASE
);
pattern!(
    ANIME_RELEASE_GROUP,
    r"^(?:\[(?<subgroup>(?!\s).+?(?<!\s))\](?:_|-|\s|\.)?)",
    IGNORE_CASE
);
pattern!(
    EXCEPTION_RELEASE_GROUP_EXACT,
    r"(?<releasegroup>(?:D\-Z0N3|Fight-BB|VARYG|E\.N\.D)\b)",
    IGNORE_CASE
);
pattern!(
    EXCEPTION_RELEASE_GROUP,
    r"(?<=[._ \[])(?<releasegroup>(Silence|afm72|Panda|Ghost|MONOLITH|Tigole|Joy|ImE|UTR|t3nzin|Anime Time|Project Angel|Hakata Ramen|HONE|Vyndros|SEV|Garshasp|Kappa|Natty|RCVR|SAMPA|YOGI|r00t|EDGE2020|RZeroX)(?=\]|\)))",
    IGNORE_CASE
);
pattern!(PUNCTUATION, r"[^\w\s]", Options::NONE);
pattern!(
    SPECIAL_EPISODE_WORD,
    r"\b(part|special|edition|christmas)\b\s?",
    IGNORE_CASE
);
pattern!(DUPLICATE_SPACES, r"\s{2,}", Options::NONE);
pattern!(REQUEST_INFO, r"\[.+?\]", Options::NONE);
pattern!(
    COMMON_TAG_CREDIT,
    r"(\[|\()*\b((featuring|feat.|feat|ft|ft.|produced by)\s{1}){1}\s*.*(\]|\))*",
    IGNORE_CASE
);
pattern!(
    COMMON_TAG_EDITION,
    r"(?:\(|\[)(?:[^\(\[]*)(?:version|limited|deluxe|single|clean|album|special|bonus|promo|remaster(ed)?)(?:[^\)\]]*)(?:\)|\])",
    IGNORE_CASE
);
pattern!(ROUND_BRACKETS, r"\(.*\)", Options::NONE);
pattern!(SQUARE_BRACKETS, r"\[.*\]", Options::NONE);
pattern!(AFTER_DASH, r"[-:].*", Options::NONE);

/// How sure a release's year is (Lidarr's `YearMatchConfidence`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum YearMatchConfidence {
    #[default]
    None,
    /// A year outside 1900 to next year: not kept.
    Low,
    /// 1900 to 1949, or next year.
    Medium,
    /// 1950 to this year.
    High,
}

/// What an album release's title says (Lidarr's `ParsedAlbumInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAlbumInfo {
    /// The title without a known file extension.
    pub release_title: String,
    /// `Discography` for a discography.
    pub album_title: String,
    pub artist_name: String,
    pub quality: MusicQualityModel,
    /// The year as text, empty without one (upstream's `ReleaseDate`).
    pub release_date: String,
    pub release_year: Option<i32>,
    pub year_confidence: YearMatchConfidence,
    pub discography: bool,
    /// 0 when the title gives no start year.
    pub discography_start: i32,
    /// 0 when the title gives no end year.
    pub discography_end: i32,
    pub release_group: Option<String>,
    /// Empty when the title has none (no album pattern captures one).
    pub release_version: String,
}

/// What a track file's name says (the part of Lidarr's `ParsedTrackInfo`
/// its name parser fills; the tag fields come with the import).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTrackInfo {
    pub artist_title: String,
    pub quality: MusicQualityModel,
}

/// Upstream's `ParseAlbumTitle`: the first album pattern that matches the
/// simplified title decides artist, album, year or discography years;
/// `None` for hashes and titles no pattern reads.
#[must_use]
pub fn parse_album_title(title: &str) -> Option<ParsedAlbumInfo> {
    if !validate_before_parsing(title) {
        return None;
    }
    let release_title = remove_file_extension(title);
    let simple_title = fix_air_dates(simplify(&release_title));
    REPORT_ALBUM_TITLE.iter().find_map(|regex| {
        let found = regex.captures(&simple_title)?;
        Some(album_info(&found, title, &release_title))
    })
}

/// Upstream's `ParseAlbumTitleWithSearchCriteria`: the title read as the
/// searched artist followed, anywhere later, by one of the searched
/// albums (accents ignored, any non-word character standing for a
/// space; "Various Artists" as `VA`).
#[must_use]
pub fn parse_album_title_with_search_criteria(
    title: &str,
    artist_name: &str,
    album_titles: &[&str],
) -> Option<ParsedAlbumInfo> {
    if !validate_before_parsing(title) {
        return None;
    }
    AlbumSearchPattern::new(artist_name, album_titles)?.parse(title)
}

/// [`parse_album_title_with_search_criteria`]'s pattern for one search,
/// compiled once for all the search's release titles (D181).
pub struct AlbumSearchPattern {
    regex: UpstreamRegex,
}

impl AlbumSearchPattern {
    /// The pattern of an artist's name and the searched album titles;
    /// `None` when it doesn't compile.
    #[must_use]
    pub fn new(artist_name: &str, album_titles: &[&str]) -> Option<Self> {
        let artist_name = if artist_name == "Various Artists" {
            "VA".to_owned()
        } else {
            remove_accent(artist_name)
        };
        let escaped_artist = regex_escape(&remove_accent(&artist_name)).replace(r"\ ", r"[\W_]");
        let escaped_albums = album_titles
            .iter()
            .map(|album| regex_escape(&remove_accent(album)))
            .collect::<Vec<_>>()
            .join("|")
            .replace(r"\ ", r"[\W_]");
        let pattern = format!(
            r"^(\W*|\b)(?<artist>{escaped_artist})(\W*|\b).*(\W*|\b)(?<album>{escaped_albums})(\W*|\b)"
        );
        Some(Self {
            regex: UpstreamRegex::new(&pattern, IGNORE_CASE).ok()?,
        })
    }

    /// [`parse_album_title_with_search_criteria`] by this pattern.
    #[must_use]
    pub fn parse(&self, title: &str) -> Option<ParsedAlbumInfo> {
        if !validate_before_parsing(title) {
            return None;
        }
        let release_title = remove_file_extension(title);
        let simple_title = simplify(&release_title);
        let found = self.regex.captures(&simple_title)?;
        Some(album_info(&found, title, &release_title))
    }
}

/// Upstream's `ParseArtistName`: a release's artist, or the clean title
/// when no album pattern reads it.
#[must_use]
pub fn parse_artist_name(title: &str) -> String {
    parse_album_title(title).map_or_else(|| clean_artist_name(title), |parsed| parsed.artist_name)
}

/// Upstream's `ParseMusicPath`: the file's folder and name together, then
/// the folder with the file's extension. Both `/` and `\` separate
/// folders.
#[must_use]
pub fn parse_music_path(path: &str) -> Option<ParsedTrackInfo> {
    let mut segments = path.rsplitn(3, ['/', '\\']);
    let file_name = segments.next().unwrap_or(path);
    let directory = segments.next().unwrap_or_default();
    if let Some(result) = parse_music_title(&format!("{directory} {file_name}")) {
        return Some(result);
    }
    let extension = match file_name.rfind('.') {
        Some(at) if at + 1 < file_name.len() => &file_name[at..],
        _ => "",
    };
    parse_music_title(&format!("{directory}{extension}"))
}

/// Upstream's `ParseMusicTitle`: a track file's artist (its first track
/// pattern reads nearly any name), with the acronym handling upstream
/// copied from Radarr.
#[must_use]
pub fn parse_music_title(title: &str) -> Option<ParsedTrackInfo> {
    if !validate_before_parsing(title) {
        return None;
    }
    let release_title = remove_file_extension(title)
        .replace('【', "[")
        .replace('】', "]");
    let simple_title = fix_air_dates(simplify(&release_title));
    REPORT_MUSIC_TITLE.iter().find_map(|regex| {
        let found = regex.captures(&simple_title)?;
        Some(ParsedTrackInfo {
            artist_title: track_artist(found.value("artist")),
            quality: parse_music_quality(title, None, 0, 0),
        })
    })
}

/// Upstream's `ParseReleaseGroup`: a leading `[group]`, one of its
/// exception groups, or the last `-group`; never a number.
#[must_use]
pub fn parse_release_group(title: &str) -> Option<String> {
    let title = remove_file_extension(title.trim());
    let title = WEBSITE_PREFIX.replace_all(&title, "");
    let title = RELEASE_TOKEN_PREFIX.replace_all(&title, "");
    if let Some(found) = ANIME_RELEASE_GROUP.captures(&title) {
        return Some(found.value("subgroup").to_owned());
    }
    let title = CLEAN_RELEASE_GROUP.replace_all(&title, "");
    for regex in [&*EXCEPTION_RELEASE_GROUP, &*EXCEPTION_RELEASE_GROUP_EXACT] {
        if let Some(last) = regex.captures_all(&title).last() {
            return Some(last.value("releasegroup").to_owned());
        }
    }
    let matches = RELEASE_GROUP.captures_all(&title);
    let group = matches.last()?.value("releasegroup");
    parse_dotnet_int(group).is_none().then(|| group.to_owned())
}

/// Upstream's `RemoveFileExtension`: a trailing audio, `.par2` or `.nzb`
/// extension dropped; any other kept.
#[must_use]
pub fn remove_file_extension(title: &str) -> String {
    FILE_EXTENSION.replace_with(title, |found| {
        let extension = found.whole().as_str();
        if is_music_extension(extension)
            || extension.eq_ignore_ascii_case(".par2")
            || extension.eq_ignore_ascii_case(".nzb")
        {
            String::new()
        } else {
            extension.to_owned()
        }
    })
}

/// Upstream's `CleanAlbumTitle`: edition, version and similar tags in
/// brackets dropped.
#[must_use]
pub fn clean_album_title(album: &str) -> String {
    COMMON_TAG_EDITION.replace_all(album, "").trim().to_owned()
}

/// Upstream's `CleanTrackTitle`: featured and producing credits, then
/// edition tags, dropped.
#[must_use]
pub fn clean_track_title(title: &str) -> String {
    let title = COMMON_TAG_CREDIT.replace_all(title, "");
    COMMON_TAG_EDITION
        .replace_all(title.trim(), "")
        .trim()
        .to_owned()
}

/// Upstream's `RemoveBracketsAndContents`: from the first `(` to the last
/// `)`, then from the first `[` to the last `]`.
#[must_use]
pub fn remove_brackets_and_contents(album: &str) -> String {
    let album = ROUND_BRACKETS.replace_all(album, "");
    SQUARE_BRACKETS
        .replace_all(album.trim(), "")
        .trim()
        .to_owned()
}

/// Upstream's `RemoveAfterDash`: everything from the first `-` or `:`.
#[must_use]
pub fn remove_after_dash(text: &str) -> String {
    AFTER_DASH.replace_all(text, "").trim().to_owned()
}

/// Upstream's `NormalizeTrackTitle`: `part`, `special`, `edition` and
/// `christmas` dropped, punctuation as spaces, lowercase.
#[must_use]
pub fn normalize_track_title(title: &str) -> String {
    let title = SPECIAL_EPISODE_WORD.replace_all(title, "");
    let title = PUNCTUATION.replace_all(&title, " ");
    let title = DUPLICATE_SPACES.replace_all(&title, " ");
    title.trim().to_lowercase()
}

/// Upstream's `ValidateBeforeParsing`.
fn validate_before_parsing(title: &str) -> bool {
    let lower = title.to_lowercase();
    if lower.contains("password") && lower.contains("yenc") {
        return false;
    }
    if !title.chars().any(char::is_alphanumeric) {
        return false;
    }
    let without_extension = remove_file_extension(title);
    !REJECT_HASHED_RELEASES
        .iter()
        .any(|regex| regex.is_match(&without_extension))
}

/// Resolutions, codecs and the like, website prefixes and postfixes and
/// torrent site suffixes dropped (the first steps of upstream's parse
/// methods).
fn simplify(release_title: &str) -> String {
    let title = SIMPLE_TITLE.replace_all(release_title, "");
    let title = WEBSITE_PREFIX.replace_all(&title, "");
    let title = WEBSITE_POSTFIX.replace_all(&title, "");
    CLEAN_TORRENT_SUFFIX.replace_all(&title, "")
}

/// Upstream's air date steps: a full date ends the title as
/// `yyyy.MM.dd` (what follows it is dropped, as upstream drops it), and a
/// six-digit `yyMMdd` between separators becomes `20yy.MM.dd`.
fn fix_air_dates(mut title: String) -> String {
    if let Some(found) = AIR_DATE.captures(&title) {
        title = format!(
            "{}{}.{}.{}",
            found.number(1).map_or("", |group| group.as_str()),
            found.value("airyear"),
            found.value("airmonth"),
            found.value("airday")
        );
    }
    if let Some(found) = SIX_DIGIT_AIR_DATE.captures(&title) {
        let (month, day) = (found.value("airmonth"), found.value("airday"));
        if month != "00" || day != "00" {
            let fixed = format!("20{}.{month}.{day}", found.value("airyear"));
            let date = found.value("airdate").to_owned();
            title = title.replace(&date, &fixed);
        }
    }
    title
}

/// Upstream's `ParseAlbumMatchCollection` with the quality and release
/// group its callers add.
fn album_info(found: &Captures<'_>, title: &str, release_title: &str) -> ParsedAlbumInfo {
    let read = |group: &str| {
        let value = found.value(group).replace(['.', '_'], " ");
        REQUEST_INFO
            .replace_all(&value, "")
            .trim_matches(' ')
            .to_owned()
    };
    let (release_year, year_confidence) = extract_year(found, chrono::Utc::now().year());
    let mut result = ParsedAlbumInfo {
        release_title: release_title.to_owned(),
        album_title: read("album"),
        artist_name: read("artist"),
        quality: parse_music_quality(title, None, 0, 0),
        release_date: release_year
            .map(|year| year.to_string())
            .unwrap_or_default(),
        release_year,
        year_confidence,
        discography: false,
        discography_start: 0,
        discography_end: 0,
        release_group: parse_release_group(release_title),
        release_version: read("version"),
    };
    if found.success("discography") {
        let start = parse_dotnet_int(found.value("startyear")).unwrap_or(0);
        let end = parse_dotnet_int(found.value("endyear")).unwrap_or(0);
        result.discography = true;
        if end > 0 {
            result.discography_end = end;
            if start > 0 {
                result.discography_start = start;
            }
        }
        "Discography".clone_into(&mut result.album_title);
    }
    result
}

/// Upstream's `ExtractYear` against the current year.
fn extract_year(found: &Captures<'_>, current_year: i32) -> (Option<i32>, YearMatchConfidence) {
    if !found.success("releaseyear") {
        return (None, YearMatchConfidence::None);
    }
    let Some(year) = parse_dotnet_int(found.value("releaseyear")) else {
        return (None, YearMatchConfidence::None);
    };
    if !(1900..=current_year + 1).contains(&year) {
        (None, YearMatchConfidence::Low)
    } else if (1950..=current_year).contains(&year) {
        (Some(year), YearMatchConfidence::High)
    } else {
        (Some(year), YearMatchConfidence::Medium)
    }
}

/// A track pattern's artist: `_` as spaces, request info dropped, and
/// single letters joined as an acronym (`A.I.` stays). Upstream reuses
/// its loop counter as `int.TryParse`'s output, so a one-character part
/// resets it (to the digit, or 0); kept, since it decides which part is
/// "next".
fn track_artist(artist: &str) -> String {
    let artist = artist.replace('_', " ");
    let artist = REQUEST_INFO.replace_all(&artist, "");
    let artist = artist.trim_matches(' ');
    let parts: Vec<&str> = artist.split('.').collect();
    let mut name = String::new();
    let mut n: usize = 0;
    let mut previous_acronym = false;
    let mut next_part = "";
    for part in &parts {
        if parts.len() >= n + 2 {
            next_part = parts[n + 1];
        }
        let single = part.chars().count() == 1;
        let is_a = part.to_lowercase() == "a";
        let acronym_letter = single && !is_a && {
            let parsed = parse_dotnet_int(part);
            n = parsed
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(0);
            parsed.is_none()
        };
        if acronym_letter || (is_a && (previous_acronym || next_part.chars().count() == 1)) {
            name.push_str(part);
            name.push('.');
            previous_acronym = true;
        } else {
            if previous_acronym {
                name.push(' ');
                previous_acronym = false;
            }
            name.push_str(part);
            name.push(' ');
        }
        n += 1;
    }
    name.trim_matches(' ').to_owned()
}

/// .NET `Regex.Escape`: `\ * + ? | { [ ( ) ^ $ . #` and white space
/// escaped. `]` and `}`, which .NET leaves, are escaped too: the same
/// literals, and safe for the pattern translation.
fn regex_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        match c {
            '\\' | '*' | '+' | '?' | '|' | '{' | '}' | '[' | ']' | '(' | ')' | '^' | '$' | '.'
            | '#' | ' ' => {
                out.push('\\');
                out.push(c);
            }
            '\t' => out.push_str(r"\t"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\u{c}' => out.push_str(r"\f"),
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn years_are_trusted_by_range() {
        let regex = UpstreamRegex::fixed(r"(?<releaseyear>\d{4})", Options::NONE);
        let year = |text: &str| extract_year(&regex.captures(text).unwrap(), 2026);
        assert_eq!(year("1949"), (Some(1949), YearMatchConfidence::Medium));
        assert_eq!(year("2026"), (Some(2026), YearMatchConfidence::High));
        assert_eq!(year("2027"), (Some(2027), YearMatchConfidence::Medium));
        assert_eq!(year("2028"), (None, YearMatchConfidence::Low));
        assert_eq!(year("1899"), (None, YearMatchConfidence::Low));
    }

    #[test]
    fn acronyms_keep_their_dots() {
        assert_eq!(track_artist("A.I"), "A.I.");
        assert_eq!(track_artist("Will.I.Am"), "Will I. Am");
        assert_eq!(track_artist("Some_Artist [req]"), "Some Artist");
    }

    #[test]
    fn escapes_as_dotnet() {
        assert_eq!(regex_escape("+44 a.b"), r"\+44\ a\.b");
    }
}

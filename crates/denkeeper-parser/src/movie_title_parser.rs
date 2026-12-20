//! Movie release titles and file paths: Radarr's `Parser.ParseMovieTitle`,
//! `ParseMoviePath`, the edition, id and hardcoded subtitle readers,
//! `CleanMovieTitle`, `ToUrlSlug` and `SceneChecker` (GPLv3, Copyright
//! Team Radarr), beside the shows' (`title_parser`).
//!
//! The order of the title patterns and of every check is upstream's and
//! decides which reading wins, so it is kept as is. Indices taken from the
//! simplified title and used on the release title are UTF-16 positions, as
//! in .NET. Languages are Radarr's language parser's (D126).

use std::sync::LazyLock;

use crate::movie_language_parser::parse_movie_languages;
use crate::movie_quality::MovieQuality;
use crate::movie_quality_parser::{
    MovieQualityModel, parse_movie_quality, parse_movie_quality_name,
};
use crate::movie_release_group_parser::{parse_movie_release_group, remove_movie_file_extension};
use crate::parsed_movie_info::ParsedMovieInfo;
use crate::patterns;
use crate::text::{byte_index_of_utf16, parse_dotnet_int, remove_accent, utf16_index};
use crate::upstream_regex::{Captures, Options, UpstreamRegex};

/// Upstream's `EditionRegex`, a literal so the title patterns can embed it
/// as upstream concatenates it.
macro_rules! edition {
    () => {
        r"\(?\b(?<edition>(((Recut.|Extended.|Ultimate.)?(Director.?s|Collector.?s|Theatrical|Ultimate|Extended|Despecialized|(Special|Rouge|Final|Assembly|Imperial|Diamond|Signature|Hunter|Rekall)(?=(.(Cut|Edition|Version)))|\d{2,3}(th)?.Anniversary)(?:.(Cut|Edition|Version))?(.(Extended|Uncensored|Remastered|Unrated|Uncut|Open.?Matte|IMAX|Fan.?Edit))?|((Uncensored|Remastered|Unrated|Uncut|Open?.Matte|IMAX|Fan.?Edit|Restored|Encore|Redux|((2|3|4)in1))))))\b\)?"
    };
}

macro_rules! pattern {
    ($name:ident, $pattern:expr, $options:expr) => {
        static $name: LazyLock<UpstreamRegex> =
            LazyLock::new(|| UpstreamRegex::fixed($pattern, $options));
    };
}

const IGNORE_CASE: Options = Options::IGNORE_CASE;

pattern!(REPORT_EDITION, concat!(r"^.+?", edition!()), IGNORE_CASE);
pattern!(
    SPECIAL_WORD,
    r"\b(part|special|edition|christmas)\b\s?",
    IGNORE_CASE
);
pattern!(PUNCTUATION, r"[^\w\s]", Options::NONE);
pattern!(DUPLICATE_SPACES, r"\s{2,}", Options::NONE);
pattern!(MULTI, r"[_. ](?<multi>multi)[_. ]", IGNORE_CASE);
pattern!(
    HARDCODED_SUBS,
    r"\b((?<hcsub>(\w+(?<!SOFT|MULTI|HORRIBLE)SUBS?))|(?<hc>(HC|SUBBED)))\b",
    Options {
        ignore_case: true,
        ignore_pattern_whitespace: true
    }
);

/// `ReportMovieTitleRegex`, in upstream's order (its commented-out
/// "title, year, edition" pattern stays out, as upstream has it).
static REPORT_MOVIE_TITLE: LazyLock<Vec<UpstreamRegex>> = LazyLock::new(|| {
    [
        // Anime [Subgroup] with year explicitly in parentheses, e.g. [Sub] Title 1993 (1993) [VHS]
        r"^(?:\[(?<subgroup>.+?)\][-_. ]?)(?<title>(?![(\[]).+?)\s*\((?<year>(1(8|9)|20)\d{2})\).*?(?<hash>\[\w{8}\])?(?:$|\.)",
        // Anime [Subgroup] and Year
        r"^(?:\[(?<subgroup>.+?)\][-_. ]?)(?<title>(?![(\[]).+?)?(?:(?:[-_\W](?<![)\[!]))*(?<year>(1(8|9)|20)\d{2}(?!p|i|x|\d+|\]|\W\d+)))+.*?(?<hash>\[\w{8}\])?(?:$|\.)",
        // Anime [Subgroup] no year, versioned title, hash
        r"^(?:\[(?<subgroup>.+?)\][-_. ]?)(?<title>(?![(\[]).+?)((v)(?:\d{1,2})(?:([-_. ])))(\[.*)?(?:[\[(][^])])?.*?(?<hash>\[\w{8}\])(?:$|\.)",
        // Anime [Subgroup] no year, info in double sets of brackets, hash
        r"^(?:\[(?<subgroup>.+?)\][-_. ]?)(?<title>(?![(\[]).+?)(\[.*).*?(?<hash>\[\w{8}\])(?:$|\.)",
        // Anime [Subgroup] no year, info in parentheses or brackets, hash
        r"^(?:\[(?<subgroup>.+?)\][-_. ]?)(?<title>(?![(\[]).+)(?:[\[(][^])]).*?(?<hash>\[\w{8}\])(?:$|\.)",
        // German and TrueFrench tracker formats (missing year, ...)
        concat!(
            r"^(?<title>(?![(\[]).+?)((\W|_))(",
            edition!(),
            r".{1,3})?(?:(?<!(19|20)\d{2}.*?)(?<!(?:Good|The)[_ .-])(German|TrueFrench))(.+?)(?=((19|20)\d{2}|$))(?<year>(19|20)\d{2}(?!p|i|\d+|\]|\W\d+))?(\W+|_|$)(?!\\)"
        ),
        // Special, Despecialized, etc. Edition Movies, e.g: Mission.Impossible.3.Special.Edition.2011
        concat!(
            r"^(?<title>(?![(\[]).+?)?(?:(?:[-_\W](?<![)\[!]))*",
            edition!(),
            r".{1,3}(?<year>(1(8|9)|20)\d{2}(?!p|i|\d+|\]|\W\d+)))+(\W+|_|$)(?!\\)"
        ),
        // Normal movie format, e.g: Mission.Impossible.3.2011
        r"^(?<title>(?![(\[]).+?)?(?:(?:[-_\W](?<![)\[!]))*(?<year>(1(8|9)|20)\d{2}(?!p|i|(1(8|9)|20)\d{2}|\]|\W+(1(8|9)|20)\d{2})))+(\W+|_|$)(?!\\)",
        // PassThePopcorn Torrent names: Star.Wars[PassThePopcorn]
        r"^(?<title>.+?)?(?:(?:[-_\W](?<![()\[!]))*(?<year>(\[\w *\])))+(\W+|_|$)(?!\\)",
        // That did not work? Maybe some tool uses [] for years. Who would do that?
        r"^(?<title>(?![(\[]).+?)?(?:(?:[-_\W](?<![)!]))*(?<year>(1(8|9)|20)\d{2}(?!p|i|\d+|\W\d+)))+(\W+|_|$)(?!\\)",
        // As a last resort for movies that have ( or [ in their title.
        r"^(?<title>.+?)?(?:(?:[-_\W](?<![)\[!]))*(?<year>(1(8|9)|20)\d{2}(?!p|i|\d+|\]|\W\d+)))+(\W+|_|$)(?!\\)",
    ]
    .into_iter()
    .map(|pattern| UpstreamRegex::fixed(pattern, IGNORE_CASE))
    .collect()
});

// `ReportMovieTitleFolderRegex`: the year first; folders only. Upstream
// compiles it without IgnoreCase.
pattern!(
    REPORT_MOVIE_TITLE_FOLDER,
    r"^(?:(?:[-_\W](?<![)!]))*(?<year>(19|20)\d{2}(?!p|i|\d+|\W\d+)))+(\W+|_|$)(?<title>.+?)?$",
    Options::NONE
);

/// `RejectHashedReleasesRegex`, with each pattern's options.
static REJECT_HASHED_RELEASES: LazyLock<Vec<UpstreamRegex>> = LazyLock::new(|| {
    [
        // Generic match for md5 and mixed-case hashes.
        (r"^[0-9a-zA-Z]{32}", Options::NONE),
        // Generic match for shorter lower-case hashes.
        (r"^[a-z0-9]{24}$", Options::NONE),
        // Format seen on some NZBGeek releases.
        (r"^[A-Z]{11}\d{3}$", Options::NONE),
        (r"^[a-z]{12}\d{3}$", Options::NONE),
        // Backup filename (unknown origins).
        (r"^Backup_\d{5,}S\d{2}-\d{2}$", Options::NONE),
        // 123, since December 2014.
        (r"^123$", Options::NONE),
        // abc, since January 2015.
        (r"^abc$", IGNORE_CASE),
        // abc, since 2020.
        (r"^abc[-_. ]xyz", IGNORE_CASE),
        // b00bs, since January 2015.
        (r"^b00bs$", IGNORE_CASE),
    ]
    .into_iter()
    .map(|(pattern, options)| UpstreamRegex::fixed(pattern, options))
    .collect()
});

pattern!(
    REVERSED_TITLE,
    r"(?:^|[-._ ])(p027|p0801)[-._ ]",
    Options::NONE
);
pattern!(ALTERNATIVE_TITLE, r"[ ]+(?:AKA|\/)[ ]+", IGNORE_CASE);
pattern!(
    BRACKETED_ALTERNATIVE_TITLE,
    r"(.*) \([ ]*AKA[ ]+(.*)\)",
    IGNORE_CASE
);
pattern!(
    NORMALIZE_ALTERNATIVE_TITLE,
    r"[ ]+(?:A\.K\.A\.)[ ]+",
    IGNORE_CASE
);
pattern!(
    NORMALIZE,
    r"((?:\b|_)(?<!^|[^a-zA-Z0-9_']\w[^a-zA-Z0-9_'])([aà](?!$|[^a-zA-Z0-9_']\w[^a-zA-Z0-9_'])|an|the|and|or|of)(?!$)(?:\b|_))|\W|_",
    IGNORE_CASE
);
pattern!(IMDB_ID, r"(?<imdbid>tt\d{7,8})", IGNORE_CASE);
pattern!(TMDB_ID, r"tmdb(id)?-(?<tmdbid>\d+)", IGNORE_CASE);
pattern!(
    SIMPLE_TITLE,
    r"(?:(480|540|576|720|1080|2160)[ip]|[xh][\W_]?26[456]|DD\W?5\W1|[<>?*]|848x480|1280x720|1920x1080|3840x2160|4096x2160|(8|10)b(it)?|10-bit)\s*?(?![a-b0-9])",
    IGNORE_CASE
);
pattern!(SIMPLE_RELEASE_TITLE, r"\s*(?:[<>?*|])", IGNORE_CASE);
pattern!(SLUG_WHITESPACE, r"\s", Options::NONE);
pattern!(SLUG_INVALID, r"[^a-z0-9\s\-_]", Options::NONE);
pattern!(SLUG_DUPLICATES, r"([-_]){2,}", Options::NONE);

/// Parses a movie release title (upstream's `Parser.ParseMovieTitle`).
/// `is_dir` adds the year-first folder pattern. `None` when no pattern
/// reads it, or where upstream's parsing throws.
#[must_use]
pub fn parse_movie_title(title: &str, is_dir: bool) -> Option<ParsedMovieInfo> {
    if !validate_before_parsing(title) {
        return None;
    }
    let original_title = title;
    let title = unreverse(title);
    let release_title = remove_movie_file_extension(&title)
        .trim_matches(['-', '_'])
        .replace('【', "[")
        .replace('】', "]");
    // Radarr's pre-substitutions are none, so none run here.

    let mut simple_title = SIMPLE_TITLE.replace_all(&release_title, "");
    simple_title = patterns::WEBSITE_PREFIX.replace(&simple_title);
    simple_title = patterns::WEBSITE_POSTFIX.replace(&simple_title);
    simple_title = patterns::CLEAN_TORRENT_SUFFIX.replace(&simple_title);
    simple_title = patterns::CLEAN_QUALITY_BRACKETS.replace_with(&simple_title, |found| {
        let text = found.whole().as_str();
        if parse_movie_quality_name(text).quality == MovieQuality::UNKNOWN {
            text.to_owned()
        } else {
            String::new()
        }
    });

    let folder = is_dir.then_some(&*REPORT_MOVIE_TITLE_FOLDER);
    for regex in REPORT_MOVIE_TITLE.iter().chain(folder) {
        let Some(first) = regex.captures_all(&simple_title).into_iter().next() else {
            continue;
        };
        let Some(mut result) = parse_movie_match(&first) else {
            continue;
        };
        let simple_release_title =
            replace_movie_title(&first, &simple_title, &release_title, &result)?;

        result.release_group = parse_movie_release_group(&simple_release_title);
        let sub_group = first.value("subgroup");
        if !sub_group.trim().is_empty() {
            result.release_group = Some(sub_group.to_owned());
        }
        result.hardcoded_subs = parse_hardcoded_subs(&title);
        // The group stands as `RlsGrp`, so a group named like a language
        // doesn't count as one.
        result.languages = match result.release_group.as_deref() {
            Some(group) if !group.trim().is_empty() => {
                parse_movie_languages(&simple_release_title.replace(group, "RlsGrp"))
            }
            _ => parse_movie_languages(&simple_release_title),
        };
        result.quality = parse_movie_quality(&title);
        if result.edition.trim().is_empty() {
            result.edition = parse_edition(&simple_release_title);
        }
        result.release_hash = release_hash(&first);
        result.original_title = original_title.to_owned();
        result.release_title.clone_from(&release_title);
        result.imdb_id = parse_imdb_id(&simple_release_title);
        result.tmdb_id = parse_tmdb_id(&simple_release_title);
        result.simple_release_title = simple_release_title;
        return Some(result);
    }
    None
}

/// The release title with `<>?*|` removed and the matched title replaced
/// by `A Movie` (`A.Movie` when the title has dots), at the title's
/// position in the simplified title, as upstream. `None` where upstream's
/// `Remove` throws: that position is past the release title's end.
fn replace_movie_title(
    found: &Captures<'_>,
    simple_title: &str,
    release_title: &str,
    result: &ParsedMovieInfo,
) -> Option<String> {
    let mut simple_release_title = SIMPLE_RELEASE_TITLE.replace_all(release_title, "");
    let title = found.get("title");
    let replace = title.map_or(result.primary_movie_title(), |title| title.as_str());
    if replace.trim().is_empty() {
        return Some(simple_release_title);
    }
    let stand_in = if replace.contains('.') {
        "A.Movie"
    } else {
        "A Movie"
    };
    let Some(title) = title else {
        return Some(simple_release_title.replace(replace, stand_in));
    };
    let start = utf16_index(simple_title, title.start);
    let end = utf16_index(simple_title, title.end);
    let start = byte_index_of_utf16(&simple_release_title, start)?;
    let end = byte_index_of_utf16(&simple_release_title, end)?;
    simple_release_title.replace_range(start..end, stand_in);
    Some(simple_release_title)
}

/// Upstream's `ParseMovieMatchCollection`: the title with acronyms kept
/// dotted (`S.H.I.E.L.D`), the year, the edition and the alternative
/// titles. `None` when the pattern found no title.
fn parse_movie_match(found: &Captures<'_>) -> Option<ParsedMovieInfo> {
    let title = found.get("title")?;
    if title.as_str() == "(" {
        return None;
    }
    let movie_name = title.as_str().replace('_', " ");
    let movie_name = NORMALIZE_ALTERNATIVE_TITLE.replace_all(&movie_name, " AKA ");
    let movie_name = patterns::REQUEST_INFO.replace_all(&movie_name, "");
    let movie_name = join_parts(movie_name.trim_matches(' '));

    let mut movie_titles = vec![movie_name.clone()];
    let unbracketed = BRACKETED_ALTERNATIVE_TITLE.replace_all(&movie_name, "$1 AKA $2");
    for alternative in split(&ALTERNATIVE_TITLE, &unbracketed) {
        if !alternative.trim().is_empty() && alternative != movie_name {
            movie_titles.push(alternative.to_owned());
        }
    }
    Some(ParsedMovieInfo {
        movie_titles,
        original_title: String::new(),
        release_title: String::new(),
        simple_release_title: String::new(),
        quality: MovieQualityModel::default(),
        release_group: None,
        release_hash: String::new(),
        edition: if found.success("edition") {
            found.value("edition").replace('.', " ")
        } else {
            String::new()
        },
        year: parse_dotnet_int(found.value("year")).unwrap_or(0),
        imdb_id: String::new(),
        tmdb_id: 0,
        hardcoded_subs: None,
        languages: Vec::new(),
    })
}

/// The dot-separated parts joined with spaces, except one-letter parts
/// (acronyms), `a` beside one and `Dr`, which keep their dots.
fn join_parts(movie_name: &str) -> String {
    let parts: Vec<&str> = movie_name.split('.').collect();
    let is_number = |part: &str| parse_dotnet_int(part).is_some();
    let is_one = |part: &str| part.encode_utf16().count() == 1;
    let mut joined = String::new();
    let mut previous_acronym = false;
    for (index, part) in parts.iter().enumerate() {
        let next = parts.get(index + 1).copied().unwrap_or("");
        let lower = part.to_lowercase();
        let acronym_letter = is_one(part)
            && lower != "a"
            && !is_number(part)
            && (previous_acronym || index < parts.len() - 1)
            && (previous_acronym || !is_one(next) || !is_number(next));
        if acronym_letter || (lower == "a" && (previous_acronym || is_one(next))) || lower == "dr" {
            joined.push_str(part);
            joined.push('.');
            previous_acronym = true;
        } else {
            if previous_acronym {
                joined.push(' ');
                previous_acronym = false;
            }
            joined.push_str(part);
            joined.push(' ');
        }
    }
    joined.trim_matches(' ').to_owned()
}

/// .NET `Regex.Split` for a pattern without capturing groups.
fn split<'t>(regex: &UpstreamRegex, text: &'t str) -> Vec<&'t str> {
    let mut parts = Vec::new();
    let mut from = 0;
    for found in regex.captures_all(text) {
        let whole = found.whole();
        parts.push(&text[from..whole.start]);
        from = whole.end;
    }
    parts.push(&text[from..]);
    parts
}

/// A file's movie from its name, then its folder and name, then its folder
/// (upstream's `ParseMoviePath`). Both `/` and `\` separate folders.
#[must_use]
pub fn parse_movie_path(path: &str) -> Option<ParsedMovieInfo> {
    let mut segments = path.rsplitn(3, ['/', '\\']);
    let file_name = segments.next().unwrap_or(path);
    let directory = segments.next().filter(|name| !name.is_empty());
    if let Some(result) = parse_movie_title(file_name, true) {
        return Some(result);
    }
    let directory = directory?;
    if let Some(result) = parse_movie_title(&format!("{directory} {file_name}"), false) {
        return Some(result);
    }
    let extension = match file_name.rfind('.') {
        Some(at) if at + 1 < file_name.len() => &file_name[at..],
        _ => "",
    };
    parse_movie_title(&format!("{directory}{extension}"), false)
}

/// Radarr's `SimplifyReleaseTitle`: `<`, `>`, `?`, `*` and `|` dropped,
/// with the spaces before them.
#[must_use]
pub fn simplify_release_title(title: &str) -> String {
    SIMPLE_RELEASE_TITLE.replace_all(title, "")
}

/// The first `tt` and 7 or 8 digits in a title, or empty (upstream's
/// `ParseImdbId`).
#[must_use]
pub fn parse_imdb_id(title: &str) -> String {
    IMDB_ID
        .captures(title)
        .map(|found| found.value("imdbid").to_owned())
        .unwrap_or_default()
}

/// The id of a `tmdbid-603` (or `tmdb-603`) tag, or 0 (upstream's
/// `ParseTmdbId`).
#[must_use]
pub fn parse_tmdb_id(title: &str) -> i32 {
    TMDB_ID
        .captures(title)
        .and_then(|found| parse_dotnet_int(found.value("tmdbid")))
        .unwrap_or(0)
}

/// The edition after the title (`Director's Cut`, `IMAX`, `Extended`),
/// dots as spaces, or empty (upstream's `ParseEdition`).
#[must_use]
pub fn parse_edition(title: &str) -> String {
    REPORT_EDITION
        .captures(title)
        .map(|found| found.value("edition"))
        .filter(|edition| !edition.trim().is_empty())
        .map(|edition| edition.replace('.', " "))
        .unwrap_or_default()
}

/// The last hardcoded subtitle tag: `KORSUB` and the like as written,
/// `Generic Hardcoded Subs` for `HC` or `SUBBED` (upstream's
/// `ParseHardcodeSubs`).
#[must_use]
pub fn parse_hardcoded_subs(title: &str) -> Option<String> {
    let last = HARDCODED_SUBS.captures_all(title).pop()?;
    if last.success("hcsub") {
        Some(last.value("hcsub").to_owned())
    } else if last.success("hc") {
        Some("Generic Hardcoded Subs".to_owned())
    } else {
        None
    }
}

/// Radarr's `NormalizeMovieTitle`: without "part", "special", "edition"
/// and "christmas", punctuation as spaces, single spaces, trimmed and
/// lowercase.
#[must_use]
pub fn normalize_movie_title(title: &str) -> String {
    let title = SPECIAL_WORD.replace_all(title, "");
    let title = PUNCTUATION.replace_all(&title, " ");
    DUPLICATE_SPACES
        .replace_all(&title, " ")
        .trim()
        .to_lowercase()
}

/// Radarr's `HasMultipleLanguages`: `multi` between separators.
#[must_use]
pub fn has_multiple_movie_languages(title: &str) -> bool {
    MULTI.is_match(title)
}

/// Upstream's `CleanMovieTitle`: letters and digits only, lowercase,
/// without inner articles, German umlauts spelled out and accents removed;
/// all-digit titles stay as they are.
#[must_use]
pub fn clean_movie_title(title: &str) -> String {
    if title.trim().is_empty() || is_long(title) {
        return title.to_owned();
    }
    let clean = NORMALIZE.replace_all(title, "").to_lowercase();
    remove_accent(&replace_german_umlauts(&clean))
}

/// .NET `long.TryParse` with default styles.
fn is_long(text: &str) -> bool {
    let trimmed = text.trim();
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
        && trimmed.parse::<i64>().is_ok()
}

/// Upstream's `ReplaceGermanUmlauts`.
fn replace_german_umlauts(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            'ä' => out.push_str("ae"),
            'ö' => out.push_str("oe"),
            'ü' => out.push_str("ue"),
            'Ä' => out.push_str("Ae"),
            'Ö' => out.push_str("Oe"),
            'Ü' => out.push_str("Ue"),
            'ß' => out.push_str("ss"),
            _ => out.push(c),
        }
    }
    out
}

/// How [`to_url_slug`] treats characters outside `a-z0-9`, whitespace,
/// `-` and `_`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidCharacters {
    Remove,
    Dash,
}

/// Upstream's `ToUrlSlug`: lowercase, accents removed, whitespace as `-`,
/// other characters removed or dashed, `trim_end_chars` trimmed from both
/// ends and runs of `deduplicate_chars` cut to their last character.
/// Upstream's defaults are `"-_"` for both.
///
/// # Panics
/// When `deduplicate_chars` breaks the character class it is put in
/// (`]`, a lone `\`), where upstream throws too.
#[must_use]
pub fn to_url_slug(
    value: &str,
    invalid: InvalidCharacters,
    trim_end_chars: &str,
    deduplicate_chars: &str,
) -> String {
    let value = remove_accent(&value.to_lowercase());
    let value = SLUG_WHITESPACE.replace_all(&value, "-");
    let replacement = match invalid {
        InvalidCharacters::Remove => "",
        InvalidCharacters::Dash => "-",
    };
    let mut value = SLUG_INVALID.replace_all(&value, replacement);
    if !trim_end_chars.is_empty() {
        let trim: Vec<char> = trim_end_chars.chars().collect();
        value = value.trim_matches(trim.as_slice()).to_owned();
    }
    if !deduplicate_chars.is_empty() {
        let duplicates = if deduplicate_chars == "-_" {
            &*SLUG_DUPLICATES
        } else {
            &UpstreamRegex::fixed(&format!("([{deduplicate_chars}]){{2,}}"), Options::NONE)
        };
        value = duplicates.replace_all(&value, "$1");
    }
    value
}

/// The release title when a name looks like an unaltered scene name
/// (upstream's `SceneChecker.GetSceneTitle`): dotted, no spaces, and
/// parsing to a movie, a group and a quality. Prefers false negatives.
#[must_use]
pub fn movie_scene_title(title: &str) -> Option<String> {
    if !title.contains('.') || title.contains(' ') {
        return None;
    }
    let parsed = parse_movie_title(title, false)?;
    let scene = parsed.release_group.is_some()
        && parsed.quality.quality != MovieQuality::UNKNOWN
        && !parsed.primary_movie_title().trim().is_empty()
        && !parsed.release_title.trim().is_empty();
    scene.then_some(parsed.release_title)
}

/// Upstream's `ValidateBeforeParsing`: password posts, titles without a
/// letter or digit and hashes are refused.
fn validate_before_parsing(title: &str) -> bool {
    let lower = title.to_lowercase();
    if lower.contains("password") && lower.contains("yenc") {
        return false;
    }
    if !title.chars().any(char::is_alphanumeric) {
        return false;
    }
    let without_extension = remove_movie_file_extension(title);
    !REJECT_HASHED_RELEASES
        .iter()
        .any(|regex| regex.is_match(&without_extension))
}

/// A title written backwards (`p0801`) turned around, extension kept.
/// Upstream means to do this but formats the reversed `char[]` itself
/// (`System.Char[]`), which no pattern reads; this reverses (D107).
fn unreverse(title: &str) -> String {
    if !REVERSED_TITLE.is_match(title) {
        return title.to_owned();
    }
    let without_extension = remove_movie_file_extension(title);
    let reversed: String = without_extension.chars().rev().collect();
    let rest = title.get(without_extension.len()..).unwrap_or_default();
    format!("{reversed}{rest}")
}

/// The hash group without its brackets; empty when absent or the
/// `[1280x720]` resolution tag.
fn release_hash(found: &Captures<'_>) -> String {
    let value = found.value("hash").trim_matches(['[', ']']);
    if value == "1280x720" {
        String::new()
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_normalize_and_multi_is_found_as_radarr() {
        assert_eq!(
            normalize_movie_title("Amélie: Special  Edition, Part II"),
            "amélie ii"
        );
        assert!(has_multiple_movie_languages("Movie.2020.MULTi.1080p"));
        assert!(!has_multiple_movie_languages("Movie.2020.Multilang.1080p"));
    }

    #[test]
    fn reversed_titles_are_turned_around() {
        let parsed = parse_movie_title("p0801.6102.eivoM.emoS.mkv", false)
            .expect("a reversed title parses once turned around");
        assert_eq!(parsed.primary_movie_title(), "Some Movie");
        assert_eq!(parsed.year, 2016);
        assert_eq!(parsed.release_title, "Some.Movie.2016.1080p");
    }

    #[test]
    fn paths_fall_back_on_the_folder() {
        let parsed = parse_movie_path("/movies/Some.Movie.2016.1080p.BluRay.x264-GRP/abc.mkv")
            .expect("the folder names the movie");
        assert_eq!(parsed.primary_movie_title(), "Some Movie");
        assert_eq!(parsed.release_group.as_deref(), Some("GRP"));
    }
}

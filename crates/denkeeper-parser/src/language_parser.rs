//! Languages from a release or subtitle file name: upstream's `LanguageParser`,
//! ported from Sonarr (GPLv3, Copyright Team Sonarr). Check order is upstream's
//! and decides the order of the result, so it is kept as is.

use std::sync::LazyLock;

use crate::language::{IsoLanguage, Language};
use crate::upstream_regex::{Options, UpstreamRegex};

const IGNORE_CASE: Options = Options::IGNORE_CASE;

const LANGUAGES_ONLY: &str = r"(?<english>\b(?:ing|eng)\b)|(?<italian>\b(?:ita|italian)\b)|(?<german>(?:swiss)?german\b|videomann|ger[. ]dub|\bger\b)|(?<flemish>flemish)|(?<greek>greek)|(?<french>(?:_|\b)(?:FR|VF|VF2|VFF|VFI|VFQ|TRUEFRENCH|FRENCH|FRE|FRA)(?:_|\b))|(?<russian>\b(?:rus|ru)\b)|(?<hungarian>\b(?:HUNDUB|HUN)\b)|(?<hebrew>\bHebDub\b)|(?<polish>\b(?:PL\W?DUB|DUB\W?PL|LEK\W?PL|PL\W?LEK)\b)|(?<chinese>\[(?:CH[ST]|BIG5|GB)\]|简|繁|字幕|国语音轨[.+])|(?<bulgarian>\bbgaudio\b)|(?<spanish>\b(?:español|castellano|esp|spa(?!\(Latino\)))\b)|(?<ukrainian>\b(?:\dx?)?(?:ukr))|(?<thai>\b(?:THAI)\b)|(?<romanian>\b(?:RoDubbed|ROMANIAN)\b)|(?<catalan>[-,. ]cat[. ](?:DD|subs)|\b(?:catalan|catalán)\b)|(?<latvian>\b(?:lat|lav|lv)\b)|(?<turkish>\b(?:tur)\b)|(?<urdu>\burdu\b)|(?<romansh>\b(?:romansh|rumantsch|romansch)\b)|(?<georgian>\b(?:geo|ka|kat|georgian)\b)|(?<irish>\b(?:irish|gaeilge)\b)|(?<japanese>\(JA\)|JAP|JPN)|(?<portuguese>[_. ]por[_. ])|(?<original>\b(?:orig|original)\b)";

static CLEAN_SERIES_TITLE: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r".*?[_. ](S\d{2}(?:E\d{2,4})*[_. ].*)", IGNORE_CASE));
/// Upstream builds this from `LANGUAGES_ONLY` by string interpolation.
static LANGUAGE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        &format!("(?:{LANGUAGES_ONLY})(?!(?:[-_. ](?:{LANGUAGES_ONLY}))*[-_. ]subs?)"),
        IGNORE_CASE,
    )
});
static CASE_SENSITIVE_LANGUAGE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?:(?i)(?<!SUB[\W|_|^]))(?:(?<lithuanian>\bLT\b)|(?<czech>\bCZ\b)|(?<polish>\bPL\b)|(?<bulgarian>\bBG\b)|(?<slovak>\bSK\b)|(?<german>\bDE\b))(?:(?i)(?![\W|_|^]SUB))",
        Options::NONE,
    )
});
static GERMAN_DUAL_LANGUAGE: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"(?<!WEB[-_. ]?)\bDL\b", IGNORE_CASE));
static GERMAN_MULTI_LANGUAGE: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"\bML\b", IGNORE_CASE));
static SUBTITLE_LANGUAGE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r".+?([-_. ](?<tags>forced|foreign|default|cc|psdh|sdh))*[-_. ](?<iso_code>[a-z]{2,3})([-_. ](?<tags>forced|foreign|default|cc|psdh|sdh))*$",
        IGNORE_CASE,
    )
});
static SUBTITLE_LANGUAGE_TITLE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r".+?(\.((?<tags1>forced|foreign|default|cc|psdh|sdh)|(?<iso_code>[a-z]{2,3})))*[-_. ](?<title>[^.]*)(\.((?<tags2>forced|foreign|default|cc|psdh|sdh)|(?<iso_code>[a-z]{2,3})))*$",
        IGNORE_CASE,
    )
});
static SUBTITLE_TITLE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"^((?<title>.+) - )?(?<copy>(?<!\d+)\d{1,3}(?!\d+))$",
        Options::NONE,
    )
});

/// Upstream's `SubtitleTitleInfo`; `L` is the shows' [`Language`] or
/// Radarr's movie language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleTitleInfo<L = Language> {
    /// Lowercase (`forced`, `sdh`, ...).
    pub language_tags: Vec<String>,
    pub language: L,
    pub raw_title: Option<String>,
    pub title: Option<String>,
    /// The ` - 2` copy number after a title; 0 without one.
    pub copy: i32,
    pub title_first: bool,
}

/// Languages named in a release title, `[Unknown]` when none (upstream's
/// `ParseLanguages`). The series title is cut off first when an `SxxEyy`
/// follows it, so a title word isn't read as a language.
#[must_use]
pub fn parse_languages(title: &str) -> Vec<Language> {
    let title = if CLEAN_SERIES_TITLE.is_match(title) {
        CLEAN_SERIES_TITLE.replace_all(title, "$1")
    } else {
        title.to_owned()
    };
    let lower = title.to_lowercase();
    let mut languages = Vec::new();
    for (words, language) in [
        (&["spanish"][..], Language::SPANISH),
        (&["danish"], Language::DANISH),
        (&["dutch"], Language::DUTCH),
        (&["japanese"], Language::JAPANESE),
        (&["icelandic"], Language::ICELANDIC),
        (&["mandarin", "cantonese", "chinese"], Language::CHINESE),
        (&["korean"], Language::KOREAN),
        (&["russian"], Language::RUSSIAN),
        (&["polish"], Language::POLISH),
        (&["vietnamese"], Language::VIETNAMESE),
        (&["swedish"], Language::SWEDISH),
        (&["norwegian"], Language::NORWEGIAN),
        (&["finnish"], Language::FINNISH),
        (&["turkish"], Language::TURKISH),
        (&["portuguese"], Language::PORTUGUESE),
        (&["hungarian"], Language::HUNGARIAN),
        (&["hebrew"], Language::HEBREW),
        (&["arabic"], Language::ARABIC),
        (&["hindi"], Language::HINDI),
        (&["malayalam"], Language::MALAYALAM),
        (&["ukrainian"], Language::UKRAINIAN),
        (&["bulgarian"], Language::BULGARIAN),
        (&["slovak"], Language::SLOVAK),
        (&["brazilian", "dublado"], Language::PORTUGUESE_BRAZIL),
        (&["latino"], Language::SPANISH_LATINO),
        (&["latvian"], Language::LATVIAN),
        (&["azerbaijani", "azerbaijan"], Language::AZERBAIJANI),
        (&["uzbek", "uzbekistan"], Language::UZBEK),
    ] {
        if words.iter().any(|word| lower.contains(word)) {
            languages.push(language);
        }
    }
    languages.extend(regex_languages(&title));
    if lower.contains("english") {
        languages.push(Language::ENGLISH);
    }
    if languages.is_empty() {
        languages.push(Language::UNKNOWN);
    }
    if languages == [Language::GERMAN] {
        if GERMAN_DUAL_LANGUAGE.is_match(&title) {
            languages.push(Language::ORIGINAL);
        } else if GERMAN_MULTI_LANGUAGE.is_match(&title) {
            languages.push(Language::ORIGINAL);
            languages.push(Language::ENGLISH);
        }
    }
    distinct(languages)
}

/// The languages without repeats, each where it first appears (upstream's
/// `Distinct()`); Radarr's parser ends the same way.
pub(crate) fn distinct<L: PartialEq>(languages: Vec<L>) -> Vec<L> {
    let mut unique = Vec::with_capacity(languages.len());
    for language in languages {
        if !unique.contains(&language) {
            unique.push(language);
        }
    }
    unique
}

fn regex_languages(title: &str) -> Vec<Language> {
    let mut languages = Vec::new();
    if let Some(found) = CASE_SENSITIVE_LANGUAGE.captures(title) {
        for (group, language) in [
            ("lithuanian", Language::LITHUANIAN),
            ("czech", Language::CZECH),
            ("polish", Language::POLISH),
            ("bulgarian", Language::BULGARIAN),
            ("slovak", Language::SLOVAK),
            ("german", Language::GERMAN),
        ] {
            if found.success(group) {
                languages.push(language);
            }
        }
    }
    for found in LANGUAGE.captures_all(title) {
        for (group, language) in [
            ("english", Language::ENGLISH),
            ("italian", Language::ITALIAN),
            ("german", Language::GERMAN),
            ("flemish", Language::FLEMISH),
            ("greek", Language::GREEK),
            ("french", Language::FRENCH),
            ("russian", Language::RUSSIAN),
            ("dutch", Language::DUTCH),
            ("hungarian", Language::HUNGARIAN),
            ("hebrew", Language::HEBREW),
            ("polish", Language::POLISH),
            ("chinese", Language::CHINESE),
            ("bulgarian", Language::BULGARIAN),
            ("ukrainian", Language::UKRAINIAN),
            ("spanish", Language::SPANISH),
            ("thai", Language::THAI),
            ("romanian", Language::ROMANIAN),
            ("catalan", Language::CATALAN),
            ("latvian", Language::LATVIAN),
            ("turkish", Language::TURKISH),
            ("urdu", Language::URDU),
            ("romansh", Language::ROMANSH),
            ("georgian", Language::GEORGIAN),
            ("irish", Language::IRISH),
            ("japanese", Language::JAPANESE),
            ("portuguese", Language::PORTUGUESE),
            ("original", Language::ORIGINAL),
        ] {
            if found.success(group) {
                languages.push(language);
            }
        }
    }
    languages
}

/// The language of a subtitle file from its ISO code or language name
/// (upstream's `ParseSubtitleLanguage`).
#[must_use]
pub fn parse_subtitle_language(file_name: &str) -> Language {
    let simple = file_stem(file_name);
    if let Some(code) = subtitle_iso_code(simple) {
        return IsoLanguage::find(&code).map_or(Language::UNKNOWN, |iso| iso.language);
    }
    let lower = simple.to_lowercase();
    Language::ALL
        .into_iter()
        .find(|language| lower.ends_with(&language.name.to_lowercase()))
        .unwrap_or(Language::UNKNOWN)
}

#[must_use]
pub fn parse_basic_subtitle(file_name: &str) -> SubtitleTitleInfo {
    SubtitleTitleInfo {
        language_tags: parse_language_tags(file_name),
        language: parse_subtitle_language(file_name),
        raw_title: None,
        title: None,
        copy: 0,
        title_first: false,
    }
}

/// Language, tags and title of a subtitle file named like
/// `Show.S01E01.en.forced.Commentary.srt` (upstream's
/// `ParseSubtitleLanguageInformation`); falls back to [`parse_basic_subtitle`]
/// without exactly one ISO code and a title.
#[must_use]
pub fn parse_subtitle_language_information(file_name: &str) -> SubtitleTitleInfo {
    subtitle_information(file_name, |code| {
        IsoLanguage::find(code).map_or(Language::UNKNOWN, |iso| iso.language)
    })
    .unwrap_or_else(|| parse_basic_subtitle(file_name))
}

/// The ISO code before a subtitle's tags, lowercase; shared with Radarr's
/// parser, whose pattern is the same.
pub(crate) fn subtitle_iso_code(simple_file_name: &str) -> Option<String> {
    SUBTITLE_LANGUAGE
        .captures(simple_file_name)
        .map(|found| found.value("iso_code").to_lowercase())
}

/// `ParseSubtitleLanguageInformation` up to its fallback, with `language`
/// reading the ISO code; `None` without exactly one code and a title.
/// Radarr's is the same but for its languages.
pub(crate) fn subtitle_information<L>(
    file_name: &str,
    language: impl FnOnce(&str) -> L,
) -> Option<SubtitleTitleInfo<L>> {
    let found = SUBTITLE_LANGUAGE_TITLE.captures(file_stem(file_name))?;
    if !found.success("title") || found.all("iso_code").len() != 1 {
        return None;
    }
    let language = language(&found.value("iso_code").to_lowercase());
    let mut tags: Vec<String> = Vec::new();
    for tag in found.all("tags1").into_iter().chain(found.all("tags2")) {
        let tag = tag.as_str().to_lowercase();
        if !tag.is_empty() && !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    let mut info = SubtitleTitleInfo {
        language_tags: tags,
        language,
        raw_title: Some(found.value("title").to_owned()),
        title: None,
        copy: 0,
        title_first: found.all("tags1").is_empty(),
    };
    update_title_and_copy_from_title(&mut info);
    Some(info)
}

/// Splits `raw_title` into title and copy number (`Commentary - 2`).
pub fn update_title_and_copy_from_title<L>(info: &mut SubtitleTitleInfo<L>) {
    let Some(raw) = info.raw_title.clone() else {
        info.title = None;
        info.copy = 0;
        return;
    };
    match SUBTITLE_TITLE.captures(&raw) {
        Some(found) => {
            info.title = found.get("title").map(|title| title.as_str().to_owned());
            info.copy = found.value("copy").parse().unwrap_or(0);
        }
        None => {
            info.title = Some(raw);
            info.copy = 0;
        }
    }
}

/// `forced`, `sdh`, ... around a subtitle's ISO code, lowercase.
#[must_use]
pub fn parse_language_tags(file_name: &str) -> Vec<String> {
    SUBTITLE_LANGUAGE
        .captures(file_stem(file_name))
        .map_or_else(Vec::new, |found| {
            found
                .all("tags")
                .into_iter()
                .map(|tag| tag.as_str().to_lowercase())
                .filter(|tag| !tag.is_empty())
                .collect()
        })
}

/// .NET `Path.GetFileNameWithoutExtension`.
pub(crate) fn file_stem(path: &str) -> &str {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    file.rfind('.').map_or(file, |index| &file[..index])
}

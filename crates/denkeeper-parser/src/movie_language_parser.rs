//! Languages from a movie release or subtitle file name: Radarr's
//! `LanguageParser` (D126), ported from Radarr (GPLv3, Copyright Team
//! Radarr). Its keywords, patterns and order differ from the shows'
//! (`language_parser.rs`): no series-title cut, English checked first,
//! more keywords, `EN` and `ES` read case-sensitively; the subtitle
//! patterns are the same, so those helpers are shared. Check order is
//! upstream's and decides the order of the result, so it is kept as is.

use std::sync::LazyLock;

use crate::language_parser::{
    SubtitleTitleInfo, file_stem, parse_language_tags, subtitle_information, subtitle_iso_code,
};
use crate::movie_language::{MovieIsoLanguage, MovieLanguage};
use crate::upstream_regex::{Options, UpstreamRegex};

/// Upstream's pattern is written over several lines in extended mode; the
/// line breaks fall only between alternatives, so it is one line here.
static LANGUAGE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?:\W|_|^)(?<english>\beng\b)|(?<italian>\b(?:ita|italian)\b)|(?<german>(?:swiss)?german\b|videomann|ger[. ]dub|\bger\b)|(?<flemish>flemish)|(?<bulgarian>bgaudio)|(?<romanian>rodubbed)|(?<brazilian>\b(dublado|pt-BR)\b)|(?<greek>greek)|(?<french>\b(?:FR|VO|VF|VFF|VFQ|VFI|VF2|TRUEFRENCH|FRENCH|FRE|FRA)\b)|(?<russian>\b(?:rus|ru)\b)|(?<hungarian>\b(?:HUNDUB|HUN)\b)|(?<hebrew>\b(?:HebDub|HebDubbed)\b)|(?<polish>\b(?:PL\W?DUB|DUB\W?PL|LEK\W?PL|PL\W?LEK)\b)|(?<chinese>\[(?:CH[ST]|BIG5|GB)\]|简|繁|字幕)|(?<ukrainian>(?:(?:\dx)?UKR))|(?<spanish>\b(?:español|castellano)\b)|(?<catalan>\b(?:catalan?|catalán|català)\b)|(?<latvian>\b(?:lat|lav|lv)\b)|(?<telugu>\btel\b)|(?<vietnamese>\bVIE\b)|(?<japanese>\bJAP\b)|(?<korean>\bKOR\b)|(?<urdu>\burdu\b)|(?<romansh>\b(?:romansh|rumantsch|romansch)\b)|(?<mongolian>\b(?:mongolian|khalkha)\b)|(?<georgian>\b(?:georgian|geo|ka|kat)\b)|(?<irish>\b(?:irish|gaeilge)\b)|(?<original>\b(?:orig|original)\b)",
        Options::IGNORE_CASE,
    )
});
static CASE_SENSITIVE_LANGUAGE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?:(?i)(?<!SUB[\W|_|^]))(?:(?<english>\bEN\b)|(?<lithuanian>\bLT\b)|(?<czech>\bCZ\b)|(?<polish>\bPL\b)|(?<bulgarian>\bBG\b)|(?<slovak>\bSK\b)|(?<german>\bDE\b)|(?<spanish>\b(?<!DTS[._ -])ES\b))(?:(?i)(?![\W|_|^]SUB))",
        Options::NONE,
    )
});
static GERMAN_DUAL_LANGUAGE: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"(?<!WEB[-_. ]?)\bDL\b", Options::IGNORE_CASE));
static GERMAN_MULTI_LANGUAGE: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"\bML\b", Options::IGNORE_CASE));

/// The words upstream looks for in the lowercased title, in its order.
const KEYWORDS: &[(&[&str], MovieLanguage)] = &[
    (&["english"], MovieLanguage::ENGLISH),
    (&["spanish"], MovieLanguage::SPANISH),
    (&["danish"], MovieLanguage::DANISH),
    (&["dutch"], MovieLanguage::DUTCH),
    (&["japanese"], MovieLanguage::JAPANESE),
    (&["icelandic"], MovieLanguage::ICELANDIC),
    (
        &["mandarin", "cantonese", "chinese"],
        MovieLanguage::CHINESE,
    ),
    (&["korean"], MovieLanguage::KOREAN),
    (&["russian"], MovieLanguage::RUSSIAN),
    (&["romanian"], MovieLanguage::ROMANIAN),
    (&["hindi"], MovieLanguage::HINDI),
    (&["arabic"], MovieLanguage::ARABIC),
    (&["thai"], MovieLanguage::THAI),
    (&["bulgarian"], MovieLanguage::BULGARIAN),
    (&["polish"], MovieLanguage::POLISH),
    (&["vietnamese"], MovieLanguage::VIETNAMESE),
    (&["swedish"], MovieLanguage::SWEDISH),
    (&["norwegian"], MovieLanguage::NORWEGIAN),
    (&["finnish"], MovieLanguage::FINNISH),
    (&["turkish"], MovieLanguage::TURKISH),
    (&["portuguese"], MovieLanguage::PORTUGUESE),
    (&["brazilian"], MovieLanguage::PORTUGUESE_BRAZIL),
    (&["hungarian"], MovieLanguage::HUNGARIAN),
    (&["hebrew"], MovieLanguage::HEBREW),
    (&["ukrainian"], MovieLanguage::UKRAINIAN),
    (&["persian"], MovieLanguage::PERSIAN),
    (&["bengali"], MovieLanguage::BENGALI),
    (&["slovak"], MovieLanguage::SLOVAK),
    (&["latvian"], MovieLanguage::LATVIAN),
    (&["latino"], MovieLanguage::SPANISH_LATINO),
    (&["tamil"], MovieLanguage::TAMIL),
    (&["telugu"], MovieLanguage::TELUGU),
    (&["malayalam"], MovieLanguage::MALAYALAM),
    (&["kannada"], MovieLanguage::KANNADA),
    (&["albanian"], MovieLanguage::ALBANIAN),
    (&["afrikaans"], MovieLanguage::AFRIKAANS),
    (&["marathi"], MovieLanguage::MARATHI),
    (&["tagalog"], MovieLanguage::TAGALOG),
];

/// Languages named in a movie release title, `[Unknown]` when none
/// (Radarr's `ParseLanguages`).
#[must_use]
pub fn parse_movie_languages(title: &str) -> Vec<MovieLanguage> {
    let lower = title.to_lowercase();
    let mut languages = Vec::new();
    for (words, language) in KEYWORDS {
        if words.iter().any(|word| lower.contains(word)) {
            languages.push(*language);
        }
    }
    for found in CASE_SENSITIVE_LANGUAGE.captures_all(title) {
        for (group, language) in [
            ("english", MovieLanguage::ENGLISH),
            ("lithuanian", MovieLanguage::LITHUANIAN),
            ("czech", MovieLanguage::CZECH),
            ("polish", MovieLanguage::POLISH),
            ("bulgarian", MovieLanguage::BULGARIAN),
            ("slovak", MovieLanguage::SLOVAK),
            ("spanish", MovieLanguage::SPANISH),
            ("german", MovieLanguage::GERMAN),
        ] {
            if found.success(group) {
                languages.push(language);
            }
        }
    }
    for found in LANGUAGE.captures_all(title) {
        // Upstream also checks a `dutch` group its pattern doesn't have.
        for (group, language) in [
            ("english", MovieLanguage::ENGLISH),
            ("italian", MovieLanguage::ITALIAN),
            ("german", MovieLanguage::GERMAN),
            ("flemish", MovieLanguage::FLEMISH),
            ("greek", MovieLanguage::GREEK),
            ("french", MovieLanguage::FRENCH),
            ("russian", MovieLanguage::RUSSIAN),
            ("bulgarian", MovieLanguage::BULGARIAN),
            ("brazilian", MovieLanguage::PORTUGUESE_BRAZIL),
            ("hungarian", MovieLanguage::HUNGARIAN),
            ("hebrew", MovieLanguage::HEBREW),
            ("polish", MovieLanguage::POLISH),
            ("chinese", MovieLanguage::CHINESE),
            ("spanish", MovieLanguage::SPANISH),
            ("catalan", MovieLanguage::CATALAN),
            ("ukrainian", MovieLanguage::UKRAINIAN),
            ("latvian", MovieLanguage::LATVIAN),
            ("romanian", MovieLanguage::ROMANIAN),
            ("telugu", MovieLanguage::TELUGU),
            ("vietnamese", MovieLanguage::VIETNAMESE),
            ("japanese", MovieLanguage::JAPANESE),
            ("korean", MovieLanguage::KOREAN),
            ("urdu", MovieLanguage::URDU),
            ("romansh", MovieLanguage::ROMANSH),
            ("mongolian", MovieLanguage::MONGOLIAN),
            ("georgian", MovieLanguage::GEORGIAN),
            ("irish", MovieLanguage::IRISH),
            ("original", MovieLanguage::ORIGINAL),
        ] {
            if found.success(group) {
                languages.push(language);
            }
        }
    }
    if languages.is_empty() {
        languages.push(MovieLanguage::UNKNOWN);
    }
    if languages == [MovieLanguage::GERMAN] {
        if GERMAN_DUAL_LANGUAGE.is_match(title) {
            languages.push(MovieLanguage::ORIGINAL);
        } else if GERMAN_MULTI_LANGUAGE.is_match(title) {
            languages.push(MovieLanguage::ORIGINAL);
            languages.push(MovieLanguage::ENGLISH);
        }
    }
    let mut distinct = Vec::with_capacity(languages.len());
    for language in languages {
        if !distinct.contains(&language) {
            distinct.push(language);
        }
    }
    distinct
}

/// The language of a subtitle file from its ISO code or language name
/// (Radarr's `ParseSubtitleLanguage`). The names tried include `Any`, as
/// upstream's list does.
#[must_use]
pub fn parse_movie_subtitle_language(file_name: &str) -> MovieLanguage {
    let simple = file_stem(file_name);
    if let Some(code) = subtitle_iso_code(simple) {
        return MovieIsoLanguage::find(&code).map_or(MovieLanguage::UNKNOWN, |iso| iso.language);
    }
    let lower = simple.to_lowercase();
    MovieLanguage::ALL
        .into_iter()
        .find(|language| lower.ends_with(&language.name.to_lowercase()))
        .unwrap_or(MovieLanguage::UNKNOWN)
}

#[must_use]
pub fn parse_movie_basic_subtitle(file_name: &str) -> SubtitleTitleInfo<MovieLanguage> {
    SubtitleTitleInfo {
        language_tags: parse_language_tags(file_name),
        language: parse_movie_subtitle_language(file_name),
        raw_title: None,
        title: None,
        copy: 0,
        title_first: false,
    }
}

/// Language, tags and title of a subtitle file named like
/// `Movie.2020.en.forced.Commentary.srt` (Radarr's
/// `ParseSubtitleLanguageInformation`); falls back to
/// [`parse_movie_basic_subtitle`] without exactly one ISO code and a title.
#[must_use]
pub fn parse_movie_subtitle_language_information(
    file_name: &str,
) -> SubtitleTitleInfo<MovieLanguage> {
    subtitle_information(file_name, |code| {
        MovieIsoLanguage::find(code).map_or(MovieLanguage::UNKNOWN, |iso| iso.language)
    })
    .unwrap_or_else(|| parse_movie_basic_subtitle(file_name))
}

//! A release's or file's languages, as upstream aggregates them: the
//! remote side (`AggregateLanguages`) and the local one
//! (`AggregateLanguage` with its file name and download augmenters).

use denkeeper_parser::language::{IsoLanguage, Language};
use denkeeper_parser::language_parser::parse_languages;
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::title_parser::normalize_episode_title;

/// A series' original language from the ISO code TMDB gives (`ja`).
#[must_use]
pub fn original_language(iso_code: Option<&str>) -> Language {
    iso_code
        .and_then(IsoLanguage::find)
        .map_or(Language::UNKNOWN, |found| found.language)
}

/// Stored languages (`[{id, name}]`, or bare ids) as languages.
#[must_use]
pub fn stored_languages(value: &serde_json::Value) -> Vec<Language> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("id").unwrap_or(item).as_i64())
        .filter_map(|id| i32::try_from(id).ok())
        .filter_map(Language::by_id)
        .collect()
}

fn only_unknown(languages: &[Language]) -> bool {
    languages.is_empty() || (languages.len() == 1 && languages[0] == Language::UNKNOWN)
}

/// Upstream's `AggregateLanguages` without a series: the indexer's
/// languages when it gave some, else the title's.
#[must_use]
pub fn unmatched_release_languages(
    parsed: &ParsedEpisodeInfo,
    release_languages: &[Language],
) -> Vec<Language> {
    if release_languages.is_empty() {
        parsed.languages.clone()
    } else {
        release_languages.to_vec()
    }
}

/// Upstream's `AggregateLanguages` for a release of a known series: the
/// indexer's languages, else the title's minus those that only came from
/// an episode title in it; the series' language when nothing is left, and
/// `Original` replaced by it. (Upstream's per-indexer multi-language
/// setting isn't ported.)
#[must_use]
pub fn release_languages(
    parsed: &ParsedEpisodeInfo,
    release_languages: &[Language],
    original: Language,
    episode_titles: &[&str],
) -> Vec<Language> {
    let mut languages = if release_languages.is_empty() {
        let mut tokens = parsed
            .release_tokens
            .clone()
            .unwrap_or_else(|| parsed.release_title.clone());
        let mut removed: Vec<Language> = Vec::new();
        for title in episode_titles {
            let title_languages = parse_languages(title);
            if title_languages.contains(&Language::UNKNOWN) {
                continue;
            }
            let normalized_title = normalize_episode_title(title);
            if normalized_title.is_empty() {
                continue;
            }
            // Upstream finds the episode title in the normalized tokens and
            // cuts that span from the raw ones.
            let normalized_tokens = normalize_episode_title(&tokens);
            if let Some(start) = normalized_tokens.find(&normalized_title)
                && let Some(span) = tokens.get(start..start + normalized_title.len())
            {
                let span = span.to_owned();
                tokens = tokens.replacen(&span, "", 1);
                removed.extend(title_languages);
            }
        }
        let still_there = parse_languages(&tokens);
        removed.retain(|language| !still_there.contains(language));
        parsed
            .languages
            .iter()
            .copied()
            .filter(|language| !removed.contains(language))
            .collect()
    } else {
        release_languages.to_vec()
    };
    if only_unknown(&languages) {
        languages = vec![original];
    }
    if let Some(position) = languages
        .iter()
        .position(|language| *language == Language::ORIGINAL)
    {
        languages.remove(position);
        if !languages.contains(&original) {
            languages.push(original);
        }
    }
    languages
}

/// Upstream's `AggregateLanguage` for a file: the series' language, then
/// each source in order (the file name, then the download's title) that
/// says more than "unknown" replaces it; languages that only come from an
/// episode title are dropped first.
#[must_use]
pub fn file_languages(
    original: Language,
    sources: &[&[Language]],
    episode_titles: &[&str],
) -> Vec<Language> {
    let from_titles: Vec<Language> = episode_titles
        .iter()
        .flat_map(|title| parse_languages(title))
        .collect();
    let mut languages = vec![original];
    for source in sources {
        let kept: Vec<Language> = source
            .iter()
            .copied()
            .filter(|language| !from_titles.contains(language))
            .collect();
        if !only_unknown(&kept) {
            languages = kept;
        }
    }
    languages
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_parser::title_parser::parse_title;

    #[test]
    fn original_languages_come_from_iso_codes() {
        assert_eq!(original_language(Some("ja")), Language::JAPANESE);
        assert_eq!(original_language(Some("xx")), Language::UNKNOWN);
        assert_eq!(original_language(None), Language::UNKNOWN);
    }

    #[test]
    fn a_release_without_languages_takes_the_series_language() {
        let parsed = parse_title("Frieren.S01E01.1080p.WEB-DL-GRP").unwrap();
        assert_eq!(
            release_languages(&parsed, &[], Language::JAPANESE, &[]),
            [Language::JAPANESE]
        );
        let french = parse_title("Frieren.S01E01.FRENCH.1080p.WEB-DL-GRP").unwrap();
        assert_eq!(
            release_languages(&french, &[], Language::JAPANESE, &[]),
            [Language::FRENCH]
        );
        assert_eq!(
            release_languages(&french, &[Language::GERMAN], Language::JAPANESE, &[]),
            [Language::GERMAN],
            "the indexer's languages win"
        );
    }

    #[test]
    fn an_episode_title_does_not_make_a_language() {
        let parsed = parse_title("Show.S01E05.The.French.Connection.1080p.WEB-DL-GRP").unwrap();
        assert!(
            parsed.languages.contains(&Language::FRENCH),
            "{:?}",
            parsed.languages
        );
        assert_eq!(
            release_languages(&parsed, &[], Language::ENGLISH, &["The French Connection"]),
            [Language::ENGLISH]
        );
    }

    #[test]
    fn files_take_the_last_source_that_says_something() {
        assert_eq!(
            file_languages(Language::JAPANESE, &[&[Language::UNKNOWN], &[]], &[]),
            [Language::JAPANESE]
        );
        assert_eq!(
            file_languages(
                Language::JAPANESE,
                &[&[Language::FRENCH], &[Language::GERMAN]],
                &[]
            ),
            [Language::GERMAN]
        );
        assert_eq!(
            file_languages(Language::ENGLISH, &[&[Language::FRENCH]], &["French Kiss"]),
            [Language::ENGLISH]
        );
    }
}

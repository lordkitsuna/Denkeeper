//! Lidarr's name cleaning for artists and albums (D177), ported from
//! Lidarr's `Parser.CleanArtistName` and `Parser.NormalizeTitle` (GPLv3,
//! Copyright Team Lidarr).

use std::sync::LazyLock;

use crate::title_parser::clean_series_title;
use crate::upstream_regex::{Options, UpstreamRegex};

fn regex(pattern: &str, ignore_case: bool) -> UpstreamRegex {
    UpstreamRegex::fixed(
        pattern,
        Options {
            ignore_case,
            ignore_pattern_whitespace: false,
        },
    )
}

/// Lidarr's `WordDelimiterRegex`.
static WORD_DELIMITER: LazyLock<UpstreamRegex> =
    LazyLock::new(|| regex(r"(\s|\.|,|_|-|=|\|)+", false));
/// Lidarr's `PunctuationRegex`.
static PUNCTUATION: LazyLock<UpstreamRegex> = LazyLock::new(|| regex(r"[^\w\s]", false));
/// Lidarr's `CommonWordRegex`.
static COMMON_WORD: LazyLock<UpstreamRegex> =
    LazyLock::new(|| regex(r"\b(a|an|the|and|or|of)\b\s?", true));
/// Lidarr's `DuplicateSpacesRegex`.
static DUPLICATE_SPACES: LazyLock<UpstreamRegex> = LazyLock::new(|| regex(r"\s{2,}", false));

/// Lidarr's `NormalizeTitle`, an artist's sort name: words apart, no
/// punctuation or common words, lowercase.
#[must_use]
pub fn normalize_artist_title(title: &str) -> String {
    let title = WORD_DELIMITER.replace_all(title, " ");
    let title = PUNCTUATION.replace_all(&title, "");
    let title = COMMON_WORD.replace_all(&title, "");
    let title = DUPLICATE_SPACES.replace_all(&title, " ");
    title.trim().to_lowercase()
}

/// Lidarr's `CleanArtistName`: Sonarr's clean title rule (letters and
/// digits, lowercase, no diacritics or inner articles, `%` as
/// `percent`, all-digit names kept), except that a blank name is empty.
#[must_use]
pub fn clean_artist_name(name: &str) -> String {
    if name.trim().is_empty() {
        return String::new();
    }
    clean_series_title(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_clean_as_lidarrs() {
        assert_eq!(clean_artist_name("The Beatles"), "thebeatles");
        assert_eq!(clean_artist_name("Simon & Garfunkel"), "simongarfunkel");
        assert_eq!(clean_artist_name("Sigur Rós"), "sigurros");
        assert_eq!(clean_artist_name("Of Monsters and Men"), "ofmonstersmen");
        assert_eq!(clean_artist_name("100% Pure"), "100percentpure");
        assert_eq!(clean_artist_name("1990"), "1990");
        assert_eq!(clean_artist_name("  "), "");
    }

    #[test]
    fn sort_names_normalize_as_lidarrs() {
        assert_eq!(normalize_artist_title("The Beatles"), "beatles");
        assert_eq!(normalize_artist_title("AC/DC"), "acdc");
        assert_eq!(
            normalize_artist_title("Florence + the Machine"),
            "florence machine"
        );
        assert_eq!(normalize_artist_title("Sigur Rós"), "sigur rós");
    }
}

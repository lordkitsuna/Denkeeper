//! Lidarr's name cleaning for artists and albums (D177), ported from
//! Lidarr's `Parser.CleanArtistName` (GPLv3, Copyright Team Lidarr).

use crate::title_parser::clean_series_title;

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
}

//! [`SearchCriteria`]: what to search for (upstream's
//! `IndexerSearch/Definitions`).

use chrono::NaiveDate;

/// The series' ids an indexer may search by; 0 or `None` when unknown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeriesIds {
    pub tvdb_id: i32,
    pub tvrage_id: i32,
    pub tvmaze_id: i32,
    pub imdb_id: Option<String>,
    pub tmdb_id: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchCriteria {
    pub series: SeriesIds,
    pub is_anime: bool,
    /// Titles to search by: the series title and its alternate titles
    /// (upstream: scene titles).
    pub scene_titles: Vec<String>,
    /// Titles that already name a season (anime season aliases).
    pub season_scene_titles: Vec<String>,
    pub kind: SearchKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchKind {
    SingleEpisode {
        season: i32,
        episode: i32,
    },
    Season {
        season: i32,
    },
    DailyEpisode {
        air_date: NaiveDate,
    },
    DailySeason {
        year: i32,
    },
    AnimeEpisode {
        absolute: i32,
        season: i32,
        episode: i32,
    },
    AnimeSeason {
        season: i32,
        /// Send the standard format queries (ids and titles with the
        /// season) whatever the indexer's setting: D10's pack queries.
        packs_first: bool,
    },
    /// Specials, searched by `<series title> <episode title>` queries.
    Special {
        episode_query_titles: Vec<String>,
    },
    /// The user's own words for an interactive search (D191): one text
    /// search, no ids or titles of the series.
    Text {
        query: String,
    },
}

impl SearchCriteria {
    /// Upstream's `CleanSceneTitles`, without duplicates.
    #[must_use]
    pub fn clean_scene_titles(&self) -> Vec<String> {
        dedup(
            self.scene_titles
                .iter()
                .map(|title| clean_scene_title(title)),
        )
    }

    /// Upstream's `AllSceneTitles`: the titles as they are, then clean.
    #[must_use]
    pub fn all_scene_titles(&self) -> Vec<String> {
        dedup(
            self.scene_titles
                .iter()
                .cloned()
                .chain(self.clean_scene_titles()),
        )
    }

    pub(crate) fn clean_season_scene_titles(&self) -> Vec<String> {
        dedup(
            self.season_scene_titles
                .iter()
                .map(|title| clean_scene_title(title)),
        )
    }

    pub(crate) fn all_season_scene_titles(&self) -> Vec<String> {
        dedup(
            self.season_scene_titles
                .iter()
                .cloned()
                .chain(self.clean_season_scene_titles()),
        )
    }
}

/// A movie search (Radarr's `MovieSearchCriteria`): the movie's ids and
/// year, and its titles (its title, original title and the translations in
/// wanted languages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieSearchCriteria {
    pub tmdb_id: i32,
    /// `tt0133093`; `None` when TMDB gave none.
    pub imdb_id: Option<String>,
    pub year: i32,
    pub scene_titles: Vec<String>,
}

impl MovieSearchCriteria {
    /// Radarr's `CleanSceneTitles`.
    #[must_use]
    pub fn clean_scene_titles(&self) -> Vec<String> {
        dedup(
            self.scene_titles
                .iter()
                .map(|title| clean_scene_title(title)),
        )
    }
}

/// A music search (Lidarr's `ArtistSearchCriteria` and
/// `AlbumSearchCriteria`; D177): the artist's name, and for an album its
/// title, disambiguation and year.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicSearchCriteria {
    pub artist_name: String,
    /// The artist's other names (MusicBrainz's aliases): the first
    /// [`MAX_ALIAS_SEARCHES`] that read differently are searched in a last
    /// tier, when the name found nothing (D191; Lidarr #3481).
    pub aliases: Vec<String>,
    /// `None` for an artist search.
    pub album: Option<AlbumQuery>,
}

/// The album an album search asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumQuery {
    pub title: String,
    /// Empty when MusicBrainz gave none.
    pub disambiguation: String,
    /// 0 when the album has no release date.
    pub year: i32,
}

/// How many of an artist's aliases a search tries: MusicBrainz lists
/// sort names and misspellings too, and each one is a request per indexer.
pub const MAX_ALIAS_SEARCHES: usize = 3;

impl MusicSearchCriteria {
    /// The aliases a search tries, as [`Self::artist_query`] or
    /// [`Self::clean_artist_query`] (`raw`) would give them: those whose
    /// clean query differs from the name's and from each earlier one's.
    #[must_use]
    pub fn alias_queries(&self, raw: bool) -> Vec<String> {
        let mut seen = vec![self.clean_artist_query().to_lowercase()];
        let mut queries = Vec::new();
        for alias in &self.aliases {
            let clean = music_query_title(alias);
            if alias.trim().is_empty() || seen.contains(&clean.to_lowercase()) {
                continue;
            }
            seen.push(clean.to_lowercase());
            queries.push(if raw { alias.clone() } else { clean });
            if queries.len() == MAX_ALIAS_SEARCHES {
                break;
            }
        }
        queries
    }

    /// Lidarr's `ArtistQuery`.
    #[must_use]
    pub fn artist_query(&self) -> &str {
        &self.artist_name
    }

    /// Lidarr's `CleanArtistQuery`.
    #[must_use]
    pub fn clean_artist_query(&self) -> String {
        music_query_title(&self.artist_name)
    }

    /// Lidarr's `AlbumQuery`: the title, `+` and the disambiguation when
    /// there is one.
    #[must_use]
    pub fn album_query(&self) -> Option<String> {
        self.album.as_ref().map(|album| {
            if album.disambiguation.trim().is_empty() {
                album.title.clone()
            } else {
                format!("{}+{}", album.title, album.disambiguation)
            }
        })
    }

    /// Lidarr's `CleanAlbumQuery`.
    #[must_use]
    pub fn clean_album_query(&self) -> Option<String> {
        self.album_query().map(|query| music_query_title(&query))
    }
}

/// Lidarr's `SearchCriteriaBase.GetQueryTitle`: "Various Artists" as `VA`,
/// no leading "the", curly and back quotes as `'`, everything but word
/// characters and `'` a single `+`, accents removed, `+` and spaces
/// trimmed; the title itself when nothing is left.
#[must_use]
pub fn music_query_title(title: &str) -> String {
    let title = if title == "Various Artists" {
        "VA"
    } else {
        title
    };
    let mut text = title;
    // `get`, not slicing: byte 3 may fall inside a character ("Брат").
    if let Some(rest) = strip_the(text) {
        // `^the\s`: one whitespace character after it.
        let space = rest.chars().next().map_or(1, char::len_utf8);
        text = &rest[space..];
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let c = if matches!(c, '`' | '\u{b4}' | '\u{2018}' | '\u{2019}') {
            '\''
        } else {
            c
        };
        if c.is_alphanumeric() || c == '_' || c == '\'' {
            out.push(c);
        } else if !out.ends_with('+') {
            out.push('+');
        }
    }
    let clean = denkeeper_parser::remove_diacritics(&out)
        .trim_matches(['+', ' '])
        .to_owned();
    if clean.is_empty() {
        title.to_owned()
    } else {
        clean
    }
}

/// What follows a leading "the" (any case) that a whitespace character
/// follows, starting with that character.
fn strip_the(text: &str) -> Option<&str> {
    let rest = text
        .get(..3)
        .filter(|start| start.eq_ignore_ascii_case("the"))
        .and_then(|_| text.get(3..))?;
    rest.starts_with(char::is_whitespace).then_some(rest)
}

fn dedup(titles: impl Iterator<Item = String>) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for title in titles {
        if !unique.contains(&title) {
            unique.push(title);
        }
    }
    unique
}

/// Upstream's `SearchCriteriaBase.GetCleanSceneTitle`: no leading "the",
/// `&` as "and", apostrophes and dots dropped, everything else that isn't a
/// word character a single `+`, diacritics removed.
#[must_use]
pub fn clean_scene_title(title: &str) -> String {
    let mut text = title;
    if let Some(rest) = strip_the(text) {
        // Upstream drops four characters (`Substring(4)`): "the" and one
        // more, the whitespace character, whatever its UTF-8 length.
        let space = rest.chars().next().map_or(1, char::len_utf8);
        text = &rest[space..];
    }
    let text = text.replace('&', "and");
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\'' | '.' | '`' | '\u{b4}' | '\u{2018}' | '\u{2019}') {
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.ends_with('+') {
            out.push('+');
        }
    }
    denkeeper_parser::remove_diacritics(&out)
        .trim_matches(['+', ' '])
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_titles_clean_as_upstream() {
        assert_eq!(
            clean_scene_title("The Office (US)"),
            "Office+US",
            "leading the, brackets"
        );
        assert_eq!(
            clean_scene_title("Edith & Little"),
            "Edith+and+Little",
            "ampersand"
        );
        assert_eq!(
            clean_scene_title("Grey's Anatomy"),
            "Greys+Anatomy",
            "apostrophe dropped"
        );
        assert_eq!(
            clean_scene_title("Monkey+Island"),
            "Monkey+Island",
            "plus kept single"
        );
        assert_eq!(clean_scene_title("Pokémon"), "Pokemon", "diacritics");
        assert_eq!(
            clean_scene_title("Theodore"),
            "Theodore",
            "the only as a word"
        );
    }

    #[test]
    fn titles_with_wide_characters_dont_panic() {
        // Byte 3 falls inside a character in each.
        for title in ["Брат", "Amélie", "Thé Dansant", "Señora", "Thé"] {
            assert!(!clean_scene_title(title).is_empty(), "{title}");
            assert!(!music_query_title(title).is_empty(), "{title}");
        }
        assert_eq!(clean_scene_title("Amélie"), "Amelie");
        assert_eq!(music_query_title("The\u{a0}Kinks"), "Kinks", "a wide space");
        assert_eq!(clean_scene_title("The\u{a0}Kinks"), "Kinks");
    }
}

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
    if text.len() >= 4
        && text[..3].eq_ignore_ascii_case("the")
        && text[3..].starts_with(char::is_whitespace)
    {
        text = &text[4..];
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
}

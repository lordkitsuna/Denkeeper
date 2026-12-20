//! What parsing a movie release title yields: Radarr's `ParsedMovieInfo`
//! (GPLv3, Copyright Team Radarr).

use crate::movie_language::MovieLanguage;
use crate::movie_quality_parser::MovieQualityModel;

/// Radarr's `ParsedMovieInfo`. Absent text values are empty strings where
/// upstream gives `""` and `None` where it gives `null`, so callers can
/// follow upstream's checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedMovieInfo {
    /// The title as read, then each `AKA` or `/` alternative; never empty.
    pub movie_titles: Vec<String>,
    /// The name as given to the parser.
    pub original_title: String,
    /// The name without its extension, reversed back when it was reversed.
    pub release_title: String,
    /// The release title with the movie title replaced by `A Movie` (or
    /// `A.Movie`), so groups and editions aren't read from the title.
    pub simple_release_title: String,
    pub quality: MovieQualityModel,
    pub release_group: Option<String>,
    /// An anime release's CRC (`[ABCD1234]`), or empty.
    pub release_hash: String,
    /// `Director's Cut`, `IMAX` and the like, dots as spaces; or empty.
    pub edition: String,
    /// 0 when the title has none.
    pub year: i32,
    /// `tt` and 7 or 8 digits, or empty.
    pub imdb_id: String,
    /// From `tmdbid-603`; 0 when absent.
    pub tmdb_id: i32,
    /// The subtitle tag (`KORSUB`), `Generic Hardcoded Subs` for `HC` or
    /// `SUBBED`, or `None`.
    pub hardcoded_subs: Option<String>,
    /// Radarr's language parser's reading of the simple release title
    /// (D126): `[Unknown]` when it names none.
    pub languages: Vec<MovieLanguage>,
}

impl ParsedMovieInfo {
    /// Upstream's `PrimaryMovieTitle`: the first title.
    #[must_use]
    pub fn primary_movie_title(&self) -> &str {
        self.movie_titles.first().map_or("", String::as_str)
    }
}

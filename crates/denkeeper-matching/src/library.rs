//! What matching needs to know about the library, loaded by the caller.

use chrono::NaiveDate;

/// Upstream's `SeriesTypes`, as matching uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeriesKind {
    Standard,
    Daily,
    Anime,
}

/// How a series is recognized in a release name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesIdentity {
    pub id: i32,
    pub title: String,
    /// Upstream's `CleanTitle` ([`denkeeper_parser::title_parser::clean_series_title`]).
    pub clean_title: String,
    pub clean_original_title: Option<String>,
    pub year: Option<i32>,
    pub kind: SeriesKind,
    pub tvdb_id: Option<i32>,
    pub tmdb_id: Option<i32>,
    pub tvrage_id: Option<i32>,
    pub imdb_id: Option<String>,
    /// Clean alternate titles (scene names and aliases).
    pub alternate_titles: Vec<String>,
}

/// One episode as content: no numbers (D14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeContent {
    pub id: i32,
    pub title: Option<String>,
    pub air_date: Option<NaiveDate>,
}

/// One entry of an ordering: `season`x`episode` (and maybe `absolute`) is
/// `episode_id`, or piece `part` of it when the ordering splits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub episode_id: i32,
    pub part: i16,
    pub season: i32,
    pub episode: i32,
    pub absolute: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderingData {
    pub id: i32,
    /// `official`, `dvd`, `absolute`, ...
    pub kind: String,
    /// `tmdb`, `tvdb`, `scene`, `user`.
    pub provider: String,
    pub name: String,
    pub is_display: bool,
    /// Displayed because the user picked it: any displayed ordering but
    /// TMDB's aired order (D239), and the aired order once picked on the
    /// Edit page (D246). Its reading settles a file the orderings read
    /// differently.
    pub is_chosen: bool,
    /// Season numbers and their titles.
    pub seasons: Vec<(i32, Option<String>)>,
    pub entries: Vec<Entry>,
}

impl OrderingData {
    /// TMDB's aired order, the fallback when nothing else decides.
    #[must_use]
    pub fn is_aired_order(&self) -> bool {
        self.kind == "official"
    }
}

/// One series' episodes and every ordering of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesLibrary {
    pub series_id: i32,
    pub kind: SeriesKind,
    pub episodes: Vec<EpisodeContent>,
    pub orderings: Vec<OrderingData>,
}

impl SeriesLibrary {
    #[must_use]
    pub fn episode(&self, id: i32) -> Option<&EpisodeContent> {
        self.episodes.iter().find(|episode| episode.id == id)
    }
}

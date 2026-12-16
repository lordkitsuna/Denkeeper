//! What naming reads: the series, its episodes and the file (the fields of
//! upstream's `Series`, `Episode` and `EpisodeFile` the builder uses).

/// Upstream's `SeriesTypes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NamingSeriesType {
    #[default]
    Standard,
    Daily,
    Anime,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingSeries {
    pub title: String,
    /// 0 when unknown.
    pub year: i32,
    pub series_type: NamingSeriesType,
    pub imdb_id: Option<String>,
    /// 0 when unknown.
    pub tvdb_id: i64,
    pub tvmaze_id: i64,
    pub tmdb_id: i64,
    /// Season titles where there are any, by season number.
    pub season_titles: Vec<(i32, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingEpisode {
    pub season_number: i32,
    pub episode_number: i32,
    pub absolute_episode_number: Option<i32>,
    pub title: String,
    /// `yyyy-MM-dd`.
    pub air_date: Option<String>,
}

/// The episode file. Media info doesn't exist here (D28): its tokens are
/// empty.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingFile {
    /// 0 for a file not stored yet.
    pub id: i32,
    pub scene_name: Option<String>,
    /// Relative to the series folder; the path stands in without one.
    pub relative_path: Option<String>,
    pub path: Option<String>,
    pub release_group: Option<String>,
    pub release_hash: Option<String>,
    /// The quality definition's title (`WEBDL-1080p`).
    pub quality_title: String,
    pub revision_version: i32,
    pub revision_real: i32,
}

/// A custom format the file matches.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingFormat {
    pub name: String,
    pub include_when_renaming: bool,
}

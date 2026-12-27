//! The series index's view, filter, sort and table columns (upstream's `seriesOptionsStore`
//! and `useSeries` predicates): read from the query, else from the cookie
//! the last choice left, so the index opens as it was left (upstream keeps
//! them in local storage).

use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use denkeeper_api::SeriesResource;

/// The cookie holding the last choice, as a query string.
pub const OPTIONS_COOKIE: &str = "denkeeper-series-index";

/// A value the query or cookie may carry that isn't one of ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownOption;

/// Upstream's index views; the table is Denkeeper's default (the owner).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Table,
    Posters,
    Overview,
}

impl View {
    pub const ALL: [Self; 3] = [Self::Table, Self::Posters, Self::Overview];

    pub fn key(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::Posters => "posters",
            Self::Overview => "overview",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Table => "Table",
            Self::Posters => "Posters",
            Self::Overview => "Overview",
        }
    }
}

impl FromStr for View {
    type Err = UnknownOption;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|view| view.key() == text)
            .ok_or(UnknownOption)
    }
}

/// Upstream's predefined filters (`useSeries.ts` `FILTERS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Monitored,
    Unmonitored,
    Continuing,
    Ended,
    /// Any episode without a file (upstream's `missing` predicate).
    Missing,
    /// A saved custom filter by id (upstream's numeric `selectedFilterKey`;
    /// D110); the page applies it.
    Custom(i32),
}

impl Filter {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Monitored,
        Self::Unmonitored,
        Self::Continuing,
        Self::Ended,
        Self::Missing,
    ];

    pub fn key(self) -> String {
        match self {
            Self::All => "all",
            Self::Monitored => "monitored",
            Self::Unmonitored => "unmonitored",
            Self::Continuing => "continuing",
            Self::Ended => "ended",
            Self::Missing => "missing",
            Self::Custom(id) => return id.to_string(),
        }
        .to_owned()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Monitored => "Monitored Only",
            Self::Unmonitored => "Unmonitored Only",
            Self::Continuing => "Continuing Only",
            Self::Ended => "Ended Only",
            Self::Missing => "Missing Episodes",
            Self::Custom(_) => "Custom Filter",
        }
    }

    pub fn keeps(self, series: &SeriesResource) -> bool {
        let statistics = &series.statistics;
        match self {
            Self::All => true,
            Self::Monitored => series.monitored,
            Self::Unmonitored => !series.monitored,
            Self::Continuing => series.status == "continuing",
            Self::Ended => series.status == "ended",
            Self::Missing => statistics.episode_count - statistics.episode_file_count > 0,
            Self::Custom(_) => true,
        }
    }
}

impl FromStr for Filter {
    type Err = UnknownOption;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|filter| filter.key() == text)
            .or_else(|| text.parse().ok().filter(|id| *id > 0).map(Self::Custom))
            .ok_or(UnknownOption)
    }
}

/// Upstream's sort menu keys (those the resource has), with its
/// predicates; ties go by sort title, ascending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    /// The status text, as upstream's default predicate.
    Status,
    #[default]
    SortTitle,
    Network,
    QualityProfile,
    NextAiring,
    PreviousAiring,
    Added,
    SeasonCount,
    /// Percent with files, ties by episode count (upstream's
    /// `episodeProgress`).
    EpisodeProgress,
    /// Every episode, unaired included (upstream's `episodeCount`).
    EpisodeCount,
    Year,
    Path,
    SizeOnDisk,
    AverageSizePerEpisode,
    Ratings,
}

impl SortKey {
    pub const ALL: [Self; 15] = [
        Self::Status,
        Self::SortTitle,
        Self::Network,
        Self::QualityProfile,
        Self::NextAiring,
        Self::PreviousAiring,
        Self::Added,
        Self::SeasonCount,
        Self::EpisodeProgress,
        Self::EpisodeCount,
        Self::Year,
        Self::Path,
        Self::SizeOnDisk,
        Self::AverageSizePerEpisode,
        Self::Ratings,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::SortTitle => "sortTitle",
            Self::Network => "network",
            Self::QualityProfile => "qualityProfileId",
            Self::NextAiring => "nextAiring",
            Self::PreviousAiring => "previousAiring",
            Self::Added => "added",
            Self::SeasonCount => "seasonCount",
            Self::EpisodeProgress => "episodeProgress",
            Self::EpisodeCount => "episodeCount",
            Self::Year => "year",
            Self::Path => "path",
            Self::SizeOnDisk => "sizeOnDisk",
            Self::AverageSizePerEpisode => "averageSizePerEpisode",
            Self::Ratings => "ratings",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Status => "Monitored/Status",
            Self::SortTitle => "Title",
            Self::Network => "Network",
            Self::QualityProfile => "Quality Profile",
            Self::NextAiring => "Next Airing",
            Self::PreviousAiring => "Previous Airing",
            Self::Added => "Added",
            Self::SeasonCount => "Seasons",
            Self::EpisodeProgress => "Episodes",
            Self::EpisodeCount => "Episode Count",
            Self::Year => "Year",
            Self::Path => "Path",
            Self::SizeOnDisk => "Size on Disk",
            Self::AverageSizePerEpisode => "Average Episode Size",
            Self::Ratings => "Rating",
        }
    }
}

impl FromStr for SortKey {
    type Err = UnknownOption;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|key| key.key() == text)
            .ok_or(UnknownOption)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    Ascending,
    Descending,
}

impl Direction {
    pub fn key(self) -> &'static str {
        match self {
            Self::Ascending => "asc",
            Self::Descending => "desc",
        }
    }
}

impl FromStr for Direction {
    type Err = UnknownOption;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "asc" => Ok(Self::Ascending),
            "desc" => Ok(Self::Descending),
            _ => Err(UnknownOption),
        }
    }
}

/// The table's columns that can be turned on and off (upstream's
/// `seriesOptionsStore` columns, in its order; D111). The title and status
/// always show; upstream's `originalLanguage`, `releaseTypes` and
/// `episodeFileQualities` are left out, as the series resource leaves them
/// empty here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    SeriesType,
    Network,
    QualityProfile,
    NextAiring,
    PreviousAiring,
    OriginalCountry,
    Added,
    SeasonCount,
    SeasonFolder,
    EpisodeProgress,
    EpisodeCount,
    LatestSeason,
    Year,
    Path,
    SizeOnDisk,
    AverageSizePerEpisode,
    Genres,
    Ratings,
    Certification,
    ReleaseGroups,
    Tags,
    UseSceneNumbering,
    MonitorNewItems,
}

impl Column {
    pub const ALL: [Self; 23] = [
        Self::SeriesType,
        Self::Network,
        Self::QualityProfile,
        Self::NextAiring,
        Self::PreviousAiring,
        Self::OriginalCountry,
        Self::Added,
        Self::SeasonCount,
        Self::SeasonFolder,
        Self::EpisodeProgress,
        Self::EpisodeCount,
        Self::LatestSeason,
        Self::Year,
        Self::Path,
        Self::SizeOnDisk,
        Self::AverageSizePerEpisode,
        Self::Genres,
        Self::Ratings,
        Self::Certification,
        Self::ReleaseGroups,
        Self::Tags,
        Self::UseSceneNumbering,
        Self::MonitorNewItems,
    ];

    /// Upstream's column name.
    pub fn key(self) -> &'static str {
        match self {
            Self::SeriesType => "seriesType",
            Self::Network => "network",
            Self::QualityProfile => "qualityProfileId",
            Self::NextAiring => "nextAiring",
            Self::PreviousAiring => "previousAiring",
            Self::OriginalCountry => "originalCountry",
            Self::Added => "added",
            Self::SeasonCount => "seasonCount",
            Self::SeasonFolder => "seasonFolder",
            Self::EpisodeProgress => "episodeProgress",
            Self::EpisodeCount => "episodeCount",
            Self::LatestSeason => "latestSeason",
            Self::Year => "year",
            Self::Path => "path",
            Self::SizeOnDisk => "sizeOnDisk",
            Self::AverageSizePerEpisode => "averageSizePerEpisode",
            Self::Genres => "genres",
            Self::Ratings => "ratings",
            Self::Certification => "certification",
            Self::ReleaseGroups => "releaseGroups",
            Self::Tags => "tags",
            Self::UseSceneNumbering => "useSceneNumbering",
            Self::MonitorNewItems => "monitorNewItems",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SeriesType => "Type",
            Self::Network => "Network",
            Self::QualityProfile => "Quality Profile",
            Self::NextAiring => "Next Airing",
            Self::PreviousAiring => "Previous Airing",
            Self::OriginalCountry => "Original Country",
            Self::Added => "Added",
            Self::SeasonCount => "Seasons",
            Self::SeasonFolder => "Season Folder",
            Self::EpisodeProgress => "Episodes",
            Self::EpisodeCount => "Episode Count",
            Self::LatestSeason => "Latest Season",
            Self::Year => "Year",
            Self::Path => "Path",
            Self::SizeOnDisk => "Size on Disk",
            Self::AverageSizePerEpisode => "Average Episode Size",
            Self::Genres => "Genres",
            Self::Ratings => "Rating",
            Self::Certification => "Certification",
            Self::ReleaseGroups => "Release Groups",
            Self::Tags => "Tags",
            Self::UseSceneNumbering => "Scene Numbering",
            Self::MonitorNewItems => "Monitor New Seasons",
        }
    }

    /// The sort key its header picks; `None` shows a plain header.
    pub fn sort(self) -> Option<SortKey> {
        Some(match self {
            Self::Network => SortKey::Network,
            Self::QualityProfile => SortKey::QualityProfile,
            Self::NextAiring => SortKey::NextAiring,
            Self::PreviousAiring => SortKey::PreviousAiring,
            Self::Added => SortKey::Added,
            Self::SeasonCount => SortKey::SeasonCount,
            Self::EpisodeProgress => SortKey::EpisodeProgress,
            Self::EpisodeCount => SortKey::EpisodeCount,
            Self::Year => SortKey::Year,
            Self::Path => SortKey::Path,
            Self::SizeOnDisk => SortKey::SizeOnDisk,
            Self::AverageSizePerEpisode => SortKey::AverageSizePerEpisode,
            Self::Ratings => SortKey::Ratings,
            _ => return None,
        })
    }

    /// The cell's class: numbers right-aligned; the default columns that
    /// hide on small screens keep doing so.
    pub fn class(self) -> &'static str {
        match self {
            Self::Network | Self::QualityProfile => "hide-small",
            Self::SizeOnDisk => "numeric hide-small",
            Self::SeasonCount
            | Self::EpisodeCount
            | Self::LatestSeason
            | Self::Year
            | Self::AverageSizePerEpisode
            | Self::Ratings => "numeric",
            _ => "",
        }
    }

    fn bit(self) -> u32 {
        let index = Self::ALL
            .iter()
            .position(|column| *column == self)
            .unwrap_or_default();
        1 << index
    }
}

/// The columns shown, as a set. The default is the table the owner kept:
/// network, quality profile, next airing, seasons, episodes and size on
/// disk (upstream's, except that it hides size and shows nothing more).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Columns(u32);

impl Default for Columns {
    fn default() -> Self {
        [
            Column::Network,
            Column::QualityProfile,
            Column::NextAiring,
            Column::SeasonCount,
            Column::EpisodeProgress,
            Column::SizeOnDisk,
        ]
        .into_iter()
        .collect()
    }
}

impl FromIterator<Column> for Columns {
    fn from_iter<I: IntoIterator<Item = Column>>(columns: I) -> Self {
        Self(
            columns
                .into_iter()
                .fold(0, |set, column| set | column.bit()),
        )
    }
}

impl Columns {
    pub fn shows(self, column: Column) -> bool {
        self.0 & column.bit() != 0
    }

    /// The shown columns in upstream's order.
    pub fn visible(self) -> impl Iterator<Item = Column> {
        Column::ALL
            .into_iter()
            .filter(move |column| self.shows(*column))
    }
}

impl FromStr for Columns {
    type Err = UnknownOption;

    /// Comma-separated column keys; unknown ones are skipped, so a column
    /// dropped later doesn't lose the rest. Empty shows only the title.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(text
            .split(',')
            .filter_map(|key| Column::ALL.into_iter().find(|column| column.key() == key))
            .collect())
    }
}

impl fmt::Display for Columns {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<_> = self.visible().map(Column::key).collect();
        f.write_str(&keys.join(","))
    }
}

/// What the index shows and in which order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IndexOptions {
    pub view: View,
    pub filter: Filter,
    pub sort: SortKey,
    pub direction: Direction,
    pub columns: Columns,
}

/// Raw choices, from the query or the cookie.
#[derive(Debug, Clone, Copy, Default)]
pub struct RawOptions<'a> {
    pub view: Option<&'a str>,
    pub filter: Option<&'a str>,
    pub sort: Option<&'a str>,
    pub direction: Option<&'a str>,
    pub columns: Option<&'a str>,
}

impl RawOptions<'_> {
    pub fn is_empty(&self) -> bool {
        self.view.is_none()
            && self.filter.is_none()
            && self.sort.is_none()
            && self.direction.is_none()
            && self.columns.is_none()
    }

    /// Unknown values fall back to the defaults.
    pub fn resolve(&self) -> IndexOptions {
        IndexOptions {
            view: self.view.and_then(|v| v.parse().ok()).unwrap_or_default(),
            filter: self.filter.and_then(|v| v.parse().ok()).unwrap_or_default(),
            sort: self.sort.and_then(|v| v.parse().ok()).unwrap_or_default(),
            direction: self
                .direction
                .and_then(|v| v.parse().ok())
                .unwrap_or_default(),
            columns: self
                .columns
                .and_then(|v| v.parse().ok())
                .unwrap_or_default(),
        }
    }
}

/// Reads the cookie's query string (`view=posters&sort=added&dir=desc`).
pub fn from_cookie(value: &str) -> RawOptions<'_> {
    let mut raw = RawOptions::default();
    for pair in value.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        match key {
            "view" => raw.view = Some(value),
            "filter" => raw.filter = Some(value),
            "sort" => raw.sort = Some(value),
            "dir" => raw.direction = Some(value),
            "cols" => raw.columns = Some(value),
            _ => {}
        }
    }
    raw
}

impl fmt::Display for IndexOptions {
    /// As a query string (also the cookie's value): only plain keys, so
    /// nothing needs escaping.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "view={}&filter={}&sort={}&dir={}",
            self.view.key(),
            self.filter.key(),
            self.sort.key(),
            self.direction.key()
        )?;
        // Only when changed, so the usual cookie stays short.
        if self.columns != Columns::default() {
            write!(f, "&cols={}", self.columns)?;
        }
        Ok(())
    }
}

impl IndexOptions {
    /// The query string with one part changed, for the menus' links.
    pub fn with_view(self, view: View) -> String {
        Self { view, ..self }.to_string()
    }

    pub fn with_filter(self, filter: Filter) -> String {
        Self { filter, ..self }.to_string()
    }

    /// Sorting by `sort`: the other direction when it is already the key,
    /// as upstream's headers and menu toggle.
    pub fn with_sort(self, sort: SortKey) -> String {
        let direction = match (self.sort == sort, self.direction) {
            (true, Direction::Ascending) => Direction::Descending,
            _ => Direction::Ascending,
        };
        Self {
            sort,
            direction,
            ..self
        }
        .to_string()
    }

    pub fn with_columns(self, columns: Columns) -> String {
        Self { columns, ..self }.to_string()
    }

    /// The arrow a column header shows when it is the sort key.
    pub fn arrow(self, sort: SortKey) -> &'static str {
        match (self.sort == sort, self.direction) {
            (false, _) => "",
            (true, Direction::Ascending) => "▲",
            (true, Direction::Descending) => "▼",
        }
    }
}

/// Upstream's sort: the key in the chosen direction, then sort title
/// ascending. Series without the date sort last either way, as upstream's
/// airing predicates put them.
pub fn compare(
    options: IndexOptions,
    profile_name: impl Fn(i32) -> String,
    a: &SeriesResource,
    b: &SeriesResource,
) -> Ordering {
    let primary = match options.sort {
        SortKey::NextAiring => return airing(a.next_airing, b.next_airing, options, a, b),
        SortKey::PreviousAiring => {
            return airing(a.previous_airing, b.previous_airing, options, a, b);
        }
        SortKey::Status => a.status.cmp(b.status),
        SortKey::SortTitle => a.sort_title.cmp(&b.sort_title),
        SortKey::Network => lower(a.network.as_deref()).cmp(&lower(b.network.as_deref())),
        SortKey::QualityProfile => profile_name(a.quality_profile_id)
            .to_lowercase()
            .cmp(&profile_name(b.quality_profile_id).to_lowercase()),
        SortKey::Added => a.added.cmp(&b.added),
        SortKey::SeasonCount => a.statistics.season_count.cmp(&b.statistics.season_count),
        SortKey::EpisodeProgress => episode_progress(a).total_cmp(&episode_progress(b)),
        SortKey::EpisodeCount => a
            .statistics
            .total_episode_count
            .cmp(&b.statistics.total_episode_count),
        SortKey::Year => a.year.cmp(&b.year),
        SortKey::Path => lower(a.path.as_deref()).cmp(&lower(b.path.as_deref())),
        SortKey::SizeOnDisk => a.statistics.size_on_disk.cmp(&b.statistics.size_on_disk),
        SortKey::AverageSizePerEpisode => average_size(a).cmp(&average_size(b)),
        SortKey::Ratings => rating(a).total_cmp(&rating(b)),
    };
    let primary = match options.direction {
        Direction::Ascending => primary,
        Direction::Descending => primary.reverse(),
    };
    primary.then_with(|| a.sort_title.cmp(&b.sort_title))
}

fn airing(
    a_when: Option<DateTime<Utc>>,
    b_when: Option<DateTime<Utc>>,
    options: IndexOptions,
    a: &SeriesResource,
    b: &SeriesResource,
) -> Ordering {
    let primary = match (a_when, b_when) {
        (Some(x), Some(y)) => match options.direction {
            Direction::Ascending => x.cmp(&y),
            Direction::Descending => y.cmp(&x),
        },
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    primary.then_with(|| a.sort_title.cmp(&b.sort_title))
}

fn lower(text: Option<&str>) -> String {
    text.unwrap_or_default().to_lowercase()
}

/// Upstream's `episodeProgress` sort value: percent with files (100 with
/// no episodes), plus a millionth per episode so bigger series go after.
fn episode_progress(series: &SeriesResource) -> f64 {
    let statistics = &series.statistics;
    let count = f64::from(statistics.episode_count);
    let progress = if statistics.episode_count == 0 {
        100.0
    } else {
        f64::from(statistics.episode_file_count) / count * 100.0
    };
    progress + count / 1_000_000.0
}

/// The rating's value; 0 without one.
fn rating(series: &SeriesResource) -> f64 {
    series
        .ratings
        .as_ref()
        .and_then(|ratings| ratings["value"].as_f64())
        .unwrap_or(0.0)
}

fn average_size(series: &SeriesResource) -> i64 {
    let files = i64::from(series.statistics.episode_file_count);
    if files > 0 {
        series.statistics.size_on_disk / files
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_read_and_write_back() {
        let options = from_cookie("view=table&cols=year,network,nonsense").resolve();
        assert!(
            options.columns.shows(Column::Year) && options.columns.shows(Column::Network),
            "the known columns in the cookie are shown"
        );
        assert!(
            !options.columns.shows(Column::SizeOnDisk),
            "a column the cookie doesn't name is hidden"
        );
        assert_eq!(
            options.to_string(),
            "view=table&filter=all&sort=sortTitle&dir=asc&cols=network,year",
            "upstream's order"
        );
        let shown: Vec<_> = IndexOptions::default().columns.visible().collect();
        assert_eq!(shown.len(), 6);
        assert!(
            !IndexOptions::default().to_string().contains("cols"),
            "the default leaves them out"
        );
        let none = from_cookie("cols=").resolve();
        assert_eq!(none.columns.visible().count(), 0);
    }

    #[test]
    fn options_read_and_write_back() {
        let raw = from_cookie("view=posters&filter=missing&sort=added&dir=desc");
        let options = raw.resolve();
        assert_eq!(options.view, View::Posters);
        assert_eq!(options.filter, Filter::Missing);
        assert_eq!(options.sort, SortKey::Added);
        assert_eq!(options.direction, Direction::Descending);
        assert_eq!(
            options.to_string(),
            "view=posters&filter=missing&sort=added&dir=desc"
        );
        assert_eq!(
            from_cookie("view=cards&sort=nope").resolve(),
            IndexOptions::default(),
            "unknown values fall back"
        );
    }

    #[test]
    fn sorting_the_same_key_again_turns_it_around() {
        let options = IndexOptions::default();
        assert!(
            options.with_sort(SortKey::SortTitle).ends_with("dir=desc"),
            "sorting the current key again turns it to descending"
        );
        assert!(
            options
                .with_sort(SortKey::Added)
                .ends_with("sort=added&dir=asc"),
            "sorting by another key starts ascending"
        );
    }
}

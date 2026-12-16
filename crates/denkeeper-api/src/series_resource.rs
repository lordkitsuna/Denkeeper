//! [`SeriesResource`] and its parts: `/api/v5/series`.

use chrono::{DateTime, NaiveDate, Utc};
use denkeeper_db::library::{
    SeasonStatistics, SeasonTypeView, SeasonView, SeriesMetadata, SeriesStatus, SeriesType,
    SeriesView,
};
use serde::Serialize;
use serde_json::Value;

/// Sonarr's `SeriesResource` (v5). `None` fields are left out, as upstream's
/// serializer drops nulls; ids a series doesn't have are 0, as upstream's ints.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesResource {
    pub id: i32,
    pub title: String,
    pub alternate_titles: Vec<Value>,
    pub sort_title: String,
    pub status: &'static str,
    pub ended: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_airing: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_airing: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air_time: Option<String>,
    /// `MediaCover` objects (`coverType`, `remoteUrl`).
    pub images: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_poster: Option<String>,
    /// The display ordering's kind (D14).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub season_type: Option<String>,
    pub seasons: Vec<SeasonResource>,
    pub season_types: Vec<SeasonTypeResource>,
    pub translations: Vec<Value>,
    pub year: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Where the series is being moved to (`moveFiles`), until the move ends.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_path: Option<String>,
    pub quality_profile_id: i32,
    pub season_folder: bool,
    pub monitored: bool,
    pub monitor_new_items: String,
    pub use_scene_numbering: bool,
    /// Minutes.
    pub runtime: i32,
    pub tvdb_id: i32,
    pub tv_rage_id: i32,
    pub tv_maze_id: i32,
    pub tmdb_id: i32,
    pub mal_ids: Vec<i32>,
    pub ani_list_ids: Vec<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_aired: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_aired: Option<DateTime<Utc>>,
    pub series_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
    pub clean_title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imdb_id: Option<String>,
    pub title_slug: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_folder_path: Option<String>,
    /// The series folder's name, the last part of `path`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub folders: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub certification: Option<String>,
    pub genres: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_country: Option<String>,
    pub tags: Vec<i32>,
    pub added: DateTime<Utc>,
    /// `{votes, value}`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratings: Option<Value>,
    pub statistics: SeriesStatisticsResource,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeasonResource {
    pub season_number: i32,
    pub monitored: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statistics: Option<SeasonStatisticsResource>,
    /// With `includeSubresources=seasonImages`: TMDB's season poster (D90).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images: Option<Value>,
}

/// An ordering of the series; `type` is its kind (`official`, `dvd`, ...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeasonTypeResource {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub season_numbers: Vec<i32>,
    pub episode_count: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeasonStatisticsResource {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_airing: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_airing: Option<DateTime<Utc>>,
    pub episode_file_count: i32,
    pub episode_count: i32,
    pub total_episode_count: i32,
    pub monitored_episode_count: i32,
    /// Bytes.
    pub size_on_disk: i64,
    pub release_groups: Vec<String>,
    pub release_types: Vec<Value>,
    pub episode_file_qualities: Vec<Value>,
    /// Episodes with a file per countable episode, × 100; 0 when none count.
    pub percent_of_episodes: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesStatisticsResource {
    /// Seasons other than specials.
    pub season_count: i32,
    pub episode_file_count: i32,
    pub episode_count: i32,
    pub total_episode_count: i32,
    pub monitored_episode_count: i32,
    pub size_on_disk: i64,
    pub release_groups: Vec<String>,
    pub release_types: Vec<Value>,
    pub episode_file_qualities: Vec<Value>,
    pub percent_of_episodes: f64,
}

/// A date as upstream sends its `DateTime`s for dates: midnight UTC.
#[must_use]
pub fn at_midnight(date: NaiveDate) -> DateTime<Utc> {
    date.and_time(chrono::NaiveTime::MIN).and_utc()
}

fn percent(with_file: i64, countable: i64) -> f64 {
    if countable == 0 {
        return 0.0;
    }
    // Counts are far below 2^52, so the conversion is exact.
    #[allow(clippy::cast_precision_loss, reason = "episode counts are small")]
    let ratio = with_file as f64 / countable as f64;
    ratio * 100.0
}

fn count(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// A provider id stored as text, as v5's integer (0 when absent or not a number).
fn numeric_id(id: Option<&str>) -> i32 {
    id.and_then(|text| text.parse::<i32>().ok()).unwrap_or(0)
}

#[must_use]
pub fn series_status(status: SeriesStatus) -> &'static str {
    match status {
        SeriesStatus::Continuing => "continuing",
        SeriesStatus::Ended => "ended",
        SeriesStatus::Upcoming => "upcoming",
        SeriesStatus::Deleted => "deleted",
    }
}

#[must_use]
pub fn series_type(series_type: SeriesType) -> &'static str {
    match series_type {
        SeriesType::Standard => "standard",
        SeriesType::Daily => "daily",
        SeriesType::Anime => "anime",
    }
}

impl SeasonStatisticsResource {
    /// Statistics for a season; all zero when it has no numbered episodes.
    #[must_use]
    pub fn from_statistics(statistics: Option<&SeasonStatistics>) -> Self {
        let Some(statistics) = statistics else {
            return Self::zero();
        };
        Self {
            next_airing: statistics.next_airing.map(at_midnight),
            previous_airing: statistics.previous_airing.map(at_midnight),
            episode_file_count: count(statistics.episode_file_count),
            episode_count: count(statistics.episode_count),
            total_episode_count: count(statistics.total_episode_count),
            monitored_episode_count: count(statistics.monitored_episode_count),
            size_on_disk: statistics.size_on_disk,
            release_groups: statistics.release_groups.clone(),
            release_types: Vec::new(),
            episode_file_qualities: Vec::new(),
            percent_of_episodes: percent(statistics.episode_file_count, statistics.episode_count),
        }
    }

    fn zero() -> Self {
        Self {
            next_airing: None,
            previous_airing: None,
            episode_file_count: 0,
            episode_count: 0,
            total_episode_count: 0,
            monitored_episode_count: 0,
            size_on_disk: 0,
            release_groups: Vec::new(),
            release_types: Vec::new(),
            episode_file_qualities: Vec::new(),
            percent_of_episodes: 0.0,
        }
    }
}

impl SeriesStatisticsResource {
    /// Sums over seasons, as upstream's `SeriesStatistics`.
    #[must_use]
    pub fn from_seasons(seasons: &[SeasonResource], statistics: &[&SeasonStatistics]) -> Self {
        let mut total = Self {
            season_count: count(
                seasons
                    .iter()
                    .filter(|season| season.season_number > 0)
                    .count() as i64,
            ),
            episode_file_count: 0,
            episode_count: 0,
            total_episode_count: 0,
            monitored_episode_count: 0,
            size_on_disk: 0,
            release_groups: Vec::new(),
            release_types: Vec::new(),
            episode_file_qualities: Vec::new(),
            percent_of_episodes: 0.0,
        };
        let (mut with_file, mut countable) = (0, 0);
        for season in statistics {
            with_file += season.episode_file_count;
            countable += season.episode_count;
            total.total_episode_count += count(season.total_episode_count);
            total.monitored_episode_count += count(season.monitored_episode_count);
            total.size_on_disk += season.size_on_disk;
            for group in &season.release_groups {
                if !total.release_groups.contains(group) {
                    total.release_groups.push(group.clone());
                }
            }
        }
        total.release_groups.sort();
        total.episode_file_count = count(with_file);
        total.episode_count = count(countable);
        total.percent_of_episodes = percent(with_file, countable);
        total
    }

    /// For series not in the library (lookup results).
    #[must_use]
    pub fn zero() -> Self {
        Self::from_seasons(&[], &[])
    }
}

impl SeriesResource {
    /// The resource for a library series. `seasons`, `statistics` and
    /// `season_types` may hold rows of other series; only this one's are used.
    #[must_use]
    pub fn from_views(
        view: &SeriesView,
        seasons: &[SeasonView],
        statistics: &[SeasonStatistics],
        season_types: &[SeasonTypeView],
    ) -> Self {
        let own_statistics: Vec<&SeasonStatistics> = statistics
            .iter()
            .filter(|row| row.series_id == view.id)
            .collect();
        let mut season_resources = Vec::new();
        for season in seasons.iter().filter(|season| season.series_id == view.id) {
            let stats = own_statistics
                .iter()
                .find(|row| row.season_number == season.season_number)
                .copied();
            season_resources.push(SeasonResource {
                season_number: season.season_number,
                monitored: season.monitored,
                title: season.title.clone(),
                statistics: Some(SeasonStatisticsResource::from_statistics(stats)),
                images: None,
            });
        }
        let mut type_resources = Vec::new();
        for season_type in season_types.iter().filter(|row| row.series_id == view.id) {
            type_resources.push(SeasonTypeResource {
                name: season_type.name.clone(),
                kind: season_type.kind.clone(),
                season_numbers: season_type.season_numbers.clone(),
                episode_count: count(season_type.episode_count),
            });
        }
        let next_airing = own_statistics
            .iter()
            .filter_map(|row| row.next_airing)
            .min();
        let previous_airing = own_statistics
            .iter()
            .filter_map(|row| row.previous_airing)
            .max();
        let statistics_last_aired = own_statistics.iter().filter_map(|row| row.last_aired).max();
        let series_statistics =
            SeriesStatisticsResource::from_seasons(&season_resources, &own_statistics);
        let status = series_status(view.status);
        let folder = view
            .path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        Self {
            id: view.id,
            title: view.title.clone(),
            alternate_titles: view
                .alternate_titles
                .as_array()
                .cloned()
                .unwrap_or_default(),
            sort_title: view.sort_title.clone(),
            status,
            ended: view.status == SeriesStatus::Ended,
            overview: view.overview.clone(),
            next_airing: next_airing.map(at_midnight),
            previous_airing: previous_airing.map(at_midnight),
            network: view.network.clone(),
            air_time: view.air_time.clone(),
            images: view.images.clone(),
            remote_poster: poster_url(&view.images),
            season_type: view.season_type.clone(),
            seasons: season_resources,
            season_types: type_resources,
            translations: Vec::new(),
            year: view.year.unwrap_or(0),
            path: Some(view.path.clone()),
            pending_path: view.pending_path.clone(),
            quality_profile_id: view.quality_profile_id,
            season_folder: view.season_folder,
            monitored: view.monitored,
            monitor_new_items: view.monitor_new_items.clone(),
            use_scene_numbering: view.use_scene_numbering,
            runtime: view.runtime.unwrap_or(0),
            tvdb_id: numeric_id(view.tvdb_id.as_deref()),
            tv_rage_id: numeric_id(view.tvrage_id.as_deref()),
            tv_maze_id: numeric_id(view.tvmaze_id.as_deref()),
            tmdb_id: numeric_id(view.tmdb_id.as_deref()),
            mal_ids: view
                .mal_ids
                .iter()
                .filter_map(|id| id.parse::<i32>().ok())
                .collect(),
            ani_list_ids: view
                .anilist_ids
                .iter()
                .filter_map(|id| id.parse::<i32>().ok())
                .collect(),
            first_aired: view.first_aired.map(at_midnight),
            // Upstream fills a missing last-aired date from the episodes.
            last_aired: view.last_aired.or(statistics_last_aired).map(at_midnight),
            series_type: series_type(view.series_type),
            original_title: view.original_title.clone(),
            clean_title: view.clean_title.clone(),
            imdb_id: view.imdb_id.clone(),
            title_slug: view.title_slug.clone(),
            root_folder_path: Some(view.root_folder_path()).filter(|path| !path.is_empty()),
            folder,
            folders: Vec::new(),
            certification: view.certification.clone(),
            genres: view.genres.clone(),
            original_country: view.original_country.clone(),
            tags: view.tags.clone(),
            added: view.added,
            ratings: view.ratings.clone(),
            statistics: series_statistics,
        }
    }
}

impl SeriesResource {
    /// A lookup result not in the library: id 0, no path, `added` at
    /// upstream's `DateTime.MinValue`. A missing status shows as continuing,
    /// upstream's default.
    #[must_use]
    pub fn from_candidate(tmdb_id: i64, title_slug: &str, metadata: &SeriesMetadata) -> Self {
        Self {
            id: 0,
            title: metadata.title.clone(),
            alternate_titles: Vec::new(),
            sort_title: metadata.sort_title.clone(),
            status: series_status(metadata.status.unwrap_or(SeriesStatus::Continuing)),
            ended: metadata.status == Some(SeriesStatus::Ended),
            overview: metadata.overview.clone(),
            next_airing: None,
            previous_airing: None,
            network: metadata.network.clone(),
            air_time: None,
            images: metadata.images.clone(),
            remote_poster: poster_url(&metadata.images),
            season_type: None,
            seasons: Vec::new(),
            season_types: Vec::new(),
            translations: Vec::new(),
            year: metadata.year.unwrap_or(0),
            path: None,
            pending_path: None,
            quality_profile_id: 0,
            season_folder: true,
            monitored: true,
            monitor_new_items: "all".to_owned(),
            use_scene_numbering: false,
            runtime: metadata.runtime.unwrap_or(0),
            tvdb_id: 0,
            tv_rage_id: 0,
            tv_maze_id: 0,
            tmdb_id: i32::try_from(tmdb_id).unwrap_or(0),
            mal_ids: Vec::new(),
            ani_list_ids: Vec::new(),
            first_aired: metadata.first_aired.map(at_midnight),
            last_aired: metadata.last_aired.map(at_midnight),
            series_type: series_type(SeriesType::Standard),
            original_title: metadata.original_title.clone(),
            clean_title: metadata.clean_title.clone(),
            imdb_id: None,
            title_slug: title_slug.to_owned(),
            root_folder_path: None,
            folder: None,
            folders: Vec::new(),
            certification: None,
            genres: metadata.genres.clone(),
            original_country: metadata.original_country.clone(),
            tags: Vec::new(),
            added: NaiveDate::from_ymd_opt(1, 1, 1).map_or(DateTime::UNIX_EPOCH, at_midnight),
            ratings: metadata.ratings.clone(),
            statistics: SeriesStatisticsResource::zero(),
        }
    }
}

/// The poster's `remoteUrl` among `MediaCover` objects.
#[must_use]
pub fn poster_url(images: &Value) -> Option<String> {
    images.as_array()?.iter().find_map(|image| {
        if image.get("coverType")?.as_str()? == "poster" {
            image.get("remoteUrl")?.as_str().map(str::to_owned)
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stats(
        season: i32,
        files: i64,
        countable: i64,
        size: i64,
        groups: &[&str],
    ) -> SeasonStatistics {
        SeasonStatistics {
            series_id: 1,
            season_number: season,
            total_episode_count: countable + 1,
            episode_count: countable,
            episode_file_count: files,
            monitored_episode_count: countable,
            size_on_disk: size,
            next_airing: None,
            previous_airing: None,
            last_aired: NaiveDate::from_ymd_opt(2020, 1, season as u32),
            release_groups: groups.iter().map(|group| (*group).to_owned()).collect(),
        }
    }

    #[test]
    fn series_statistics_sum_seasons_and_skip_specials_in_the_season_count() {
        let seasons = vec![
            SeasonResource {
                season_number: 0,
                monitored: false,
                title: None,
                statistics: None,
                images: None,
            },
            SeasonResource {
                season_number: 1,
                monitored: true,
                title: None,
                statistics: None,
                images: None,
            },
            SeasonResource {
                season_number: 2,
                monitored: true,
                title: None,
                statistics: None,
                images: None,
            },
        ];
        let one = stats(1, 2, 4, 100, &["GRP", "ABC"]);
        let two = stats(2, 1, 4, 50, &["GRP"]);
        let total = SeriesStatisticsResource::from_seasons(&seasons, &[&one, &two]);
        assert_eq!(total.season_count, 2);
        assert_eq!((total.episode_file_count, total.episode_count), (3, 8));
        assert_eq!(total.size_on_disk, 150);
        assert_eq!(
            total.release_groups,
            vec!["ABC".to_owned(), "GRP".to_owned()]
        );
        assert!(
            (total.percent_of_episodes - 37.5).abs() < 1e-9,
            "{}",
            total.percent_of_episodes
        );
    }

    #[test]
    fn nothing_countable_is_zero_percent() {
        assert_eq!(
            SeasonStatisticsResource::from_statistics(None).percent_of_episodes,
            0.0
        );
    }

    #[test]
    fn poster_and_numeric_ids() {
        let images = json!([{"coverType": "fanart", "remoteUrl": "f"}, {"coverType": "poster", "remoteUrl": "p"}]);
        assert_eq!(poster_url(&images).as_deref(), Some("p"));
        assert_eq!(numeric_id(Some("70001")), 70001);
        assert_eq!(numeric_id(Some("tt123")), 0);
        assert_eq!(numeric_id(None), 0);
    }
}

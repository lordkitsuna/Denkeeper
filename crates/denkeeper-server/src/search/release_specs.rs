//! The decision engine's specifications that need no quality profile
//! (upstream's `FullSeason`, `NotSample`, `MultiSeason`, `SeasonPackOnly`,
//! `RssSync/MonitoredEpisode` and `RssSync/IndexerTag`; D25), and the
//! release profiles' `ReleaseRestrictions` and `AirDate` (D40).

use chrono::{DateTime, Duration, Utc};
use denkeeper_db::client_settings::IndexerSettings;
use denkeeper_db::library::{EpisodeView, SeriesType};
use denkeeper_profiles::release_profile::{self, ReleaseProfile};

use crate::search::profile_specs::{Failure, size_suffix};

/// Bytes below which a release named "sample" is one (upstream: 70 MB).
const SAMPLE_SIZE: i64 = 70 * 1024 * 1024;

/// Which decision is being made: the specifications differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The user picks from the results (`GET /release`).
    Interactive,
    /// A search command; `monitored_only` rejects unmonitored episodes;
    /// `user_invoked` (a manual command) skips the delay (D38).
    Search {
        monitored_only: bool,
        user_invoked: bool,
    },
    /// The RSS feeds.
    Rss,
}

impl Mode {
    /// Search specifications (wrong episode, wrong season) apply.
    #[must_use]
    pub fn is_search(self) -> bool {
        !matches!(self, Mode::Rss)
    }
}

/// What these specifications read.
pub struct ReleaseFacts<'a> {
    pub mode: Mode,
    pub title: &'a str,
    pub size: i64,
    pub full_season: bool,
    pub multi_season: bool,
    pub series_monitored: bool,
    pub series_type: SeriesType,
    pub series_tags: &'a [i32],
    pub indexer_tags: &'a [i32],
    /// Days; 0 for no limit (the indexer's setting).
    pub season_search_maximum_single_episode_age: i32,
    /// The release's episodes.
    pub episodes: &'a [&'a EpisodeView],
    /// The episodes the search asked for; empty for RSS.
    pub searched: &'a [&'a EpisodeView],
    pub now: DateTime<Utc>,
    pub publish_date: DateTime<Utc>,
    /// The release profiles for the series and the release's indexer.
    pub release_profiles: &'a [&'a ReleaseProfile],
    pub usenet: bool,
    pub indexer_settings: IndexerSettings,
    /// `None` when "Skip Free Space Check When Grabbing" is on or the
    /// space is unknown.
    pub free_space: Option<FreeSpace>,
}

/// The series folder's free space and the minimum to leave, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeSpace {
    pub available: i64,
    pub minimum: i64,
}

/// Every rejection, in upstream's order.
#[must_use]
pub fn release_rejections(facts: &ReleaseFacts<'_>) -> Vec<Failure> {
    [
        full_season(facts),
        release_profile::restriction_rejection(facts.release_profiles, facts.title),
        not_sample(facts),
        multi_season(facts),
        season_pack_only(facts),
        monitored_episode(facts),
        indexer_tag(facts),
        air_date(facts),
        maximum_size(facts),
        retention(facts),
        free_space(facts),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// A pack needs every episode aired, unless every release profile that
/// applies allows it (D40).
fn full_season(facts: &ReleaseFacts<'_>) -> Option<Failure> {
    let soon = facts.now + Duration::hours(24);
    (facts.full_season
        && !release_profile::allows_early_season_pack(facts.release_profiles)
        && facts
            .episodes
            .iter()
            .any(|episode| episode.aired_at().is_none_or(|aired| aired > soon)))
    .then(|| {
        (
            "fullSeasonNotAired",
            "Full season release rejected. All episodes haven't aired yet.".to_owned(),
        )
    })
}

/// Upstream's `AirDateSpecification`: with a profile's air date
/// restriction, every episode must have aired, plus the grace period, by
/// the release's publish date.
fn air_date(facts: &ReleaseFacts<'_>) -> Option<Failure> {
    let grace = release_profile::air_date_grace_hours(facts.release_profiles)?;
    for episode in facts.episodes {
        let Some(aired) = episode.aired_at() else {
            return Some(("beforeAirDate", "No air date available".to_owned()));
        };
        let adjusted = aired + Duration::hours(i64::from(grace));
        if facts.publish_date < adjusted {
            return Some((
                "beforeAirDate",
                format!(
                    "Release date {} is before adjusted air date of {} (Air Date: {}. Grace period {grace} hours)",
                    facts.publish_date, adjusted, aired
                ),
            ));
        }
    }
    None
}

/// Upstream's `FreeSpaceSpecification`: the release must fit, leaving the
/// media management settings' minimum free space.
fn free_space(facts: &ReleaseFacts<'_>) -> Option<Failure> {
    let space = facts.free_space?;
    let remaining = space.available - facts.size;
    if remaining <= 0 {
        return Some((
            "minimumFreeSpace",
            "Importing after download will exceed available disk space".to_owned(),
        ));
    }
    (remaining < space.minimum).then(|| {
        (
            "minimumFreeSpace",
            format!(
                "Not enough free space ({}) to import after download: {}. (Settings: Media Management: Minimum Free Space)",
                size_suffix(space.minimum),
                size_suffix(remaining)
            ),
        )
    })
}

fn not_sample(facts: &ReleaseFacts<'_>) -> Option<Failure> {
    (facts.title.to_lowercase().contains("sample") && facts.size < SAMPLE_SIZE)
        .then(|| ("sample", "Sample".to_owned()))
}

fn multi_season(facts: &ReleaseFacts<'_>) -> Option<Failure> {
    facts.multi_season.then(|| {
        (
            "multiSeason",
            "Multi-season release, not grabbed automatically. Grab it from interactive search to import all seasons".to_owned(),
        )
    })
}

/// A search for several episodes of a season that ended long enough ago
/// takes packs only, when the indexer says so.
fn season_pack_only(facts: &ReleaseFacts<'_>) -> Option<Failure> {
    let days = facts.season_search_maximum_single_episode_age;
    if facts.searched.len() <= 1
        || days <= 0
        || facts.series_type != SeriesType::Standard
        || facts.full_season
    {
        return None;
    }
    let season = facts.episodes.first()?.season_number;
    let last_aired = facts
        .searched
        .iter()
        .filter(|episode| episode.season_number == season)
        .filter_map(|episode| episode.aired_at())
        .max()?;
    (last_aired < facts.now - Duration::days(i64::from(days))).then(|| {
        (
            "notSeasonPack",
            format!(
                "Last episode in this season aired more than {days} days ago, season pack required."
            ),
        )
    })
}

fn monitored_episode(facts: &ReleaseFacts<'_>) -> Option<Failure> {
    let applies = match facts.mode {
        Mode::Rss => true,
        Mode::Search { monitored_only, .. } => monitored_only,
        Mode::Interactive => false,
    };
    if !applies {
        return None;
    }
    if !facts.series_monitored {
        return Some(("seriesNotMonitored", "Series is not monitored".to_owned()));
    }
    let monitored = facts
        .episodes
        .iter()
        .filter(|episode| episode.monitored)
        .count();
    if monitored == facts.episodes.len() {
        return None;
    }
    let message = if facts.episodes.len() == 1 {
        "Episode is not monitored"
    } else {
        "One or more episodes is not monitored"
    };
    Some(("episodeNotMonitored", message.to_owned()))
}

/// RSS only: searches already skip indexers whose tags the series lacks.
fn indexer_tag(facts: &ReleaseFacts<'_>) -> Option<Failure> {
    (facts.mode == Mode::Rss
        && !facts.indexer_tags.is_empty()
        && !facts
            .indexer_tags
            .iter()
            .any(|tag| facts.series_tags.contains(tag)))
    .then(|| {
        (
            "noMatchingTag",
            "Series tags do not match any of the indexer tags".to_owned(),
        )
    })
}

/// Upstream's `MaximumSizeSpecification`: bigger than the indexer
/// settings' maximum (MB); a release of unknown size passes.
fn maximum_size(facts: &ReleaseFacts<'_>) -> Option<Failure> {
    let maximum = i64::from(facts.indexer_settings.maximum_size) * 1024 * 1024;
    (maximum > 0 && facts.size > maximum).then(|| {
        (
            "maximumSizeExceeded",
            format!(
                "{} is too big, maximum size is {} (Settings->Indexers->Maximum Size)",
                size_text(facts.size),
                size_text(maximum)
            ),
        )
    })
}

/// Upstream's `RetentionSpecification`: a usenet release older than the
/// retention (days).
fn retention(facts: &ReleaseFacts<'_>) -> Option<Failure> {
    let retention = facts.indexer_settings.retention;
    let age_days = (facts.now - facts.publish_date).num_days();
    (facts.usenet && retention > 0 && age_days > i64::from(retention))
        .then(|| ("maximumAge", "Older than configured retention".to_owned()))
}

/// Upstream's `MinimumAgeSpecification` (a temporary rejection): a usenet
/// release younger than the minimum age (minutes).
#[must_use]
pub fn minimum_age(facts: &ReleaseFacts<'_>) -> Option<String> {
    let minimum = facts.indexer_settings.minimum_age;
    if !facts.usenet || minimum == 0 {
        return None;
    }
    let age_seconds = (facts.now - facts.publish_date).num_seconds();
    #[expect(
        clippy::cast_precision_loss,
        reason = "minutes for a message, one decimal"
    )]
    let age_minutes = age_seconds as f64 / 60.0;
    (age_minutes < f64::from(minimum)).then(|| {
        format!(
            "Only {:.1} minutes old, minimum age is {minimum} minutes",
            age_minutes
        )
    })
}

/// Upstream's `SizeSuffix` (binary units, one decimal).
fn size_text(bytes: i64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    #[expect(clippy::cast_precision_loss, reason = "a size for a message")]
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(id: i32, monitored: bool, aired_days_ago: Option<i64>) -> EpisodeView {
        EpisodeView {
            id,
            series_id: 1,
            title: None,
            overview: None,
            air_date: None,
            air_date_utc: aired_days_ago.map(|days| Utc::now() - Duration::days(days)),
            runtime: None,
            finale_type: None,
            monitored,
            last_search_time: None,
            season_number: 1,
            episode_number: id,
            absolute_number: None,
            tvdb_id: None,
            tmdb_id: None,
            images: serde_json::Value::Array(Vec::new()),
            ratings: None,
            scene_season_number: None,
            scene_episode_number: None,
            scene_absolute_number: None,
            unverified_scene_numbering: false,
            episode_file_id: None,
        }
    }

    fn facts<'a>(
        mode: Mode,
        episodes: &'a [&'a EpisodeView],
        searched: &'a [&'a EpisodeView],
    ) -> ReleaseFacts<'a> {
        ReleaseFacts {
            mode,
            title: "Show.S01E01.720p.HDTV-GRP",
            size: 1 << 30,
            full_season: false,
            multi_season: false,
            series_monitored: true,
            series_type: SeriesType::Standard,
            series_tags: &[],
            indexer_tags: &[],
            season_search_maximum_single_episode_age: 0,
            episodes,
            searched,
            now: Utc::now(),
            publish_date: Utc::now(),
            release_profiles: &[],
            usenet: false,
            indexer_settings: IndexerSettings::default(),
            free_space: None,
        }
    }

    #[test]
    fn releases_must_leave_the_minimum_free_space() {
        let mut release = facts(Mode::Rss, &[], &[]);
        release.size = 900;
        release.free_space = Some(FreeSpace {
            available: 1000,
            minimum: 50,
        });
        assert!(release_rejections(&release).is_empty());
        release.free_space = Some(FreeSpace {
            available: 1000,
            minimum: 200,
        });
        let failures = release_rejections(&release);
        assert_eq!(failures[0].0, "minimumFreeSpace");
        assert!(
            failures[0].1.starts_with("Not enough free space (200.0 B)"),
            "{}",
            failures[0].1
        );
        release.size = 1000;
        assert_eq!(
            release_rejections(&release)[0].1,
            "Importing after download will exceed available disk space"
        );
    }

    #[test]
    fn indexer_settings_limit_size_retention_and_age() {
        let mut release = facts(Mode::Rss, &[], &[]);
        assert!(reasons(&release).is_empty(), "no limits by default");
        release.indexer_settings.maximum_size = 512;
        assert_eq!(reasons(&release), ["maximumSizeExceeded"]);
        let message = release_rejections(&release)[0].1.clone();
        assert_eq!(
            message,
            "1.0 GB is too big, maximum size is 512.0 MB (Settings->Indexers->Maximum Size)"
        );
        release.indexer_settings = IndexerSettings {
            retention: 30,
            minimum_age: 60,
            ..IndexerSettings::default()
        };
        release.publish_date = release.now - Duration::days(31);
        assert!(reasons(&release).is_empty(), "retention is usenet only");
        release.usenet = true;
        assert_eq!(reasons(&release), ["maximumAge"]);
        assert_eq!(minimum_age(&release), None, "old enough");
        release.publish_date = release.now - Duration::minutes(30);
        assert!(reasons(&release).is_empty());
        assert_eq!(
            minimum_age(&release).as_deref(),
            Some("Only 30.0 minutes old, minimum age is 60 minutes")
        );
    }

    fn reasons(facts: &ReleaseFacts<'_>) -> Vec<&'static str> {
        release_rejections(facts)
            .into_iter()
            .map(|(reason, _)| reason)
            .collect()
    }

    #[test]
    fn monitoring_counts_for_rss_and_monitored_searches() {
        let watched = episode(1, true, Some(3));
        let skipped = episode(2, false, Some(3));
        let one = [&skipped];
        assert_eq!(
            reasons(&facts(Mode::Rss, &one, &[])),
            ["episodeNotMonitored"]
        );
        assert!(reasons(&facts(Mode::Interactive, &one, &[])).is_empty());
        assert!(
            reasons(&facts(
                Mode::Search {
                    monitored_only: false,
                    user_invoked: false,
                },
                &one,
                &[]
            ))
            .is_empty()
        );
        let both = [&watched, &skipped];
        let found = release_rejections(&facts(
            Mode::Search {
                monitored_only: true,
                user_invoked: false,
            },
            &both,
            &[],
        ));
        assert_eq!(found[0].1, "One or more episodes is not monitored");
        let mut unwatched = facts(Mode::Rss, &both, &[]);
        unwatched.series_monitored = false;
        assert_eq!(reasons(&unwatched), ["seriesNotMonitored"]);
    }

    #[test]
    fn packs_samples_and_tags() {
        let aired = episode(1, true, Some(3));
        let coming = episode(2, true, Some(-3));
        let season = [&aired, &coming];
        let mut pack = facts(Mode::Interactive, &season, &[]);
        pack.full_season = true;
        assert_eq!(reasons(&pack), ["fullSeasonNotAired"]);
        let only_aired = [&aired];
        let mut sample = facts(Mode::Rss, &only_aired, &[]);
        sample.title = "Show.S01E01.SAMPLE";
        sample.size = 10;
        assert_eq!(reasons(&sample), ["sample"]);
        sample.size = SAMPLE_SIZE;
        assert!(reasons(&sample).is_empty(), "big enough");
        let mut tagged = facts(Mode::Rss, &only_aired, &[]);
        tagged.indexer_tags = &[4];
        assert_eq!(reasons(&tagged), ["noMatchingTag"]);
        tagged.series_tags = &[4, 5];
        assert!(reasons(&tagged).is_empty());
        tagged.multi_season = true;
        assert_eq!(reasons(&tagged), ["multiSeason"]);
    }

    #[test]
    fn release_profiles_restrict_terms_air_dates_and_packs() {
        let aired = episode(1, true, Some(3));
        let coming = episode(2, true, Some(-3));
        let season = [&aired, &coming];
        let early_packs = ReleaseProfile {
            enabled: true,
            allow_season_pack_without_all_episodes_aired: true,
            ..ReleaseProfile::default()
        };
        let both = [&early_packs];
        let mut pack = facts(Mode::Interactive, &season, &[]);
        pack.full_season = true;
        pack.release_profiles = &both;
        assert!(reasons(&pack).is_empty());

        let only_aired = [&aired];
        let restricted = ReleaseProfile {
            enabled: true,
            required: vec!["720p".to_owned()],
            ignored: vec!["HDTV".to_owned()],
            air_date_restriction: true,
            air_date_grace_period: 24 * 4,
            ..ReleaseProfile::default()
        };
        let profiles = [&restricted];
        let mut release = facts(Mode::Rss, &only_aired, &[]);
        release.release_profiles = &profiles;
        assert_eq!(
            reasons(&release),
            ["mustNotContainPresent", "beforeAirDate"]
        );
        release.title = "Show.S01E01.1080p.WEB-GRP";
        release.publish_date = Utc::now() + Duration::days(2);
        assert_eq!(reasons(&release), ["mustContainMissing"]);
        release.title = "Show.S01E01.720p.WEB-GRP";
        assert!(reasons(&release).is_empty());
    }

    #[test]
    fn old_seasons_want_packs_when_the_indexer_says() {
        let first = episode(1, true, Some(40));
        let second = episode(2, true, Some(30));
        let searched = [&first, &second];
        let release = [&first];
        let mut single = facts(
            Mode::Search {
                monitored_only: true,
                user_invoked: false,
            },
            &release,
            &searched,
        );
        assert!(reasons(&single).is_empty(), "no limit set");
        single.season_search_maximum_single_episode_age = 31;
        assert!(reasons(&single).is_empty(), "the season ended 30 days ago");
        single.season_search_maximum_single_episode_age = 29;
        assert_eq!(reasons(&single), ["notSeasonPack"]);
        single.full_season = true;
        assert!(reasons(&single).is_empty(), "a pack is fine");
    }
}

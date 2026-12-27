//! The decision engine's quality profile specifications (upstream's
//! `QualityAllowedByProfile`, `AcceptableSize`, `AnimeVersionUpgrade`,
//! `UpgradeAllowed`, `UpgradeDisk`, `Queue`, `Repack`, `RssSync/History` and
//! `RssSync/Proper` specifications; D24, D25). Pure functions over what
//! the search loaded.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use denkeeper_db::library::{EpisodeView, SeriesType};
use denkeeper_parser::quality::{Quality, QualityModel, Revision};
use denkeeper_profiles::upgradable::{Scored, is_revision_upgrade};
use denkeeper_profiles::{ProperDownloadTypes, QualityProfile};
use serde_json::Value;

use crate::search::common_specs::{self, Place};

/// Minutes upstream assumes for a new show's first season with no runtime.
const NEW_SHOW_RUNTIME: i32 = 45;

/// A download in the queue, as the queue spec reads it.
#[derive(Debug, Clone)]
pub struct Queued {
    pub episode_ids: Vec<i32>,
    pub quality: QualityModel,
    pub format_score: i32,
    /// Upstream skips these: failed and about to be replaced.
    pub failed_pending: bool,
}

/// What the series brings to every decision of one search.
pub struct SeriesFacts<'a> {
    pub profile: &'a QualityProfile,
    pub series_type: SeriesType,
    /// Minutes; 0 when unknown.
    pub runtime: i32,
    /// Every episode of the series by id.
    pub episodes: &'a HashMap<i32, EpisodeView>,
    /// File quality by episode file id.
    pub file_qualities: &'a HashMap<i32, QualityModel>,
    /// Release group by episode file id, where known.
    pub file_release_groups: &'a HashMap<i32, String>,
    /// Custom format score by episode file id; 0 when absent.
    pub file_scores: &'a HashMap<i32, i32>,
    /// When each episode file was added, by id.
    pub file_dates: &'a HashMap<i32, DateTime<Utc>>,
    pub queued: &'a [Queued],
    /// Each episode's latest history event.
    pub history: &'a HashMap<i32, LatestEvent>,
    pub propers: ProperDownloadTypes,
    /// The media management settings' season pack upgrade rule (D94).
    pub season_pack_upgrade: crate::media_settings::SeasonPackUpgrade,
}

/// An episode's latest history event, as the history spec reads it.
#[derive(Debug, Clone)]
pub struct LatestEvent {
    pub grabbed: bool,
    pub date: DateTime<Utc>,
    pub quality: QualityModel,
    pub format_score: i32,
}

/// The release being judged.
pub struct Subject<'a> {
    pub quality: &'a QualityModel,
    pub full_season: bool,
    pub special: bool,
    /// Bytes; 0 when the indexer didn't say.
    pub size: i64,
    pub publish_date: DateTime<Utc>,
    /// The matched episodes, in release order.
    pub episode_ids: &'a [i32],
    pub release_group: Option<&'a str>,
    /// The custom formats matched, by name, and their score in the profile.
    pub format_names: &'a [String],
    pub format_score: i32,
    /// RSS sync: the history and proper specs apply.
    pub rss: bool,
    pub now: DateTime<Utc>,
}

/// One rejection: API v5's reason and upstream's message.
pub type Failure = (&'static str, String);

/// Every profile specification's rejection, in upstream's order.
#[must_use]
pub fn profile_rejections(facts: &SeriesFacts<'_>, subject: &Subject<'_>) -> Vec<Failure> {
    let episodes: Vec<&EpisodeView> = subject
        .episode_ids
        .iter()
        .filter_map(|id| facts.episodes.get(id))
        .collect();
    let mut failures = Vec::new();
    failures.extend(common_specs::format_minimum(
        "Series",
        subject.format_names,
        subject.format_score,
        facts.profile.min_format_score,
    ));
    failures.extend(common_specs::quality_allowed(
        facts.profile,
        subject.quality,
    ));
    failures.extend(acceptable_size(facts, subject, &episodes));
    failures.extend(anime_version_upgrade(facts, subject, &episodes));
    failures.extend(upgrade_allowed(facts, subject, &episodes));
    failures.extend(upgrade_disk(facts, subject, &episodes));
    failures.extend(queue(facts, subject));
    failures.extend(repack(facts, subject, &episodes));
    if subject.rss {
        failures.extend(history(facts, subject));
        failures.extend(proper(facts, subject, &episodes));
    }
    failures
}

fn scored(quality: &QualityModel, format_score: i32) -> Scored<'_> {
    Scored {
        quality,
        format_score,
    }
}

fn release<'a>(subject: &Subject<'a>) -> Scored<'a> {
    scored(subject.quality, subject.format_score)
}

/// Upstream's `QualityModel.ToString`: `HDTV-720p v2 Real:1`.
#[must_use]
pub fn quality_label(quality: &QualityModel) -> String {
    format!(
        "{} {}",
        quality.quality.name,
        revision_label(&quality.revision)
    )
}

pub fn revision_label(revision: &Revision) -> String {
    if revision.real > 0 {
        format!("v{} Real:{}", revision.version, revision.real)
    } else {
        format!("v{}", revision.version)
    }
}

/// MB to bytes, as upstream's `Megabytes()` on a double.
#[expect(
    clippy::cast_possible_truncation,
    reason = "sizes are at most 1000 MB per minute"
)]
fn megabytes(value: f64) -> i64 {
    (value * 1024.0 * 1024.0) as i64
}

/// Upstream's `SizeSuffix`: `1.5 GB`.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a display figure"
)]
pub fn size_suffix(bytes: i64) -> String {
    const SUFFIXES: [&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    if bytes == 0 {
        return "0 B".to_owned();
    }
    if bytes < 0 {
        return format!("-{}", size_suffix(bytes.saturating_abs()));
    }
    let magnitude = ((bytes as f64).ln() / 1024f64.ln()) as usize;
    let adjusted = bytes as f64 / 1024f64.powi(magnitude as i32);
    format!(
        "{adjusted:.1} {}",
        SUFFIXES[magnitude.min(SUFFIXES.len() - 1)]
    )
}

/// The runtime upstream judges sizes by: each episode's, else the series',
/// which for a new show's first season with none known is 45 minutes.
fn runtime(facts: &SeriesFacts<'_>, subject: &Subject<'_>, episodes: &[&EpisodeView]) -> i32 {
    let mut series_runtime = facts.runtime;
    if series_runtime == 0 {
        let first_season = facts
            .episodes
            .values()
            .filter(|episode| episode.season_number > 0)
            .map(|episode| episode.season_number)
            .min();
        let pilot = first_season.and_then(|season| {
            facts
                .episodes
                .values()
                .filter(|episode| episode.season_number == season)
                .min_by_key(|episode| episode.episode_number)
        });
        if let (Some(pilot), Some(first)) = (pilot, episodes.first())
            && first.season_number == pilot.season_number
        {
            let grace_end = pilot.aired_at().unwrap_or(subject.publish_date) + Duration::hours(24);
            if episodes
                .iter()
                .all(|episode| episode.aired_at().is_none_or(|aired| aired < grace_end))
            {
                series_runtime = NEW_SHOW_RUNTIME;
            }
        }
    }
    episodes
        .iter()
        .map(|episode| {
            episode
                .runtime
                .filter(|minutes| *minutes > 0)
                .unwrap_or(series_runtime)
        })
        .sum()
}

fn acceptable_size(
    facts: &SeriesFacts<'_>,
    subject: &Subject<'_>,
    episodes: &[&EpisodeView],
) -> Option<Failure> {
    if subject.special || subject.size == 0 {
        return None;
    }
    let runtime = runtime(facts, subject, episodes);
    if runtime == 0 {
        return Some((
            "unknownRuntime",
            "Runtime of all episodes is 0, unable to validate size until it is available"
                .to_owned(),
        ));
    }
    let item = facts.profile.sizes_for(subject.quality.quality);
    let runtime_message = || {
        if episodes.len() == 1 {
            format!("{runtime}min")
        } else {
            format!("{} episodes totalling {runtime}min", episodes.len())
        }
    };
    if let Some(min) = item.min_size {
        let minimum = megabytes(min) * i64::from(runtime);
        if subject.size < minimum {
            return Some((
                "belowMinimumSize",
                format!(
                    "{} is smaller than minimum allowed {} (for {})",
                    size_suffix(subject.size),
                    size_suffix(minimum),
                    runtime_message()
                ),
            ));
        }
    }
    if let Some(max) = item.max_size.filter(|max| *max != 0.0) {
        let maximum = megabytes(max) * i64::from(runtime);
        if subject.size > maximum {
            return Some((
                "aboveMaximumSize",
                format!(
                    "{} is larger than maximum allowed {} (for {})",
                    size_suffix(subject.size),
                    size_suffix(maximum),
                    runtime_message()
                ),
            ));
        }
    }
    None
}

/// Upstream's `AnimeVersionUpgradeSpecification`: for an anime series, a
/// new version of a file's quality (v2 over v1) only from the file's
/// release group, compared as written. Propers and repacks set to "do not
/// prefer" skip it.
fn anime_version_upgrade(
    facts: &SeriesFacts<'_>,
    subject: &Subject<'_>,
    episodes: &[&EpisodeView],
) -> Option<Failure> {
    if facts.series_type != SeriesType::Anime {
        return None;
    }
    if facts.propers == ProperDownloadTypes::DoNotPrefer {
        return None;
    }
    let release_group = subject
        .release_group
        .filter(|group| !group.trim().is_empty());
    for episode in episodes {
        let Some(file_id) = episode.episode_file_id else {
            continue;
        };
        let Some(quality) = facts.file_qualities.get(&file_id) else {
            continue;
        };
        if !is_revision_upgrade(quality, subject.quality) {
            continue;
        }
        let Some(file_group) = facts
            .file_release_groups
            .get(&file_id)
            .map(String::as_str)
            .filter(|group| !group.trim().is_empty())
        else {
            return Some((
                "unknownReleaseGroup",
                "Existing release group is unknown".to_owned(),
            ));
        };
        let Some(group) = release_group else {
            return Some(("unknownReleaseGroup", "Release group is unknown".to_owned()));
        };
        if file_group != group {
            return Some((
                "releaseGroupDoesNotMatch",
                format!("{group} does not match existing release group {file_group}"),
            ));
        }
    }
    None
}

/// The episodes' files: quality and custom format score.
fn files<'a>(facts: &'a SeriesFacts<'_>, episodes: &[&EpisodeView]) -> Vec<Scored<'a>> {
    episodes
        .iter()
        .filter_map(|episode| episode.episode_file_id)
        .filter_map(|id| {
            let quality = facts.file_qualities.get(&id)?;
            Some(scored(
                quality,
                facts.file_scores.get(&id).copied().unwrap_or(0),
            ))
        })
        .collect()
}

fn upgrade_allowed(
    facts: &SeriesFacts<'_>,
    subject: &Subject<'_>,
    episodes: &[&EpisodeView],
) -> Option<Failure> {
    files(facts, episodes)
        .into_iter()
        .any(|file| !facts.profile.is_upgrade_allowed(file, release(subject)))
        .then(|| {
            (
                "qualityUpgradesDisabled",
                "Existing file and the Quality profile does not allow upgrades".to_owned(),
            )
        })
}

fn upgrade_disk(
    facts: &SeriesFacts<'_>,
    subject: &Subject<'_>,
    episodes: &[&EpisodeView],
) -> Option<Failure> {
    let profile = facts.profile;
    if subject.full_season {
        let total = episodes.len();
        if total == 0 {
            return None;
        }
        let existing = files(facts, episodes);
        if existing.is_empty() {
            return None;
        }
        let missing = episodes
            .iter()
            .filter(|episode| episode.episode_file_id.is_none())
            .count();
        let upgradable = existing
            .iter()
            .filter(|file| {
                profile.cutoff_not_met(**file, Some(subject.quality))
                    && profile
                        .is_upgradable(**file, release(subject), facts.propers)
                        .is_ok()
            })
            .count();
        let upgraded = missing + upgradable;
        let rule = facts.season_pack_upgrade;
        if rule.allows(upgraded, total) {
            return None;
        }
        #[expect(clippy::cast_precision_loss, reason = "episode counts")]
        let percentage = upgraded as f64 / total as f64 * 100.0;
        return Some((
            "diskNotUpgrade",
            format!(
                "Season pack does not meet the upgrade criteria. Upgradable: {upgraded}/{total} ({}%), Mode: {}, Threshold: {}%",
                trim_percentage(percentage),
                rule.mode,
                trim_percentage(rule.threshold)
            ),
        ));
    }
    for file in files(facts, episodes) {
        if !profile.cutoff_not_met(file, Some(subject.quality)) {
            return Some((
                "diskCutoffMet",
                format!(
                    "Existing file meets cutoff: {}",
                    profile.effective_cutoff_label()
                ),
            ));
        }
        if let Err(rejection) = profile.is_upgradable(file, release(subject), facts.propers) {
            return Some(common_specs::upgrade_failure(
                Place::Disk,
                profile,
                file,
                rejection,
            ));
        }
    }
    None
}

/// C#'s `{0:0.##}`.
fn trim_percentage(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Upstream's `QueueSpecification`, except that the release is rejected
/// only when every one of its episodes is in a queued download it
/// doesn't beat: one that brings an episode nothing in the queue covers
/// at equal or better preference goes ahead, and the queued downloads
/// keep downloading (D195). The failure is the first such download's.
fn queue(facts: &SeriesFacts<'_>, subject: &Subject<'_>) -> Option<Failure> {
    let mut first: Option<Failure> = None;
    let mut covered: HashSet<i32> = HashSet::new();
    for queued in facts.queued {
        if queued.failed_pending
            || !queued
                .episode_ids
                .iter()
                .any(|id| subject.episode_ids.contains(id))
        {
            continue;
        }
        let Some(failure) = queued_failure(facts, subject, queued) else {
            continue;
        };
        covered.extend(queued.episode_ids.iter().copied());
        if first.is_none() {
            first = Some(failure);
        }
    }
    let all_covered = subject.episode_ids.iter().all(|id| covered.contains(id));
    first.filter(|_| all_covered)
}

/// Why `queued` rejects the release, as upstream's `QueueSpecification`
/// tells it for one download in the queue.
fn queued_failure(
    facts: &SeriesFacts<'_>,
    subject: &Subject<'_>,
    queued: &Queued,
) -> Option<Failure> {
    let profile = facts.profile;
    let label = quality_label(&queued.quality);
    let held = scored(&queued.quality, queued.format_score);
    if !profile.cutoff_not_met(held, Some(subject.quality)) {
        return Some((
            "queueCutoffMet",
            format!("Release in queue already meets cutoff: {label}"),
        ));
    }
    if let Err(rejection) = profile.is_upgradable(held, release(subject), facts.propers) {
        return Some(common_specs::upgrade_failure(
            Place::Queue,
            profile,
            held,
            rejection,
        ));
    }
    if is_revision_upgrade(&queued.quality, subject.quality)
        && facts.propers == ProperDownloadTypes::DoNotUpgrade
    {
        return Some((
            "queuePropersDisabled",
            "Proper downloading is disabled".to_owned(),
        ));
    }
    None
}

/// Upstream's `RepackSpecification`: a repack replaces a file only from
/// the file's release group.
fn repack(
    facts: &SeriesFacts<'_>,
    subject: &Subject<'_>,
    episodes: &[&EpisodeView],
) -> Option<Failure> {
    if !subject.quality.revision.is_repack || facts.propers == ProperDownloadTypes::DoNotPrefer {
        return None;
    }
    episodes
        .iter()
        .filter_map(|episode| episode.episode_file_id)
        .find_map(|file_id| {
            common_specs::repack_against(
                facts.file_qualities.get(&file_id)?,
                facts.file_release_groups.get(&file_id).map(String::as_str),
                subject.quality,
                subject.release_group,
                facts.propers,
            )
        })
}

/// Upstream's `HistorySpecification` (RSS only): a grab in the last 12
/// hours stands for the download it started. Completed download handling
/// is always on, so older grabs don't count.
fn history(facts: &SeriesFacts<'_>, subject: &Subject<'_>) -> Option<Failure> {
    let profile = facts.profile;
    for episode_id in subject.episode_ids {
        let Some(event) = facts.history.get(episode_id).filter(|event| event.grabbed) else {
            continue;
        };
        if event.date <= subject.now - Duration::hours(12) {
            continue;
        }
        let label = quality_label(&event.quality);
        let held = scored(&event.quality, event.format_score);
        if !profile.cutoff_not_met(held, Some(subject.quality)) {
            return Some((
                "historyRecentCutoffMet",
                format!("Recent grab event in history already meets cutoff: {label}"),
            ));
        }
        if let Err(rejection) = profile.is_upgradable(held, release(subject), facts.propers) {
            return Some(common_specs::upgrade_failure(
                Place::History,
                profile,
                held,
                rejection,
            ));
        }
    }
    None
}

/// Upstream's `RssSync/ProperSpecification` (RSS only): a proper of a
/// file's quality only when propers are upgraded and the file was added
/// in the last week. Searches don't check it.
fn proper(
    facts: &SeriesFacts<'_>,
    subject: &Subject<'_>,
    episodes: &[&EpisodeView],
) -> Option<Failure> {
    if facts.propers == ProperDownloadTypes::DoNotPrefer {
        return None;
    }
    episodes
        .iter()
        .filter_map(|episode| episode.episode_file_id)
        .find_map(|file_id| {
            common_specs::proper_against(
                facts.file_qualities.get(&file_id)?,
                *facts.file_dates.get(&file_id)?,
                subject.quality,
                facts.propers,
                subject.now,
            )
        })
}

/// A file's quality from `episode_files.quality` (upstream's `QualityModel`
/// JSON: the quality as an object with `id` or as its id, and the revision).
/// `None` when it can't be read.
#[must_use]
pub fn file_quality(value: &Value) -> Option<QualityModel> {
    let quality = &value["quality"];
    let id = quality["id"].as_i64().or_else(|| quality.as_i64())?;
    let quality = Quality::by_id(i32::try_from(id).ok()?)?;
    let revision = &value["revision"];
    let number = |name: &str, default: i32| {
        revision[name]
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .unwrap_or(default)
    };
    Some(QualityModel {
        revision: Revision {
            version: number("version", 1),
            real: number("real", 0),
            is_repack: revision["isRepack"].as_bool().unwrap_or(false),
        },
        ..QualityModel::new(quality)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_profiles::quality_profile::default_profile;

    fn episode(id: i32, number: i32, runtime: Option<i32>, file: Option<i32>) -> EpisodeView {
        EpisodeView {
            id,
            series_id: 1,
            title: None,
            overview: None,
            air_date: None,
            air_date_utc: None,
            runtime,
            finale_type: None,
            monitored: true,
            last_search_time: None,
            season_number: 1,
            episode_number: number,
            absolute_number: None,
            tvdb_id: None,
            tmdb_id: None,
            images: serde_json::Value::Array(Vec::new()),
            ratings: None,
            scene_season_number: None,
            scene_episode_number: None,
            scene_absolute_number: None,
            unverified_scene_numbering: false,
            episode_file_id: file,
        }
    }

    fn model(quality: Quality, version: i32) -> QualityModel {
        QualityModel {
            revision: Revision {
                version,
                ..Revision::default()
            },
            ..QualityModel::new(quality)
        }
    }

    struct World {
        profile: QualityProfile,
        episodes: HashMap<i32, EpisodeView>,
        files: HashMap<i32, QualityModel>,
        groups: HashMap<i32, String>,
        dates: HashMap<i32, DateTime<Utc>>,
        queued: Vec<Queued>,
        history: HashMap<i32, LatestEvent>,
        season_pack: crate::media_settings::SeasonPackUpgrade,
        propers: ProperDownloadTypes,
        series_type: SeriesType,
    }

    impl World {
        fn new() -> Self {
            let profile = QualityProfile {
                upgrade_allowed: true,
                ..default_profile(
                    "HD",
                    Some(Quality::BLURAY_720P),
                    &[
                        Quality::HDTV_720P,
                        Quality::WEBDL_720P,
                        Quality::BLURAY_720P,
                    ],
                )
            };
            let episodes = [
                episode(1, 1, Some(60), None),
                episode(2, 2, Some(60), Some(10)),
                episode(3, 3, None, Some(11)),
            ];
            Self {
                profile,
                episodes: episodes
                    .into_iter()
                    .map(|episode| (episode.id, episode))
                    .collect(),
                files: HashMap::from([
                    (10, model(Quality::HDTV_720P, 1)),
                    (11, model(Quality::BLURAY_720P, 1)),
                ]),
                groups: HashMap::from([(10, "GRP".to_owned())]),
                dates: HashMap::from([(10, Utc::now()), (11, Utc::now())]),
                queued: Vec::new(),
                history: HashMap::new(),
                season_pack: crate::media_settings::SeasonPackUpgrade {
                    mode: "All",
                    threshold: 100.0,
                },
                propers: ProperDownloadTypes::PreferAndUpgrade,
                series_type: SeriesType::Standard,
            }
        }

        fn judge(
            &self,
            quality: Quality,
            size_mb: i64,
            episode_ids: &[i32],
            full_season: bool,
        ) -> Vec<&'static str> {
            self.judge_model(
                &model(quality, 1),
                size_mb,
                episode_ids,
                full_season,
                None,
                false,
            )
        }

        fn judge_model(
            &self,
            quality: &QualityModel,
            size_mb: i64,
            episode_ids: &[i32],
            full_season: bool,
            release_group: Option<&str>,
            rss: bool,
        ) -> Vec<&'static str> {
            let failures = self.failures_model(
                quality,
                size_mb,
                episode_ids,
                full_season,
                release_group,
                rss,
            );
            failures.into_iter().map(|(reason, _)| reason).collect()
        }

        fn failures_model(
            &self,
            quality: &QualityModel,
            size_mb: i64,
            episode_ids: &[i32],
            full_season: bool,
            release_group: Option<&str>,
            rss: bool,
        ) -> Vec<Failure> {
            let facts = SeriesFacts {
                profile: &self.profile,
                series_type: self.series_type,
                runtime: 30,
                episodes: &self.episodes,
                file_qualities: &self.files,
                file_release_groups: &self.groups,
                file_scores: &HashMap::new(),
                file_dates: &self.dates,
                queued: &self.queued,
                history: &self.history,
                propers: self.propers,
                season_pack_upgrade: self.season_pack,
            };
            let subject = Subject {
                quality,
                full_season,
                special: false,
                size: size_mb * 1024 * 1024,
                publish_date: Utc::now(),
                episode_ids,
                release_group,
                format_names: &[],
                format_score: 0,
                rss,
                now: Utc::now(),
            };
            profile_rejections(&facts, &subject)
        }
    }

    #[test]
    fn repacks_come_from_the_files_group() {
        let world = World::new();
        let repack = QualityModel {
            revision: Revision {
                version: 2,
                real: 0,
                is_repack: true,
            },
            ..QualityModel::new(Quality::HDTV_720P)
        };
        assert!(
            world
                .judge_model(&repack, 1000, &[2], false, Some("grp"), false)
                .is_empty(),
            "same group"
        );
        assert_eq!(
            world.judge_model(&repack, 1000, &[2], false, Some("OTHER"), false),
            ["repackReleaseGroupDoesNotMatch"]
        );
        assert_eq!(
            world.judge_model(&repack, 1000, &[2], false, None, false),
            ["repackUnknownReleaseGroup"]
        );
    }

    #[test]
    fn rss_respects_a_recent_grab() {
        let mut world = World::new();
        world.history.insert(
            1,
            LatestEvent {
                grabbed: true,
                date: Utc::now() - chrono::Duration::hours(1),
                quality: model(Quality::BLURAY_720P, 1),
                format_score: 0,
            },
        );
        let bluray = model(Quality::BLURAY_720P, 1);
        assert_eq!(
            world.judge_model(&bluray, 1000, &[1], false, None, true),
            ["historyRecentCutoffMet"]
        );
        assert!(
            world
                .judge_model(&bluray, 1000, &[1], false, None, false)
                .is_empty(),
            "searches ignore history"
        );
        world.history.get_mut(&1).expect("event").date = Utc::now() - chrono::Duration::hours(13);
        assert!(
            world
                .judge_model(&bluray, 1000, &[1], false, None, true)
                .is_empty(),
            "old grab"
        );
    }

    #[test]
    fn anime_versions_come_from_the_files_group() {
        // Upstream's AnimeVersionUpgradeSpecificationFixture.
        let mut world = World::new();
        world.series_type = SeriesType::Anime;
        let v2 = model(Quality::HDTV_720P, 2);
        assert!(
            world
                .judge_model(&v2, 1000, &[2], false, Some("GRP"), false)
                .is_empty(),
            "same group"
        );
        assert_eq!(
            world.failures_model(&v2, 1000, &[2], false, Some("DRONE"), false),
            [(
                "releaseGroupDoesNotMatch",
                "DRONE does not match existing release group GRP".to_owned()
            )]
        );
        assert_eq!(
            world.judge_model(&v2, 1000, &[2], false, Some("grp"), false),
            ["releaseGroupDoesNotMatch"],
            "compared as written"
        );
        assert_eq!(
            world.failures_model(&v2, 1000, &[2], false, None, false),
            [("unknownReleaseGroup", "Release group is unknown".to_owned())]
        );
        assert!(
            world
                .judge_model(&v2, 1000, &[1], false, Some("DRONE"), false)
                .is_empty(),
            "no existing file"
        );
        let better = model(Quality::BLURAY_720P, 2);
        assert!(
            world
                .judge_model(&better, 1000, &[2], false, Some("DRONE"), false)
                .is_empty(),
            "not a version upgrade of the file"
        );
        world.propers = ProperDownloadTypes::DoNotPrefer;
        let reasons = world.judge_model(&v2, 1000, &[2], false, Some("DRONE"), false);
        assert!(
            !reasons.contains(&"releaseGroupDoesNotMatch"),
            "repacks not preferred: no check, got {reasons:?}"
        );
        world.propers = ProperDownloadTypes::PreferAndUpgrade;
        world.groups.clear();
        assert_eq!(
            world.failures_model(&v2, 1000, &[2], false, Some("DRONE"), false),
            [(
                "unknownReleaseGroup",
                "Existing release group is unknown".to_owned()
            )]
        );
        world.series_type = SeriesType::Standard;
        assert!(
            world
                .judge_model(&v2, 1000, &[2], false, Some("DRONE"), false)
                .is_empty(),
            "not anime"
        );
    }

    #[test]
    fn rss_takes_propers_only_for_recent_files() {
        // Upstream's RssSync/ProperSpecificationFixture.
        let mut world = World::new();
        let proper = model(Quality::HDTV_720P, 2);
        assert!(
            world
                .judge_model(&proper, 1000, &[2], false, None, true)
                .is_empty(),
            "the file was added today"
        );
        world
            .dates
            .insert(10, Utc::now() - chrono::Duration::days(30));
        assert_eq!(
            world.judge_model(&proper, 1000, &[2], false, None, true),
            ["properForOldFile"]
        );
        assert_eq!(
            world.judge_model(&proper, 2000, &[1, 2], false, None, true),
            ["properForOldFile"],
            "one old file among the episodes is enough"
        );
        assert!(
            world
                .judge_model(&proper, 1000, &[2], false, None, false)
                .is_empty(),
            "searches don't check"
        );
        let better = model(Quality::BLURAY_720P, 2);
        assert!(
            world
                .judge_model(&better, 1000, &[2], false, None, true)
                .is_empty(),
            "a proper of a better quality is an upgrade"
        );
        world.propers = ProperDownloadTypes::DoNotPrefer;
        let reasons = world.judge_model(&proper, 1000, &[2], false, None, true);
        assert!(
            !reasons.contains(&"properForOldFile"),
            "propers not preferred: no check, got {reasons:?}"
        );
        world.propers = ProperDownloadTypes::DoNotUpgrade;
        world.dates.insert(10, Utc::now());
        assert_eq!(
            world.judge_model(&proper, 1000, &[2], false, None, true),
            ["propersDisabled"]
        );
    }

    #[test]
    fn unwanted_quality_and_sizes() {
        let world = World::new();
        assert_eq!(
            world.judge(Quality::WEBDL_720P, 1000, &[1], false),
            Vec::<&str>::new()
        );
        assert_eq!(
            world.judge(Quality::SDTV, 1000, &[1], false),
            ["qualityNotWanted"]
        );
        // WEBDL-720p: 3 to 130 MB per minute, 60 minutes.
        assert_eq!(
            world.judge(Quality::WEBDL_720P, 179, &[1], false),
            ["belowMinimumSize"]
        );
        assert_eq!(
            world.judge(Quality::WEBDL_720P, 7801, &[1], false),
            ["aboveMaximumSize"]
        );
        assert_eq!(
            world.judge(Quality::WEBDL_720P, 0, &[1], false),
            Vec::<&str>::new(),
            "size unknown"
        );
    }

    #[test]
    fn size_runtime_falls_back_to_the_series() {
        let world = World::new();
        let facts = SeriesFacts {
            profile: &world.profile,
            series_type: SeriesType::Standard,
            runtime: 30,
            episodes: &world.episodes,
            file_qualities: &world.files,
            file_release_groups: &world.groups,
            file_scores: &HashMap::new(),
            file_dates: &world.dates,
            queued: &world.queued,
            history: &world.history,
            propers: ProperDownloadTypes::PreferAndUpgrade,
            season_pack_upgrade: crate::media_settings::SeasonPackUpgrade {
                mode: "All",
                threshold: 100.0,
            },
        };
        let quality = model(Quality::BLURAY_720P, 1);
        let subject = Subject {
            quality: &quality,
            full_season: false,
            special: false,
            size: 1,
            publish_date: Utc::now(),
            episode_ids: &[1, 3],
            release_group: None,
            format_names: &[],
            format_score: 0,
            rss: false,
            now: Utc::now(),
        };
        let episodes: Vec<&EpisodeView> = [1, 3].iter().map(|id| &world.episodes[id]).collect();
        assert_eq!(
            runtime(&facts, &subject, &episodes),
            90,
            "60 + the series' 30"
        );
        let (reason, message) = acceptable_size(&facts, &subject, &episodes).expect("too small");
        assert_eq!(reason, "belowMinimumSize");
        assert_eq!(
            message,
            "1.0 B is smaller than minimum allowed 360.0 MB (for 2 episodes totalling 90min)"
        );
    }

    #[test]
    fn files_on_disk() {
        let world = World::new();
        assert_eq!(
            world.judge(Quality::BLURAY_720P, 1000, &[2], false),
            Vec::<&str>::new(),
            "HDTV upgrades"
        );
        assert_eq!(
            world.judge(Quality::HDTV_720P, 1000, &[2], false),
            ["diskCustomFormatScore"],
            "same quality"
        );
        assert_eq!(
            world.judge(Quality::WEBDL_720P, 1000, &[3], false),
            ["diskCutoffMet"]
        );
        let mut world = World::new();
        world.profile.upgrade_allowed = false;
        assert_eq!(
            world.judge(Quality::BLURAY_720P, 1000, &[2], false),
            ["qualityUpgradesDisabled", "diskCutoffMet"]
        );
    }

    #[test]
    fn season_packs_need_every_episode_upgraded() {
        let world = World::new();
        assert_eq!(
            world.judge(Quality::BLURAY_720P, 5000, &[1, 2, 3], true),
            ["diskNotUpgrade"],
            "3 has Bluray"
        );
        assert_eq!(
            world.judge(Quality::BLURAY_720P, 3000, &[1, 2], true),
            Vec::<&str>::new()
        );
        let mut any = World::new();
        any.season_pack.mode = "Any";
        assert_eq!(
            any.judge(Quality::BLURAY_720P, 5000, &[1, 2, 3], true),
            Vec::<&str>::new(),
            "Any: one upgradable episode is enough"
        );
        let mut threshold = World::new();
        threshold.season_pack = crate::media_settings::SeasonPackUpgrade {
            mode: "Threshold",
            threshold: 60.0,
        };
        assert_eq!(
            threshold.judge(Quality::BLURAY_720P, 5000, &[1, 2, 3], true),
            Vec::<&str>::new(),
            "2 of 3 is over 60%"
        );
    }

    #[test]
    fn the_queue() {
        let mut world = World::new();
        world.queued.push(Queued {
            episode_ids: vec![1],
            quality: model(Quality::WEBDL_720P, 1),
            format_score: 0,
            failed_pending: false,
        });
        assert_eq!(
            world.judge(Quality::BLURAY_720P, 1000, &[1], false),
            Vec::<&str>::new(),
            "an upgrade"
        );
        assert_eq!(
            world.judge(Quality::HDTV_720P, 1000, &[1], false),
            ["queueHigherPreference"]
        );
        world.queued[0].quality = model(Quality::BLURAY_720P, 1);
        assert_eq!(
            world.judge(Quality::BLURAY_720P, 1000, &[1], false),
            ["queueCutoffMet"]
        );
        assert_eq!(
            world.judge(Quality::BLURAY_720P, 1000, &[2], false),
            Vec::<&str>::new(),
            "other episode"
        );
        world.queued[0].failed_pending = true;
        assert_eq!(
            world.judge(Quality::BLURAY_720P, 1000, &[1], false),
            Vec::<&str>::new(),
            "failed pending"
        );
    }

    #[test]
    fn a_release_bringing_episodes_the_queue_lacks_goes_ahead() {
        let mut world = World::new();
        world.episodes.insert(4, episode(4, 4, Some(60), None));
        world.queued.push(Queued {
            episode_ids: vec![1],
            quality: model(Quality::WEBDL_720P, 1),
            format_score: 0,
            failed_pending: false,
        });
        assert_eq!(
            world.judge(Quality::HDTV_720P, 1000, &[1], false),
            ["queueHigherPreference"],
            "every episode is in the queue at a better quality"
        );
        assert_eq!(
            world.judge(Quality::HDTV_720P, 2000, &[1, 4], false),
            Vec::<&str>::new(),
            "episode 4 is in no download (D195)"
        );
        world.queued.push(Queued {
            episode_ids: vec![4],
            quality: model(Quality::HDTV_720P, 1),
            format_score: 0,
            failed_pending: false,
        });
        assert_eq!(
            world.judge(Quality::HDTV_720P, 2000, &[1, 4], false),
            ["queueHigherPreference"],
            "two downloads together cover both episodes"
        );
        assert_eq!(
            world.judge(Quality::WEBDL_720P, 2000, &[1, 4], false),
            Vec::<&str>::new(),
            "the release beats the download of episode 4"
        );
    }

    #[test]
    fn labels_and_file_json() {
        assert_eq!(size_suffix(1_610_612_736), "1.5 GB");
        assert_eq!(trim_percentage(66.666), "66.67");
        assert_eq!(trim_percentage(50.0), "50");
        assert_eq!(quality_label(&model(Quality::HDTV_720P, 2)), "HDTV-720p v2");
        let json = serde_json::json!({"quality": {"id": 4}, "revision": {"version": 2, "real": 1}});
        let read = file_quality(&json).expect("readable");
        assert_eq!(read.quality, Quality::HDTV_720P);
        assert_eq!((read.revision.version, read.revision.real), (2, 1));
        assert_eq!(
            file_quality(&serde_json::json!({"quality": 5})).map(|model| model.quality),
            Some(Quality::WEBDL_720P)
        );
        assert!(
            file_quality(&serde_json::json!({})).is_none(),
            "a file without a quality reads as none"
        );
    }

    #[test]
    fn a_minimum_format_score_rejects_releases_below_it() {
        let mut world = World::new();
        world.profile.min_format_score = 10;
        assert_eq!(
            world.judge(Quality::WEBDL_720P, 1000, &[1], false),
            ["customFormatMinimumScore"]
        );
    }
}

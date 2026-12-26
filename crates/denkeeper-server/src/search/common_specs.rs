//! The decision engine checks Sonarr, Radarr and Lidarr word alike (D133:
//! Radarr's and Lidarr's specifications are Sonarr's line for line), shared
//! by the series', movie and music specifications: the simple release
//! checks, the upgrade rejections of a file, queued download or grab, and
//! the repack and proper checks against one file. Pure functions over plain
//! values; what differs between the programs comes in as a parameter.

use std::sync::LazyLock;

use chrono::{DateTime, Duration, Utc};
use denkeeper_parser::quality::QualityModel;
use denkeeper_parser::upstream_regex::{Options, UpstreamRegex};
use denkeeper_profiles::quality_profile::QualityProfile;
use denkeeper_profiles::release_profile::{self, ReleaseProfile};
use denkeeper_profiles::upgradable::{
    ProperDownloadTypes, Scored, UpgradeRejection, is_revision_upgrade,
};

use crate::search::profile_specs::{Failure, quality_label, revision_label, size_suffix};
use crate::search::release_specs::FreeSpace;

/// What a release is weighed against for an upgrade: upstream's
/// `UpgradeDisk`, `Queue` and `History` specifications, whose rejections
/// differ only in the key's prefix and the message's subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The existing file.
    Disk,
    /// A download in the queue.
    Queue,
    /// A recent grab in the history.
    History,
}

impl Place {
    /// The subject upstream's messages start with.
    fn phrase(self) -> &'static str {
        match self {
            Self::Disk => "Existing file on disk",
            Self::Queue => "Release in queue",
            Self::History => "Recent grab event in history",
        }
    }

    /// The article before "equal or higher Custom Format score": upstream's
    /// disk message says "a".
    fn article(self) -> &'static str {
        match self {
            Self::Disk => "a",
            Self::Queue | Self::History => "an",
        }
    }

    /// The keys for better quality, better revision, quality cutoff, custom
    /// format cutoff, custom format score, custom format score increment
    /// and upgrades not allowed, in that order.
    fn keys(self) -> [&'static str; 7] {
        match self {
            Self::Disk => [
                "diskHigherPreference",
                "diskHigherRevision",
                "diskCutoffMet",
                "diskCustomFormatCutoffMet",
                "diskCustomFormatScore",
                "diskCustomFormatScoreIncrement",
                "diskUpgradesNotAllowed",
            ],
            Self::Queue => [
                "queueHigherPreference",
                "queueHigherRevision",
                "queueCutoffMet",
                "queueCustomFormatCutoffMet",
                "queueCustomFormatScore",
                "queueCustomFormatScoreIncrement",
                "queueUpgradesNotAllowed",
            ],
            Self::History => [
                "historyHigherPreference",
                "historyHigherRevision",
                "historyCutoffMet",
                "historyCustomFormatCutoffMet",
                "historyCustomFormatScore",
                "historyCustomFormatScoreIncrement",
                "historyUpgradesNotAllowed",
            ],
        }
    }
}

/// Upstream's rejection when the release doesn't upgrade `held`, the file,
/// queued download or grab at `place`, for the reason `IsUpgradable` gave.
/// The cutoff checks before `IsUpgradable` stay with each specification:
/// their wording differs between the programs.
#[must_use]
pub fn upgrade_failure(
    place: Place,
    profile: &QualityProfile,
    held: Scored<'_>,
    rejection: UpgradeRejection,
) -> Failure {
    let [
        preference,
        revision,
        cutoff,
        format_cutoff,
        format_score,
        increment,
        not_allowed,
    ] = place.keys();
    let phrase = place.phrase();
    match rejection {
        UpgradeRejection::BetterQuality => (
            preference,
            format!(
                "{phrase} is of equal or higher preference: {}",
                quality_label(held.quality)
            ),
        ),
        UpgradeRejection::BetterRevision => (
            revision,
            format!(
                "{phrase} is of equal or higher revision: {}",
                revision_label(&held.quality.revision)
            ),
        ),
        UpgradeRejection::QualityCutoff => (
            cutoff,
            format!(
                "{phrase} meets quality cutoff: {}",
                profile.cutoff_entry().label()
            ),
        ),
        UpgradeRejection::CustomFormatCutoff => (
            format_cutoff,
            format!(
                "{phrase} meets Custom Format cutoff: {}",
                profile.cutoff_format_score
            ),
        ),
        UpgradeRejection::CustomFormatScore => (
            format_score,
            format!(
                "{phrase} has {} equal or higher Custom Format score: {}",
                place.article(),
                held.format_score
            ),
        ),
        UpgradeRejection::MinCustomFormatScore => (
            increment,
            format!(
                "{phrase} has Custom Format score within Custom Format score increment: {}",
                profile.min_upgrade_format_score
            ),
        ),
        UpgradeRejection::UpgradesNotAllowed => (
            not_allowed,
            format!(
                "{phrase} and Quality Profile '{}' does not allow upgrades",
                profile.name
            ),
        ),
    }
}

/// Upstream's `CustomFormatAllowedByProfileSpecification`: the release's
/// score below the profile's minimum. `owner` names the profile's owner as
/// each program words it: "Series", "Movie's", "Artist".
#[must_use]
pub fn format_minimum(
    owner: &str,
    format_names: &[String],
    score: i32,
    minimum: i32,
) -> Option<Failure> {
    (score < minimum).then(|| {
        (
            "customFormatMinimumScore",
            format!(
                "Custom Formats {} have score {score} below {owner} profile minimum {minimum}",
                format_names.join(", ")
            ),
        )
    })
}

/// Upstream's `QualityAllowedByProfileSpecification`.
#[must_use]
pub fn quality_allowed(profile: &QualityProfile, quality: &QualityModel) -> Option<Failure> {
    (!profile.entry_for(quality.quality).allowed).then(|| {
        (
            "qualityNotWanted",
            format!("{} is not wanted in profile", quality.quality.name),
        )
    })
}

/// Upstream's `MaximumSizeSpecification`: bigger than the indexer
/// settings' maximum (MB); a release of unknown size passes. `size_text`
/// writes the sizes: the series' own `size_text`, else [`size_suffix`].
#[must_use]
pub fn maximum_size(size: i64, maximum_mb: i32, size_text: fn(i64) -> String) -> Option<Failure> {
    let maximum = i64::from(maximum_mb) * 1024 * 1024;
    (maximum > 0 && size > maximum).then(|| {
        (
            "maximumSizeExceeded",
            format!(
                "{} is too big, maximum size is {} (Settings->Indexers->Maximum Size)",
                size_text(size),
                size_text(maximum)
            ),
        )
    })
}

/// Upstream's `MinimumAgeSpecification` (a temporary rejection): the
/// message for a usenet release younger than `minimum` minutes, `age` being
/// the time since it was published. `None` for a torrent or no minimum.
#[must_use]
pub fn minimum_age(usenet: bool, minimum: i32, age: Duration) -> Option<String> {
    if !usenet || minimum == 0 {
        return None;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "minutes for a message, one decimal"
    )]
    let age_minutes = age.num_seconds() as f64 / 60.0;
    (age_minutes < f64::from(minimum))
        .then(|| format!("Only {age_minutes:.1} minutes old, minimum age is {minimum} minutes"))
}

/// Upstream's `RetentionSpecification`: a usenet release older than the
/// retention (days; 0 for no limit), `age` being the time since it was
/// published.
#[must_use]
pub fn retention(usenet: bool, retention_days: i32, age: Duration) -> Option<Failure> {
    (usenet && retention_days > 0 && age.num_days() > i64::from(retention_days))
        .then(|| ("maximumAge", "Older than configured retention".to_owned()))
}

/// Upstream's `FreeSpaceSpecification`: a release of `size` bytes must fit,
/// leaving the media management settings' minimum free space. `None` when
/// the space is unknown or the check is off.
#[must_use]
pub fn free_space(space: Option<FreeSpace>, size: i64) -> Option<Failure> {
    let space = space?;
    let remaining = space.available - size;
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

/// Upstream's `NotSampleSpecification`: a release named "sample" smaller
/// than `sample_size` bytes (70 MB for Sonarr and Radarr, 20 MB for Lidarr).
#[must_use]
pub fn not_sample(title: &str, size: i64, sample_size: i64) -> Option<Failure> {
    (title.to_lowercase().contains("sample") && size < sample_size)
        .then(|| ("sample", "Sample".to_owned()))
}

/// Upstream's `RawDiskSpecification` patterns: disc folders, full
/// Blu-rays and DVD images.
static DISC: LazyLock<[UpstreamRegex; 3]> = LazyLock::new(|| {
    [
        r"(?:dis[ck])(?:[-_. ]\d+[-_. ])(?:(?:(?:480|720|1080|2160)[ip]|)[-_. ])?(?:Blu\-?ray)",
        r"(?:(?:480|720|1080|2160)[ip]|)[-_. ](?:full)[-_. ](?:Blu\-?ray)",
        r"(?:\d?x?M?DVD-?[R59])(?:[ ._]|$)",
    ]
    .map(|pattern| UpstreamRegex::fixed(pattern, Options::IGNORE_CASE))
});

/// Sonarr's and Radarr's `RawDiskSpecification` by title. Upstream also
/// rejects a release whose indexer names a VOB, ISO or M2TS container;
/// no indexer here gives one.
#[must_use]
pub fn raw_disk(title: &str) -> Option<Failure> {
    DISC.iter()
        .any(|regex| regex.is_match(title))
        .then(|| ("raw", "Raw Bluray/DVD release".to_owned()))
}

/// Radarr's and Lidarr's `TorrentSeedingSpecification`: a torrent from an
/// indexer (`indexer_id` 0 is a pushed release of none) with fewer seeders
/// than the indexer's minimum. `None` when either count is unknown.
#[must_use]
pub fn torrent_seeding(
    usenet: bool,
    indexer_id: i32,
    minimum_seeders: Option<i32>,
    seeders: Option<i32>,
) -> Option<Failure> {
    let minimum = minimum_seeders?;
    let seeders = seeders?;
    (!usenet && indexer_id != 0 && seeders < minimum).then(|| {
        (
            "minimumSeeders",
            format!("Not enough seeders: {seeders}. Minimum seeders: {minimum}"),
        )
    })
}

/// Radarr's and Lidarr's `BlockedIndexerSpecification` (temporary): the
/// indexer `name` is backed off until `blocked_till`.
#[must_use]
pub fn blocked_indexer(
    name: &str,
    blocked_till: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<Failure> {
    let till = blocked_till.filter(|till| *till > now)?;
    Some((
        "indexerDisabled",
        format!(
            "Indexer {name} is blocked till {} due to failures, cannot grab release.",
            till.format("%-m/%-d/%Y %-I:%M:%S %p")
        ),
    ))
}

/// Upstream's `RssSync/IndexerTagSpecification`: an indexer with tags only
/// for items with one of them. `owner` names the item ("Series", "Movie",
/// "Artist"); when the check applies is the caller's.
#[must_use]
pub fn indexer_tag(owner: &str, indexer_tags: &[i32], owner_tags: &[i32]) -> Option<Failure> {
    if indexer_tags.is_empty() || indexer_tags.iter().any(|tag| owner_tags.contains(tag)) {
        return None;
    }
    Some((
        "noMatchingTag",
        format!("{owner} tags do not match any of the indexer tags"),
    ))
}

/// Radarr's and Lidarr's `ReleaseRestrictionsSpecification`: the enabled
/// release profiles for the item's `tags` and the indexer.
#[must_use]
pub fn release_restrictions(
    release_profiles: &[ReleaseProfile],
    tags: &[i32],
    indexer_id: i32,
    title: &str,
) -> Option<Failure> {
    let profiles: Vec<&ReleaseProfile> = release_profiles
        .iter()
        .filter(|profile| profile.applies(tags, indexer_id))
        .collect();
    release_profile::restriction_rejection(&profiles, title)
}

/// Upstream's `RepackSpecification` against one existing file: a repack of
/// the file's quality only from the file's release group, and only when
/// propers are upgraded. `None` when this file doesn't stop the release;
/// the caller checks first that it is a repack and propers count.
#[must_use]
pub fn repack_against(
    file_quality: &QualityModel,
    file_group: Option<&str>,
    release_quality: &QualityModel,
    release_group: Option<&str>,
    propers: ProperDownloadTypes,
) -> Option<Failure> {
    if !is_revision_upgrade(file_quality, release_quality) {
        return None;
    }
    if propers == ProperDownloadTypes::DoNotUpgrade {
        return Some((
            "repackDisabled",
            "Repack downloading is disabled".to_owned(),
        ));
    }
    let Some(file_group) = file_group.filter(|group| !group.trim().is_empty()) else {
        return Some((
            "repackUnknownReleaseGroup",
            "Unable to determine release group for the existing file".to_owned(),
        ));
    };
    let Some(group) = release_group.filter(|group| !group.trim().is_empty()) else {
        return Some((
            "repackUnknownReleaseGroup",
            "Unable to determine release group for this release".to_owned(),
        ));
    };
    (!file_group.eq_ignore_ascii_case(group)).then(|| {
        (
            "repackReleaseGroupDoesNotMatch",
            format!(
                "Release is a repack for a different release group. Release Group: {group}. File release group: {file_group}"
            ),
        )
    })
}

/// Radarr's and Lidarr's `RssSync/ProperSpecification` against one
/// existing file: a proper of the file's quality only when propers are
/// upgraded and the file was added in the last week (by date). `None` when
/// this file doesn't stop the release; the caller checks first that it is
/// RSS and propers count.
#[must_use]
pub fn proper_against(
    file_quality: &QualityModel,
    file_added: DateTime<Utc>,
    release_quality: &QualityModel,
    propers: ProperDownloadTypes,
    now: DateTime<Utc>,
) -> Option<Failure> {
    if !is_revision_upgrade(file_quality, release_quality) {
        return None;
    }
    if propers == ProperDownloadTypes::DoNotUpgrade {
        return Some((
            "propersDisabled",
            "Proper downloading is disabled".to_owned(),
        ));
    }
    let today = now.date_naive();
    (file_added.date_naive() < today - Duration::days(7))
        .then(|| ("properForOldFile", "Proper for old file".to_owned()))
}

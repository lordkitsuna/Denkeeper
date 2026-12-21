//! Lidarr's decision engine specifications (D177), as pure functions of
//! [`MusicJudgeFacts`] and a [`MusicSubject`]. An album's track files are
//! a list (Lidarr compares every file's quality); until imports exist
//! (19h) the lists are empty and the disk checks pass.
//!
//! Left out, as they do nothing here: `RawDiskSpecification` reads a
//! container only Gazelle and Redacted give, indexers Denkeeper doesn't
//! have; `SameTracksGrabSpecification` throws "not implemented" upstream.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use denkeeper_db::client_settings::IndexerSettings;
use denkeeper_db::profiles::DelayProfile;
use denkeeper_matching::find_music::{MusicAlbumIdentity, album_year_match};
use denkeeper_parser::quality::QualityModel;
use denkeeper_profiles::music_upgradable::{
    music_cutoff_not_met, music_is_upgradable, music_is_upgrade_allowed,
};
use denkeeper_profiles::quality_profile::QualityProfile;
use denkeeper_profiles::release_profile::{self, ReleaseProfile};
use denkeeper_profiles::upgradable::{ProperDownloadTypes, is_revision_upgrade};

use crate::search::profile_specs::{Failure, quality_label, size_suffix};
use crate::search::release_specs::{FreeSpace, Mode};

/// Bytes below which a release named "sample" is one (Lidarr: 20 MB).
const SAMPLE_SIZE: i64 = 20 * 1024 * 1024;

/// The artist a release is judged for.
#[derive(Debug, Clone)]
pub struct MusicArtistFacts {
    pub id: i32,
    pub name: String,
    pub monitored: bool,
    pub tags: Vec<i32>,
}

/// One of an album's track files, as the specifications read it.
#[derive(Debug, Clone)]
pub struct TrackFileFacts {
    /// In the shared shape (`music_profiles::music_quality_model`).
    pub quality: QualityModel,
    pub release_group: Option<String>,
    pub date_added: DateTime<Utc>,
    /// The file is still on disk (Lidarr's `DeletedTrackFileSpecification`).
    pub exists: bool,
}

/// An album's most recent history event (Lidarr's `MostRecentForAlbum`).
#[derive(Debug, Clone)]
pub struct LastAlbumEvent {
    pub grabbed: bool,
    pub date: DateTime<Utc>,
    /// In the shared shape.
    pub quality: QualityModel,
    /// Its custom formats' score in the artist's profile.
    pub format_score: i32,
}

/// An album's last grab, when a download of it was imported at another
/// quality (Lidarr's `AlreadyImportedSpecification` reads this).
#[derive(Debug, Clone)]
pub struct ImportedAlbumGrab {
    pub title: String,
    pub download_id: Option<String>,
}

/// One of the albums a release is for.
#[derive(Debug, Clone)]
pub struct MusicAlbumFacts {
    /// Its id, title, date, monitoring and releases.
    pub identity: MusicAlbumIdentity,
    /// The shortest and longest of its releases that count (monitored
    /// ones, or any when any release will do), in milliseconds; 0 when
    /// none has a duration.
    pub durations: (i64, i64),
    pub files: Vec<TrackFileFacts>,
    /// Some of its tracks have no file (Lidarr's `TracksWithoutFiles`).
    pub tracks_missing: bool,
    /// The score of its first file's custom formats.
    pub file_format_score: i32,
    pub last_event: Option<LastAlbumEvent>,
    pub imported_grab: Option<ImportedAlbumGrab>,
}

impl MusicAlbumFacts {
    /// Lidarr's check before the upgrade specifications: every track has
    /// a file. The distinct qualities of its files then.
    fn complete_qualities(&self) -> Option<Vec<QualityModel>> {
        if self.tracks_missing || self.files.is_empty() {
            return None;
        }
        let mut qualities: Vec<QualityModel> = Vec::new();
        for file in &self.files {
            if !qualities
                .iter()
                .any(|known| same_model(known, &file.quality))
            {
                qualities.push(file.quality);
            }
        }
        Some(qualities)
    }
}

fn same_model(left: &QualityModel, right: &QualityModel) -> bool {
    left.quality == right.quality && left.revision == right.revision
}

/// A download of the artist in a client (Lidarr's queue items).
#[derive(Debug, Clone)]
pub struct QueuedAlbums {
    pub album_ids: Vec<i32>,
    /// The title's, in the shared shape.
    pub quality: QualityModel,
    /// Its custom formats' score in the artist's profile.
    pub format_score: i32,
    /// Failed and waiting for its handling: Lidarr skips these.
    pub failed_pending: bool,
}

/// Lidarr's settings these specifications read.
#[derive(Debug, Clone, Default)]
pub struct MusicDecisionSettings {
    /// Minimum age, retention and maximum size (shared).
    pub indexer: IndexerSettings,
    pub propers: ProperDownloadTypes,
    /// Lidarr's `EnableCompletedDownloadHandling`.
    pub completed_download_handling: bool,
    /// Lidarr's `AutoUnmonitorPreviouslyDownloadedTracks`.
    pub auto_unmonitor_deleted: bool,
}

/// The artist's side of a decision.
pub struct MusicJudgeFacts<'a> {
    pub artist: &'a MusicArtistFacts,
    /// The artist's profile in the shared shape; its items' sizes are
    /// Lidarr's kilobits per second.
    pub profile: &'a QualityProfile,
    /// The albums the release maps to.
    pub albums: &'a [MusicAlbumFacts],
    pub release_profiles: &'a [ReleaseProfile],
    pub settings: &'a MusicDecisionSettings,
    /// The artist folder's free space; `None` when unknown or unchecked.
    pub free_space: Option<FreeSpace>,
    /// The music delay profile for the artist's tags.
    pub delay: &'a DelayProfile,
    /// The publish date of the oldest pending release of these albums.
    pub oldest_pending: Option<DateTime<Utc>>,
    /// The artist's downloads in the clients.
    pub queued: &'a [QueuedAlbums],
}

/// The indexer a release came from.
#[derive(Debug, Clone, Default)]
pub struct MusicSourceFacts<'a> {
    /// 0 for a pushed release of no indexer.
    pub id: i32,
    pub name: &'a str,
    pub tags: &'a [i32],
    /// Torznab only.
    pub minimum_seeders: Option<i32>,
    /// Days (Lidarr's `EarlyReleaseLimit`).
    pub early_release_limit: Option<i32>,
    /// Set while the indexer is backed off.
    pub blocked_till: Option<DateTime<Utc>>,
}

/// What a search asked for (Lidarr's `SearchCriteriaBase`).
#[derive(Debug, Clone)]
pub struct SearchedMusic {
    pub artist_id: i32,
    pub album_ids: Vec<i32>,
    /// An album search's title (Lidarr's `AlbumSearchCriteria`); `None`
    /// for an artist search.
    pub album_title: Option<String>,
}

/// The release being judged.
pub struct MusicSubject<'a> {
    pub mode: Mode,
    /// `None` for RSS and pushed releases.
    pub searched: Option<&'a SearchedMusic>,
    pub title: &'a str,
    pub size: i64,
    pub publish_date: DateTime<Utc>,
    pub usenet: bool,
    pub seeders: Option<i32>,
    pub quality: &'a QualityModel,
    pub release_group: Option<&'a str>,
    /// The parsed album title; empty for a whole discography.
    pub album_title: &'a str,
    pub discography: bool,
    pub release_year: Option<i32>,
    pub format_names: &'a [String],
    pub format_score: i32,
    pub source: &'a MusicSourceFacts<'a>,
    /// The artist's blocklist holds it.
    pub blocklisted: bool,
    pub info_hash: Option<&'a str>,
    pub now: DateTime<Utc>,
}

impl MusicSubject<'_> {
    /// Lidarr's `UserInvokedSearch`: an interactive or manual search.
    fn user_invoked(&self) -> bool {
        matches!(
            self.mode,
            Mode::Interactive
                | Mode::Search {
                    user_invoked: true,
                    ..
                }
        )
    }
}

/// Every rejection of the default priority, in Lidarr's order (its
/// specification files' order), then, only when there is none, its disk
/// ones (`FreeSpace`, `DeletedTrackFile`). Temporary ones (minimum age,
/// blocked indexer, delay, deleted files) are the second list.
#[must_use]
pub fn music_rejections(
    facts: &MusicJudgeFacts<'_>,
    subject: &MusicSubject<'_>,
) -> (Vec<Failure>, Vec<Failure>) {
    let mut permanent: Vec<Failure> = Vec::new();
    let mut temporary: Vec<Failure> = Vec::new();
    permanent.extend(acceptable_size(facts, subject));
    permanent.extend(already_imported(facts, subject));
    temporary.extend(blocked_indexer(subject));
    permanent.extend(blocklist(subject));
    permanent.extend(custom_format_allowed(facts, subject));
    permanent.extend(cutoff(facts, subject));
    permanent.extend(discography(facts, subject));
    permanent.extend(early_release(facts, subject));
    permanent.extend(maximum_size(facts, subject));
    temporary.extend(minimum_age(facts, subject));
    permanent.extend(not_sample(subject));
    permanent.extend(protocol(facts, subject));
    permanent.extend(quality_allowed(facts, subject));
    permanent.extend(queue(facts, subject));
    permanent.extend(release_restrictions(facts, subject));
    permanent.extend(repack(facts, subject));
    permanent.extend(retention(facts, subject));
    permanent.extend(torrent_seeding(subject));
    permanent.extend(upgrade_allowed(facts, subject));
    permanent.extend(upgrade_disk(facts, subject));
    permanent.extend(year_match(facts, subject));
    temporary.extend(delay(facts, subject));
    permanent.extend(history(facts, subject));
    permanent.extend(indexer_tag(facts, subject));
    permanent.extend(monitored_album(facts, subject));
    permanent.extend(proper(facts, subject));
    permanent.extend(album_requested(facts, subject));
    permanent.extend(wrong_artist(facts, subject));
    permanent.extend(single_album_match(subject));
    if permanent.is_empty() && temporary.is_empty() {
        permanent.extend(free_space(facts, subject));
        temporary.extend(deleted_track_file(facts, subject));
    }
    (permanent, temporary)
}

/// .NET's `Convert.ToInt64` of kilobits as bytes (Lidarr's `Kilobits()`).
#[expect(
    clippy::cast_possible_truncation,
    reason = "kilobits per second as bytes per second"
)]
fn kilobits(value: f64) -> i64 {
    (value * 128.0).round_ties_even() as i64
}

/// Lidarr's `AcceptableSizeSpecification`: the quality's definition's
/// minimum and maximum kilobits per second times the albums' shortest
/// and longest durations.
fn acceptable_size(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    if subject.size == 0 {
        return None;
    }
    let sizes = facts.profile.sizes_for(subject.quality.quality);
    let shortest: i64 = facts
        .albums
        .iter()
        .map(|album| album.durations.0)
        .sum::<i64>()
        / 1000;
    let longest: i64 = facts
        .albums
        .iter()
        .map(|album| album.durations.1)
        .sum::<i64>()
        / 1000;
    let unknown = || {
        (
            "unknownDuration",
            "Album duration is 0, unable to validate size until it is available".to_owned(),
        )
    };
    if let Some(min) = sizes.min_size {
        if longest == 0 {
            return Some(unknown());
        }
        let minimum = kilobits(min) * shortest;
        if subject.size < minimum {
            return Some((
                "belowMinimumSize",
                format!(
                    "{} is smaller than minimum allowed {}",
                    size_suffix(subject.size),
                    size_suffix(minimum)
                ),
            ));
        }
    }
    let max = sizes.max_size.filter(|max| *max != 0.0)?;
    if longest == 0 {
        return Some(unknown());
    }
    let maximum = kilobits(max) * longest;
    (subject.size > maximum).then(|| {
        (
            "aboveMaximumSize",
            format!(
                "{} is larger than maximum allowed {}",
                size_suffix(subject.size),
                size_suffix(maximum)
            ),
        )
    })
}

/// Lidarr's `AlreadyImportedSpecification`: with completed download
/// handling on, not the same torrent or title as an album's last grab
/// that was imported at another quality.
fn already_imported(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    if !facts.settings.completed_download_handling {
        return None;
    }
    for album in facts.albums.iter().filter(|album| !album.files.is_empty()) {
        let Some(grab) = &album.imported_grab else {
            continue;
        };
        if !subject.usenet
            && let Some(hash) = subject.info_hash
            && grab
                .download_id
                .as_deref()
                .is_some_and(|id| hash.to_uppercase() == id)
        {
            return Some((
                "alreadyImportedSameHash",
                "Has same torrent hash as a grabbed and imported release".to_owned(),
            ));
        }
        if subject.title.to_lowercase() == grab.title.to_lowercase() {
            return Some((
                "alreadyImportedSameName",
                "Has same release name as a grabbed and imported release".to_owned(),
            ));
        }
    }
    None
}

/// Lidarr's `BlockedIndexerSpecification` (temporary).
fn blocked_indexer(subject: &MusicSubject<'_>) -> Option<Failure> {
    let till = subject
        .source
        .blocked_till
        .filter(|till| *till > subject.now)?;
    Some((
        "indexerDisabled",
        format!(
            "Indexer {} is blocked till {} due to failures, cannot grab release.",
            subject.source.name,
            till.format("%-m/%-d/%Y %-I:%M:%S %p")
        ),
    ))
}

/// Lidarr's `BlocklistSpecification`.
fn blocklist(subject: &MusicSubject<'_>) -> Option<Failure> {
    subject
        .blocklisted
        .then(|| ("blocklisted", "Release is blocklisted".to_owned()))
}

/// Lidarr's `CustomFormatAllowedByProfileSpecification`.
fn custom_format_allowed(
    facts: &MusicJudgeFacts<'_>,
    subject: &MusicSubject<'_>,
) -> Option<Failure> {
    let minimum = facts.profile.min_format_score;
    (subject.format_score < minimum).then(|| {
        (
            "customFormatMinimumScore",
            format!(
                "Custom Formats {} have score {} below Artist profile minimum {minimum}",
                subject.format_names.join(", "),
                subject.format_score
            ),
        )
    })
}

/// Lidarr's `CutoffSpecification`: an album whose files all exist and
/// meet the cutoff.
fn cutoff(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let profile = facts.profile;
    for album in facts.albums {
        let Some(current) = album.complete_qualities() else {
            continue;
        };
        if !music_cutoff_not_met(
            profile,
            &current,
            album.file_format_score,
            Some(subject.quality),
        ) {
            let entry = profile.index_of(profile.cutoff, false);
            return Some((
                "cutoffMet",
                format!(
                    "Existing files meets cutoff: {}",
                    profile.items[entry.index].label()
                ),
            ));
        }
    }
    None
}

/// Lidarr's `DiscographySpecification`: a discography only once every
/// album is out (a day's grace).
fn discography(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    if !subject.discography {
        return None;
    }
    let tomorrow = subject.now + Duration::hours(24);
    facts
        .albums
        .iter()
        .any(|album| {
            album
                .identity
                .release_date
                .is_none_or(|date| at_midnight(date) > tomorrow)
        })
        .then(|| {
            (
                "discographyNotReleased",
                "Discography release rejected. All albums haven't released yet.".to_owned(),
            )
        })
}

fn at_midnight(date: NaiveDate) -> DateTime<Utc> {
    date.and_time(chrono::NaiveTime::MIN).and_utc()
}

/// Lidarr's `EarlyReleaseSpecification`: one album, not published more
/// than the indexer's limit of days before its release date.
fn early_release(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let limit = subject.source.early_release_limit?;
    if subject.source.id == 0 {
        return None;
    }
    let [album] = facts.albums else {
        return None;
    };
    let release_date = at_midnight(album.identity.release_date?);
    (release_date > subject.publish_date + Duration::days(i64::from(limit))).then(|| {
        (
            "earlyRelease",
            format!(
                "Release published date, {}, is outside of {limit} day early grab limit allowed by user",
                subject.publish_date.format("%-m/%-d/%Y")
            ),
        )
    })
}

/// Lidarr's `MaximumSizeSpecification`.
fn maximum_size(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let maximum = i64::from(facts.settings.indexer.maximum_size) * 1024 * 1024;
    (maximum > 0 && subject.size > maximum).then(|| {
        (
            "maximumSizeExceeded",
            format!(
                "{} is too big, maximum size is {} (Settings->Indexers->Maximum Size)",
                size_suffix(subject.size),
                size_suffix(maximum)
            ),
        )
    })
}

/// Lidarr's `MinimumAgeSpecification` (temporary): a usenet release
/// younger than the minimum age in minutes.
fn minimum_age(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let minimum = facts.settings.indexer.minimum_age;
    if !subject.usenet || minimum == 0 {
        return None;
    }
    #[expect(clippy::cast_precision_loss, reason = "minutes for a message")]
    let age = (subject.now - subject.publish_date).num_seconds() as f64 / 60.0;
    (age < f64::from(minimum)).then(|| {
        (
            "minimumAge",
            format!("Only {age:.1} minutes old, minimum age is {minimum} minutes"),
        )
    })
}

/// Lidarr's `NotSampleSpecification`.
fn not_sample(subject: &MusicSubject<'_>) -> Option<Failure> {
    (subject.title.to_lowercase().contains("sample") && subject.size < SAMPLE_SIZE)
        .then(|| ("sample", "Sample".to_owned()))
}

/// Lidarr's `ProtocolSpecification`: the delay profile allows the
/// protocol.
fn protocol(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let (protocol, name) = if subject.usenet {
        ("usenet", "UsenetDownloadProtocol")
    } else {
        ("torrent", "TorrentDownloadProtocol")
    };
    (!facts.delay.allows(protocol)).then(|| {
        (
            "protocolDisabled",
            format!("{name} is not enabled for this artist"),
        )
    })
}

/// Lidarr's `QualityAllowedByProfileSpecification`.
fn quality_allowed(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let index = facts.profile.index_of(subject.quality.quality.id, false);
    (!facts.profile.items[index.index].allowed).then(|| {
        (
            "qualityNotWanted",
            format!("{} is not wanted in profile", subject.quality.quality.name),
        )
    })
}

/// Lidarr's `QueueSpecification`: the artist's downloads of any of these
/// albums, unless failed and waiting.
fn queue(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let profile = facts.profile;
    let propers = facts.settings.propers;
    for queued in facts.queued.iter().filter(|queued| {
        !queued.failed_pending
            && queued
                .album_ids
                .iter()
                .any(|id| facts.albums.iter().any(|album| album.identity.id == *id))
    }) {
        let current = [queued.quality];
        if !music_cutoff_not_met(
            profile,
            &current,
            queued.format_score,
            Some(subject.quality),
        ) {
            return Some((
                "queueCutoffMet",
                format!(
                    "Release in queue already meets cutoff: {}",
                    quality_label(&queued.quality)
                ),
            ));
        }
        if !music_is_upgradable(
            profile,
            &current,
            queued.format_score,
            subject.quality,
            subject.format_score,
            propers,
        ) {
            return Some((
                "queueHigherPreference",
                format!(
                    "Release in queue is of equal or higher preference: {}",
                    quality_label(&queued.quality)
                ),
            ));
        }
        if !music_is_upgrade_allowed(
            profile,
            &current,
            queued.format_score,
            subject.quality,
            subject.format_score,
            propers,
        ) {
            return Some((
                "queueUpgradesDisabled",
                "Another release is queued and the Quality profile does not allow upgrades"
                    .to_owned(),
            ));
        }
        if is_revision_upgrade(&queued.quality, subject.quality)
            && propers == ProperDownloadTypes::DoNotUpgrade
        {
            return Some((
                "queuePropersDisabled",
                "Proper downloading is disabled".to_owned(),
            ));
        }
    }
    None
}

/// Lidarr's `ReleaseRestrictionsSpecification`.
fn release_restrictions(
    facts: &MusicJudgeFacts<'_>,
    subject: &MusicSubject<'_>,
) -> Option<Failure> {
    let profiles: Vec<&ReleaseProfile> = facts
        .release_profiles
        .iter()
        .filter(|profile| profile.applies(&facts.artist.tags, subject.source.id))
        .collect();
    release_profile::restriction_rejection(&profiles, subject.title)
}

/// Lidarr's `RepackSpecification`: a repack of a file's quality only
/// from that file's release group, and only when propers are upgraded.
fn repack(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    if !subject.quality.revision.is_repack
        || facts.settings.propers == ProperDownloadTypes::DoNotPrefer
    {
        return None;
    }
    let group = subject
        .release_group
        .filter(|group| !group.trim().is_empty());
    for file in facts.albums.iter().flat_map(|album| &album.files) {
        if !is_revision_upgrade(&file.quality, subject.quality) {
            continue;
        }
        if facts.settings.propers == ProperDownloadTypes::DoNotUpgrade {
            return Some((
                "repackDisabled",
                "Repack downloading is disabled".to_owned(),
            ));
        }
        let Some(file_group) = file
            .release_group
            .as_deref()
            .filter(|group| !group.trim().is_empty())
        else {
            return Some((
                "repackUnknownReleaseGroup",
                "Unable to determine release group for the existing file".to_owned(),
            ));
        };
        let Some(group) = group else {
            return Some((
                "repackUnknownReleaseGroup",
                "Unable to determine release group for this release".to_owned(),
            ));
        };
        if !file_group.eq_ignore_ascii_case(group) {
            return Some((
                "repackReleaseGroupDoesNotMatch",
                format!(
                    "Release is a repack for a different release group. Release Group: {group}. File release group: {file_group}"
                ),
            ));
        }
    }
    None
}

/// Lidarr's `RetentionSpecification`: usenet older than the retention
/// days.
fn retention(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let retention = facts.settings.indexer.retention;
    let age = (subject.now - subject.publish_date).num_days();
    (subject.usenet && retention > 0 && age > i64::from(retention))
        .then(|| ("maximumAge", "Older than configured retention".to_owned()))
}

/// Lidarr's `TorrentSeedingSpecification`.
fn torrent_seeding(subject: &MusicSubject<'_>) -> Option<Failure> {
    let minimum = subject.source.minimum_seeders?;
    let seeders = subject.seeders?;
    (!subject.usenet && subject.source.id != 0 && seeders < minimum).then(|| {
        (
            "minimumSeeders",
            format!("Not enough seeders: {seeders}. Minimum seeders: {minimum}"),
        )
    })
}

/// Lidarr's `UpgradeAllowedSpecification`.
fn upgrade_allowed(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    for album in facts.albums {
        let Some(current) = album.complete_qualities() else {
            continue;
        };
        if !music_is_upgrade_allowed(
            facts.profile,
            &current,
            album.file_format_score,
            subject.quality,
            subject.format_score,
            facts.settings.propers,
        ) {
            return Some((
                "upgradesNotAllowed",
                "Existing files and the Quality profile does not allow upgrades".to_owned(),
            ));
        }
    }
    None
}

/// Lidarr's `UpgradeDiskSpecification`.
fn upgrade_disk(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    for album in facts.albums {
        let Some(current) = album.complete_qualities() else {
            continue;
        };
        if !music_is_upgradable(
            facts.profile,
            &current,
            album.file_format_score,
            subject.quality,
            subject.format_score,
            facts.settings.propers,
        ) {
            let names: Vec<String> = current.iter().map(quality_label).collect();
            return Some((
                "diskHigherPreference",
                format!(
                    "Existing files on disk is of equal or higher preference: {}",
                    names.join(", ")
                ),
            ));
        }
    }
    None
}

/// Lidarr's `YearMatchSpecification`: the release's year against each
/// album's (with its releases' and the compilation and live leeway).
fn year_match(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let year = subject.release_year?;
    for album in facts.albums {
        let found = album_year_match(&album.identity, Some(year));
        if !found.is_match {
            let album_year = album
                .identity
                .release_date
                .map_or(0, |date| chrono::Datelike::year(&date));
            return Some((
                "yearMismatch",
                format!(
                    "Release year {year} does not match album year {album_year} {}",
                    found.year_difference.unwrap_or_default()
                ),
            ));
        }
    }
    None
}

/// Lidarr's `RssSync/DelaySpecification` (temporary): not for searches
/// the user started.
fn delay(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    if subject.user_invoked() {
        return None;
    }
    let profile = facts.delay;
    let protocol = if subject.usenet { "usenet" } else { "torrent" };
    let seconds = i64::from(profile.delay_for(protocol)) * 60;
    if seconds == 0 {
        return None;
    }
    let preferred = protocol == profile.preferred_protocol;
    let quality_profile = facts.profile;
    if preferred
        && facts
            .albums
            .iter()
            .flat_map(|album| &album.files)
            .any(|file| {
                quality_profile.compare_qualities(
                    subject.quality.quality.id,
                    file.quality.quality.id,
                    false,
                ) == std::cmp::Ordering::Equal
                    && subject.quality.revision > file.quality.revision
            })
    {
        return None;
    }
    if profile.bypass_if_highest_quality
        && preferred
        && quality_profile.last_allowed_quality().is_some_and(|best| {
            quality_profile.compare_qualities(subject.quality.quality.id, best.id, false)
                != std::cmp::Ordering::Less
        })
    {
        return None;
    }
    if profile.bypass_if_above_custom_format_score
        && preferred
        && subject.format_score >= profile.minimum_custom_format_score
    {
        return None;
    }
    if facts
        .oldest_pending
        .is_some_and(|published| (subject.now - published).num_seconds() > seconds)
    {
        return None;
    }
    ((subject.now - subject.publish_date).num_seconds() < seconds).then(|| {
        (
            "minimumAgeDelay",
            "Waiting for better quality release".to_owned(),
        )
    })
}

/// Lidarr's `RssSync/DeletedTrackFileSpecification` (temporary, a disk
/// check): in RSS, with deleted tracks unmonitored, an album whose file
/// went missing waits. Lidarr's message is its monitored check's.
fn deleted_track_file(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    if !facts.settings.auto_unmonitor_deleted || subject.searched.is_some() {
        return None;
    }
    facts
        .albums
        .iter()
        .flat_map(|album| &album.files)
        .any(|file| !file.exists)
        .then(|| ("deletedFile", "Artist is not monitored".to_owned()))
}

/// Lidarr's `RssSync/HistorySpecification`: in RSS, an album's grab
/// within 12 hours (or any, without completed download handling) that
/// meets the cutoff or is as good.
fn history(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    if subject.searched.is_some() {
        return None;
    }
    let cdh = facts.settings.completed_download_handling;
    for album in facts.albums {
        let Some(event) = album.last_event.as_ref().filter(|event| event.grabbed) else {
            continue;
        };
        let recent = event.date > subject.now - Duration::hours(12);
        if !recent && cdh {
            continue;
        }
        let current = [event.quality];
        let label = quality_label(&event.quality);
        if !music_cutoff_not_met(
            facts.profile,
            &current,
            event.format_score,
            Some(subject.quality),
        ) {
            return Some(if recent {
                (
                    "historyRecentCutoffMet",
                    format!("Recent grab event in history already meets cutoff: {label}"),
                )
            } else {
                (
                    "historyCdhDisabledCutoffMet",
                    format!(
                        "CDH is disabled and grab event in history already meets cutoff: {label}"
                    ),
                )
            });
        }
        if !music_is_upgradable(
            facts.profile,
            &current,
            event.format_score,
            subject.quality,
            subject.format_score,
            facts.settings.propers,
        ) {
            return Some(if recent {
                (
                    "historyHigherPreference",
                    format!("Recent grab event in history is of equal or higher quality: {label}"),
                )
            } else {
                (
                    "historyCdhDisabledHigherPreference",
                    format!(
                        "CDH is disabled and grab event in history is of equal or higher quality: {label}"
                    ),
                )
            });
        }
    }
    None
}

/// Lidarr's `RssSync/IndexerTagSpecification`: an indexer with tags only
/// for artists with one of them. In every mode, as Lidarr.
fn indexer_tag(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let tags = subject.source.tags;
    (subject.source.id != 0
        && !tags.is_empty()
        && !tags.iter().any(|tag| facts.artist.tags.contains(tag)))
    .then(|| {
        (
            "noMatchingTag",
            "Artist tags do not match any of the indexer tags".to_owned(),
        )
    })
}

/// Lidarr's `RssSync/MonitoredAlbumSpecification`: in RSS and searches
/// for monitored albums only, the artist and every album monitored.
fn monitored_album(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    match subject.mode {
        Mode::Interactive
        | Mode::Search {
            monitored_only: false,
            ..
        } => return None,
        Mode::Search { .. } | Mode::Rss => {}
    }
    if !facts.artist.monitored {
        return Some(("artistNotMonitored", "Artist is not monitored".to_owned()));
    }
    facts
        .albums
        .iter()
        .any(|album| !album.identity.monitored)
        .then(|| ("albumNotMonitored", "Album is not monitored".to_owned()))
}

/// Lidarr's `RssSync/ProperSpecification`: in RSS only, a proper of a
/// file's quality when propers are upgraded and the file is under a week
/// old.
fn proper(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    if subject.searched.is_some() || facts.settings.propers == ProperDownloadTypes::DoNotPrefer {
        return None;
    }
    let today = subject.now.date_naive();
    for file in facts.albums.iter().flat_map(|album| &album.files) {
        if !is_revision_upgrade(&file.quality, subject.quality) {
            continue;
        }
        if facts.settings.propers == ProperDownloadTypes::DoNotUpgrade {
            return Some((
                "propersDisabled",
                "Proper downloading is disabled".to_owned(),
            ));
        }
        if file.date_added.date_naive() < today - Duration::days(7) {
            return Some(("properForOldFile", "Proper for old file".to_owned()));
        }
    }
    None
}

/// Lidarr's `Search/AlbumRequestedSpecification`: a search's release must
/// be of an album searched for.
fn album_requested(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let searched = subject.searched?;
    (!facts
        .albums
        .iter()
        .any(|album| searched.album_ids.contains(&album.identity.id)))
    .then(|| ("albumNotRequested", "Album wasn't requested".to_owned()))
}

/// Lidarr's `Search/ArtistSpecification`.
fn wrong_artist(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let searched = subject.searched?;
    (searched.artist_id != facts.artist.id).then(|| ("wrongArtist", "Wrong artist".to_owned()))
}

/// Lidarr's `Search/SingleAlbumSearchMatchSpecification`: an album
/// search's release must name that album, not the whole discography.
fn single_album_match(subject: &MusicSubject<'_>) -> Option<Failure> {
    let title = subject.searched?.album_title.as_deref()?;
    if denkeeper_parser::music_title::clean_artist_name(title)
        != denkeeper_parser::music_title::clean_artist_name(subject.album_title)
    {
        return Some(("wrongAlbum", "Wrong album".to_owned()));
    }
    subject
        .album_title
        .is_empty()
        .then(|| ("fullArtistPack", "Full artist pack".to_owned()))
}

/// Lidarr's `FreeSpaceSpecification` (a disk check).
fn free_space(facts: &MusicJudgeFacts<'_>, subject: &MusicSubject<'_>) -> Option<Failure> {
    let space = facts.free_space?;
    let remaining = space.available - subject.size;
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use chrono::TimeZone;
    use denkeeper_matching::find_music::MusicReleaseDate;
    use denkeeper_parser::music_quality::MusicQuality as Q;
    use denkeeper_parser::quality::Revision;
    use denkeeper_profiles::music_profiles::music_as_quality;
    use denkeeper_profiles::quality_profile::ProfileItem;

    const MB: i64 = 1024 * 1024;

    pub(crate) fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap()
    }

    fn model(quality: Q, version: i32) -> QualityModel {
        QualityModel {
            quality: music_as_quality(quality),
            revision: Revision {
                version,
                ..Revision::default()
            },
            ..QualityModel::default()
        }
    }

    /// Lidarr's `QualityFixture.GetDefaultQualities()`, MP3-192 sized as
    /// its `AcceptableSizeSpecificationFixture` (150 to 210 kbps).
    pub(crate) fn profile(upgrade_allowed: bool, cutoff: Q) -> QualityProfile {
        let qualities = [
            Q::UNKNOWN,
            Q::MP3_192,
            Q::MP3_VBR,
            Q::MP3_256,
            Q::MP3_320,
            Q::FLAC,
        ];
        QualityProfile {
            id: 1,
            name: "Test".to_owned(),
            upgrade_allowed,
            cutoff: cutoff.id,
            items: qualities
                .iter()
                .map(|quality| {
                    let sized = *quality == Q::MP3_192;
                    ProfileItem {
                        id: 0,
                        name: None,
                        quality: Some(music_as_quality(*quality)),
                        items: Vec::new(),
                        allowed: true,
                        min_size: sized.then_some(150.0),
                        max_size: sized.then_some(210.0),
                        preferred_size: None,
                    }
                })
                .collect(),
            min_format_score: 0,
            cutoff_format_score: 0,
            min_upgrade_format_score: 0,
            format_items: Vec::new(),
        }
    }

    pub(crate) fn album(id: i32) -> MusicAlbumFacts {
        MusicAlbumFacts {
            identity: MusicAlbumIdentity {
                id,
                title: format!("Album {id}"),
                clean_title: format!("album{id}"),
                release_date: NaiveDate::from_ymd_opt(2020, 6, 15),
                monitored: true,
                any_release_ok: true,
                secondary_types: Vec::new(),
                releases: vec![MusicReleaseDate {
                    release_date: NaiveDate::from_ymd_opt(2020, 6, 15),
                    monitored: true,
                }],
            },
            durations: (0, 0),
            files: Vec::new(),
            tracks_missing: false,
            file_format_score: 0,
            last_event: None,
            imported_grab: None,
        }
    }

    fn file(quality: QualityModel) -> TrackFileFacts {
        TrackFileFacts {
            quality,
            release_group: Some("Group".to_owned()),
            date_added: now() - Duration::days(1),
            exists: true,
        }
    }

    pub(crate) fn delay_profile() -> DelayProfile {
        DelayProfile {
            id: 1,
            enable_usenet: true,
            enable_torrent: true,
            preferred_protocol: "usenet".to_owned(),
            usenet_delay: 0,
            torrent_delay: 0,
            order: i32::MAX,
            bypass_if_highest_quality: false,
            bypass_if_above_custom_format_score: false,
            minimum_custom_format_score: 0,
            tags: Vec::new(),
        }
    }

    /// The artist's side, owned.
    struct Case {
        artist: MusicArtistFacts,
        profile: QualityProfile,
        albums: Vec<MusicAlbumFacts>,
        release_profiles: Vec<ReleaseProfile>,
        settings: MusicDecisionSettings,
        free_space: Option<FreeSpace>,
        delay: DelayProfile,
        oldest_pending: Option<DateTime<Utc>>,
        queued: Vec<QueuedAlbums>,
    }

    /// The release, owned.
    struct Release {
        mode: Mode,
        searched: Option<SearchedMusic>,
        title: String,
        size: i64,
        publish_date: DateTime<Utc>,
        usenet: bool,
        quality: QualityModel,
        release_group: Option<String>,
        album_title: String,
        discography: bool,
        release_year: Option<i32>,
        format_score: i32,
        source_id: i32,
        early_release_limit: Option<i32>,
    }

    impl Case {
        fn new(albums: Vec<MusicAlbumFacts>) -> Self {
            Self {
                artist: MusicArtistFacts {
                    id: 1,
                    name: "Artist".to_owned(),
                    monitored: true,
                    tags: Vec::new(),
                },
                profile: profile(true, Q::MP3_320),
                albums,
                release_profiles: Vec::new(),
                settings: MusicDecisionSettings {
                    completed_download_handling: true,
                    ..MusicDecisionSettings::default()
                },
                free_space: None,
                delay: delay_profile(),
                oldest_pending: None,
                queued: Vec::new(),
            }
        }

        fn judge(&self, release: &Release) -> (Vec<Failure>, Vec<Failure>) {
            let facts = MusicJudgeFacts {
                artist: &self.artist,
                profile: &self.profile,
                albums: &self.albums,
                release_profiles: &self.release_profiles,
                settings: &self.settings,
                free_space: self.free_space,
                delay: &self.delay,
                oldest_pending: self.oldest_pending,
                queued: &self.queued,
            };
            let source = MusicSourceFacts {
                id: release.source_id,
                name: "Indexer",
                early_release_limit: release.early_release_limit,
                ..MusicSourceFacts::default()
            };
            let subject = MusicSubject {
                mode: release.mode,
                searched: release.searched.as_ref(),
                title: &release.title,
                size: release.size,
                publish_date: release.publish_date,
                usenet: release.usenet,
                seeders: None,
                quality: &release.quality,
                release_group: release.release_group.as_deref(),
                album_title: &release.album_title,
                discography: release.discography,
                release_year: release.release_year,
                format_names: &[],
                format_score: release.format_score,
                source: &source,
                blocklisted: false,
                info_hash: None,
                now: now(),
            };
            music_rejections(&facts, &subject)
        }

        /// The permanent and temporary rejections' codes.
        fn codes(&self, release: &Release) -> Vec<&'static str> {
            let (permanent, temporary) = self.judge(release);
            permanent
                .iter()
                .chain(&temporary)
                .map(|(code, _)| *code)
                .collect()
        }
    }

    fn release() -> Release {
        Release {
            mode: Mode::Rss,
            searched: None,
            title: "Artist - Album 1 (2020) [MP3 320]".to_owned(),
            size: 0,
            publish_date: now() - Duration::days(1),
            usenet: true,
            quality: model(Q::MP3_192, 2),
            release_group: None,
            album_title: "Album 1".to_owned(),
            discography: false,
            release_year: None,
            format_score: 0,
            source_id: 1,
            early_release_limit: None,
        }
    }

    // AcceptableSizeSpecificationFixture.

    #[test]
    fn sizes_follow_the_albums_lengths() {
        const EP: i64 = 20 * 60 * 1000;
        const LP: i64 = 45 * 60 * 1000;
        for albums in [1, 2, 6] {
            for (runtime, megabytes, accepted) in [
                (EP, 20, false),
                (EP, 25, true),
                (EP, 35, false),
                (LP, 45, false),
                (LP, 55, true),
                (LP, 75, false),
            ] {
                let mut case = Case::new((0..albums).map(album).collect());
                for album in &mut case.albums {
                    album.durations = (runtime, runtime);
                }
                let release = Release {
                    size: megabytes * i64::from(albums) * MB,
                    ..release()
                };
                let codes = case.codes(&release);
                assert_eq!(
                    !codes.iter().any(|code| code.ends_with("Size")),
                    accepted,
                    "{albums} albums of {runtime} ms at {megabytes} MB each: {codes:?}"
                );
            }
        }
        let case = Case::new(vec![album(1)]);
        assert!(case.codes(&release()).is_empty(), "size 0 is accepted");
        let (permanent, _) = case.judge(&Release {
            size: 30 * MB,
            ..release()
        });
        assert_eq!(
            permanent[0].1,
            "Album duration is 0, unable to validate size until it is available"
        );
    }

    // YearMatchSpecificationFixture.

    #[test]
    fn release_years_must_be_near_the_albums() {
        for (parsed, accepted) in [
            (2020, true),
            (2021, true),
            (2019, true),
            (2023, true),
            (2025, true),
            (2026, false),
            (2014, false),
            (2005, false),
        ] {
            let case = Case::new(vec![album(1)]);
            let (permanent, _) = case.judge(&Release {
                release_year: Some(parsed),
                ..release()
            });
            assert_eq!(permanent.is_empty(), accepted, "{parsed}: {permanent:?}");
            if !accepted {
                assert!(permanent[0].1.contains("does not match"), "{permanent:?}");
            }
        }
        let mut undated = Case::new(vec![album(1)]);
        undated.albums[0].identity.release_date = None;
        undated.albums[0].identity.releases.clear();
        assert!(
            undated
                .codes(&Release {
                    release_year: Some(2010),
                    ..release()
                })
                .is_empty()
        );
        let mut two = Case::new(vec![album(1), album(2)]);
        two.albums[1].identity.release_date = NaiveDate::from_ymd_opt(2010, 1, 1);
        two.albums[1].identity.releases.clear();
        assert_eq!(
            two.codes(&Release {
                release_year: Some(2020),
                ..release()
            }),
            ["yearMismatch"],
            "every album is checked"
        );
    }

    // DiscographySpecificationFixture.

    #[test]
    fn discographies_wait_for_every_album() {
        let discography = Release {
            discography: true,
            album_title: String::new(),
            ..release()
        };
        let mut case = Case::new(vec![album(1), album(2)]);
        assert!(case.codes(&discography).is_empty(), "all released");
        case.albums[1].identity.release_date = Some((now() + Duration::days(2)).date_naive());
        assert_eq!(case.codes(&discography), ["discographyNotReleased"]);
        assert!(
            case.codes(&Release {
                discography: false,
                ..release()
            })
            .is_empty(),
            "not a discography"
        );
        case.albums[1].identity.release_date = None;
        assert_eq!(case.codes(&discography), ["discographyNotReleased"]);
    }

    // EarlyReleaseSpecificationFixture.

    #[test]
    fn early_releases_respect_the_indexers_limit() {
        let mut case = Case::new(vec![album(1)]);
        case.albums[0].identity.release_date = Some(now().date_naive());
        let published = |days: i64, limit: Option<i32>, source_id: i32| Release {
            publish_date: at_midnight(now().date_naive()) + Duration::days(days),
            early_release_limit: limit,
            source_id,
            ..release()
        };
        for days in [-2, -5] {
            assert!(
                case.codes(&published(days, Some(5), 1)).is_empty(),
                "{days}"
            );
        }
        for days in [-10, -20] {
            assert_eq!(case.codes(&published(days, Some(5), 1)), ["earlyRelease"]);
        }
        assert!(case.codes(&published(-100, None, 1)).is_empty(), "no limit");
        assert!(
            case.codes(&published(-100, Some(5), 0)).is_empty(),
            "no indexer"
        );
        let two = Case::new(vec![album(1), album(2)]);
        assert!(
            two.codes(&published(-100, Some(5), 1)).is_empty(),
            "several albums"
        );
    }

    // MonitoredAlbumSpecificationFixture.

    #[test]
    fn unmonitored_artists_and_albums_are_skipped_in_rss() {
        let mut case = Case::new(vec![album(1), album(2)]);
        assert!(case.codes(&release()).is_empty());
        case.albums[1].identity.monitored = false;
        assert_eq!(case.codes(&release()), ["albumNotMonitored"]);
        case.artist.monitored = false;
        assert_eq!(case.codes(&release()), ["artistNotMonitored"]);
        case.artist.monitored = true;
        let search = |monitored_only| Release {
            mode: Mode::Search {
                monitored_only,
                user_invoked: false,
            },
            searched: Some(SearchedMusic {
                artist_id: 1,
                album_ids: vec![1, 2],
                album_title: None,
            }),
            ..release()
        };
        assert!(case.codes(&search(false)).is_empty());
        assert_eq!(case.codes(&search(true)), ["albumNotMonitored"]);
    }

    // RssSync/HistorySpecificationFixture.

    #[test]
    fn recent_grabs_hold_off_rss() {
        let grab = |quality, hours: i64| LastAlbumEvent {
            grabbed: true,
            date: now() - Duration::hours(hours),
            quality,
            format_score: 0,
        };
        let upgradable = model(Q::MP3_192, 1);
        let not_upgradable = model(Q::MP3_320, 2);
        let mut case = Case::new(vec![album(1), album(2), album(3)]);
        case.albums[0].last_event = Some(grab(upgradable, 0));
        case.albums[1].last_event = Some(grab(upgradable, 0));
        assert!(case.codes(&release()).is_empty(), "both upgradable");
        case.albums[1].last_event = Some(grab(not_upgradable, 0));
        assert_eq!(case.codes(&release()), ["historyRecentCutoffMet"]);
        case.albums[1].last_event = Some(grab(not_upgradable, 1));
        assert_eq!(
            case.codes(&release()),
            ["historyRecentCutoffMet"],
            "an hour old"
        );
        let mut old = grab(not_upgradable, 12);
        old.date -= Duration::milliseconds(1);
        case.albums[1].last_event = Some(old.clone());
        assert!(case.codes(&release()).is_empty(), "older than 12 hours");
        case.settings.completed_download_handling = false;
        old.date = now() - Duration::days(100);
        case.albums[1].last_event = Some(old);
        assert_eq!(case.codes(&release()), ["historyCdhDisabledCutoffMet"]);
        let searched = Release {
            mode: Mode::Interactive,
            searched: Some(SearchedMusic {
                artist_id: 1,
                album_ids: vec![1],
                album_title: None,
            }),
            ..release()
        };
        assert!(case.codes(&searched).is_empty(), "a search");

        // Same quality as the grab under a profile without upgrades.
        let mut same = Case::new(vec![album(1)]);
        same.profile = profile(false, Q::MP3_320);
        same.albums[0].last_event = Some(grab(model(Q::MP3_320, 1), 0));
        let release = Release {
            quality: model(Q::MP3_320, 1),
            ..release()
        };
        assert_eq!(same.codes(&release), ["historyRecentCutoffMet"]);
    }

    // QueueSpecificationFixture.

    #[test]
    fn queued_albums_hold_off_releases_that_are_no_better() {
        let queued = |album_ids: Vec<i32>, quality, format_score| QueuedAlbums {
            album_ids,
            quality,
            format_score,
            failed_pending: false,
        };
        let mut case = Case::new(vec![album(1)]);
        case.profile = profile(true, Q::FLAC);
        let wanted = Release {
            quality: model(Q::MP3_256, 1),
            ..release()
        };
        assert!(case.codes(&wanted).is_empty(), "empty queue");
        case.queued = vec![queued(vec![1], model(Q::MP3_256, 1), 0)];
        assert_eq!(case.codes(&wanted), ["queueHigherPreference"], "the same");
        case.queued[0].failed_pending = true;
        assert!(case.codes(&wanted).is_empty(), "failed pending");
        case.queued = vec![queued(vec![1], model(Q::MP3_192, 1), 0)];
        assert!(case.codes(&wanted).is_empty(), "lower in the queue");
        case.queued = vec![queued(vec![2], model(Q::FLAC, 1), 0)];
        assert!(case.codes(&wanted).is_empty(), "another album");
        case.queued = vec![queued(vec![1, 2], model(Q::MP3_320, 1), 0)];
        assert_eq!(case.codes(&wanted), ["queueHigherPreference"], "better");
        case.queued = vec![queued(vec![1], model(Q::MP3_256, 1), 0)];
        let scored = Release {
            format_score: 10,
            ..wanted
        };
        assert!(case.codes(&scored).is_empty(), "a higher format score");
        case.profile.upgrade_allowed = false;
        case.queued = vec![queued(vec![1], model(Q::MP3_192, 1), 0)];
        assert_eq!(
            case.codes(&Release {
                quality: model(Q::MP3_256, 1),
                ..release()
            }),
            ["queueCutoffMet"],
            "upgrades off: the first allowed quality is the cutoff"
        );
    }

    // RssSync/DelaySpecificationFixture.

    #[test]
    fn delays_wait_for_better_releases() {
        let mut case = Case::new(vec![album(1)]);
        case.delay.usenet_delay = 60;
        let fresh = Release {
            publish_date: now() - Duration::minutes(10),
            ..release()
        };
        let (_, temporary) = case.judge(&fresh);
        assert_eq!(
            temporary,
            [(
                "minimumAgeDelay",
                "Waiting for better quality release".to_owned()
            )]
        );
        let user = Release {
            mode: Mode::Interactive,
            ..fresh
        };
        assert!(case.codes(&user).is_empty(), "the user's own search");
        let older = Release {
            publish_date: now() - Duration::minutes(61),
            ..release()
        };
        assert!(case.codes(&older).is_empty());
        let fresh = Release {
            publish_date: now() - Duration::minutes(10),
            ..release()
        };
        case.oldest_pending = Some(now() - Duration::minutes(90));
        assert!(
            case.codes(&fresh).is_empty(),
            "a pending release waited long enough"
        );
        case.oldest_pending = None;
        case.delay.bypass_if_highest_quality = true;
        let best = Release {
            quality: model(Q::FLAC, 1),
            publish_date: now() - Duration::minutes(10),
            ..release()
        };
        assert!(case.codes(&best).is_empty(), "the profile's best quality");
        case.albums[0].files = vec![file(model(Q::MP3_192, 1))];
        case.albums[0].tracks_missing = true;
        assert!(
            case.codes(&Release {
                publish_date: now() - Duration::minutes(10),
                ..release()
            })
            .is_empty(),
            "a proper of a file"
        );
    }

    // Search/ArtistSpecificationFixture, AlbumRequested, SingleAlbumSearchMatch.

    #[test]
    fn searches_want_their_artist_and_album() {
        let case = Case::new(vec![album(1)]);
        let search = |artist_id, album_ids, album_title: Option<&str>, parsed: &str| Release {
            mode: Mode::Interactive,
            searched: Some(SearchedMusic {
                artist_id,
                album_ids,
                album_title: album_title.map(str::to_owned),
            }),
            album_title: parsed.to_owned(),
            ..release()
        };
        assert!(
            case.codes(&search(1, vec![1], Some("Album 1"), "Album 1"))
                .is_empty()
        );
        assert_eq!(
            case.codes(&search(2, vec![1], None, "Album 1")),
            ["wrongArtist"]
        );
        assert_eq!(
            case.codes(&search(1, vec![2], None, "Album 1")),
            ["albumNotRequested"]
        );
        assert_eq!(
            case.codes(&search(1, vec![1], Some("Album 1"), "Other")),
            ["wrongAlbum"]
        );
    }

    // CutoffSpecificationFixture, UpgradeDiskSpecificationFixture,
    // UpgradeAllowedSpecificationFixture.

    #[test]
    fn complete_albums_on_disk_need_an_upgrade() {
        let mut case = Case::new(vec![album(1)]);
        case.albums[0].files = vec![file(model(Q::MP3_256, 1)), file(model(Q::MP3_256, 1))];
        let better = Release {
            quality: model(Q::MP3_320, 1),
            ..release()
        };
        assert!(case.codes(&better).is_empty());
        let worse = Release {
            quality: model(Q::MP3_192, 1),
            ..release()
        };
        assert_eq!(case.codes(&worse), ["diskHigherPreference"]);
        case.albums[0].files = vec![file(model(Q::MP3_320, 1))];
        let (permanent, _) = case.judge(&Release {
            quality: model(Q::FLAC, 1),
            ..release()
        });
        assert_eq!(
            permanent,
            [(
                "cutoffMet",
                "Existing files meets cutoff: MP3-320".to_owned()
            )]
        );
        case.albums[0].tracks_missing = true;
        assert!(
            case.codes(&Release {
                quality: model(Q::FLAC, 1),
                ..release()
            })
            .is_empty(),
            "tracks missing: no disk checks"
        );
        let mut locked = Case::new(vec![album(1)]);
        locked.profile = profile(false, Q::FLAC);
        locked.profile.cutoff = Q::FLAC.id;
        locked.albums[0].files = vec![file(model(Q::MP3_256, 1))];
        assert_eq!(
            locked.codes(&better),
            ["cutoffMet", "upgradesNotAllowed"],
            "upgrades off"
        );
    }

    #[test]
    fn disk_checks_only_run_when_nothing_else_rejects() {
        let mut case = Case::new(vec![album(1)]);
        case.free_space = Some(FreeSpace {
            available: 100 * MB,
            minimum: 200 * MB,
        });
        // MP3-320 has no sizes here, so the size check passes.
        let small = Release {
            size: 10 * MB,
            quality: model(Q::MP3_320, 1),
            ..release()
        };
        assert_eq!(case.codes(&small), ["minimumFreeSpace"]);
        case.artist.monitored = false;
        assert_eq!(case.codes(&small), ["artistNotMonitored"]);
        case.artist.monitored = true;
        case.free_space = None;
        case.settings.auto_unmonitor_deleted = true;
        case.albums[0].files = vec![TrackFileFacts {
            exists: false,
            ..file(model(Q::MP3_192, 1))
        }];
        case.albums[0].tracks_missing = true;
        let (permanent, temporary) = case.judge(&small);
        assert!(permanent.is_empty());
        assert_eq!(
            temporary,
            [("deletedFile", "Artist is not monitored".to_owned())]
        );
    }
}

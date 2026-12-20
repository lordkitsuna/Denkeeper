//! Radarr's decision engine specifications (D133), as pure functions of
//! [`MovieFacts`] and a [`MovieSubject`]; the history and blocklist ones
//! read what the judge loaded of them (D136), the delay, pending and
//! already-imported ones its delay profile, pending releases and history
//! (D137). The queue's comes with the movie queue (17g4).

use chrono::{DateTime, Duration, Utc};
use denkeeper_db::client_settings::IndexerSettings;
use denkeeper_db::profiles::DelayProfile;
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::quality::QualityModel;
use denkeeper_parser::upstream_regex::{Options, UpstreamRegex};
use denkeeper_profiles::quality_profile::QualityProfile;
use denkeeper_profiles::release_profile::{self, ReleaseProfile};
use denkeeper_profiles::upgradable::{
    ProperDownloadTypes, Scored, UpgradeRejection, is_revision_upgrade,
};
use std::sync::LazyLock;

use crate::search::profile_specs::{Failure, quality_label, revision_label, size_suffix};
use crate::search::release_specs::{FreeSpace, Mode};

/// Bytes below which a release named "sample" is one (Radarr: 70 MB).
const SAMPLE_SIZE: i64 = 70 * 1024 * 1024;
const MEGABYTE: f64 = 1024.0 * 1024.0;
/// Radarr's runtime for a movie TMDB gives none for.
const MEDIAN_RUNTIME: i32 = 110;

/// Radarr's `MovieStatusType` as a minimum availability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Tba,
    Announced,
    InCinemas,
    Released,
}

impl Availability {
    /// The stored value (`tba`, `announced`, `inCinemas`, `released`);
    /// anything else is `released`, the column's default.
    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value {
            "tba" => Self::Tba,
            "announced" => Self::Announced,
            "inCinemas" => Self::InCinemas,
            _ => Self::Released,
        }
    }

    /// Radarr's `ToString()` in its messages.
    fn name(self) -> &'static str {
        match self {
            Self::Tba => "TBA",
            Self::Announced => "Announced",
            Self::InCinemas => "InCinemas",
            Self::Released => "Released",
        }
    }
}

/// The movie a release is judged for.
#[derive(Debug, Clone)]
pub struct MovieFacts {
    pub id: i32,
    pub tmdb_id: i32,
    pub imdb_id: Option<String>,
    pub title: String,
    pub year: i32,
    pub monitored: bool,
    pub minimum_availability: Availability,
    pub in_cinemas: Option<DateTime<Utc>>,
    pub physical_release: Option<DateTime<Utc>>,
    pub digital_release: Option<DateTime<Utc>>,
    /// Minutes; 0 when TMDB gave none.
    pub runtime: i32,
    /// Radarr's language id; 0 when unknown.
    pub original_language: i32,
    pub tags: Vec<i32>,
}

impl MovieFacts {
    /// Radarr's `Movie.IsAvailable(delay)`: the minimum availability's date
    /// (in cinemas; else the earlier of the physical and digital releases,
    /// else 90 days after cinemas) plus `delay` days has passed.
    #[must_use]
    pub fn is_available(&self, delay: i32, now: DateTime<Utc>) -> bool {
        let date = match self.minimum_availability {
            Availability::Tba | Availability::Announced => return true,
            Availability::InCinemas if self.in_cinemas.is_some() => self.in_cinemas,
            _ => match (self.physical_release, self.digital_release) {
                (Some(physical), Some(digital)) => Some(physical.min(digital)),
                (Some(date), None) | (None, Some(date)) => Some(date),
                (None, None) => self.in_cinemas.map(|date| date + Duration::days(90)),
            },
        };
        date.is_some_and(|date| now >= date + Duration::days(i64::from(delay)))
    }

    /// Radarr's runtime for sizes: the movie's, else 110 minutes.
    #[must_use]
    pub fn size_runtime(&self) -> i32 {
        if self.runtime == 0 {
            MEDIAN_RUNTIME
        } else {
            self.runtime
        }
    }
}

/// The movie's file, as the upgrade specifications read it.
#[derive(Debug, Clone)]
pub struct MovieFileFacts {
    /// Its quality in the shared shape (`movie_profiles::as_quality_model`).
    pub quality: QualityModel,
    pub format_names: Vec<String>,
    pub format_score: i32,
    pub release_group: Option<String>,
    pub date_added: DateTime<Utc>,
}

/// The movie's most recent history event (Radarr's `MostRecentForMovie`).
#[derive(Debug, Clone)]
pub struct LastMovieEvent {
    pub grabbed: bool,
    pub date: DateTime<Utc>,
    /// In the shared shape.
    pub quality: QualityModel,
    /// Its custom formats' score in the movie's profile.
    pub format_score: i32,
}

/// A download of the movie in a client (Radarr's queue items, which its
/// `QueueSpecification` reads; D138).
#[derive(Debug, Clone)]
pub struct QueuedMovie {
    /// The title's, in the shared shape.
    pub quality: QualityModel,
    /// Its custom formats' score in the movie's profile.
    pub format_score: i32,
    /// Failed and waiting for its handling: Radarr skips these.
    pub failed_pending: bool,
}

/// The movie's last grab, when a download of it was imported at another
/// quality (Radarr's `AlreadyImportedSpecification` reads this).
#[derive(Debug, Clone)]
pub struct ImportedGrab {
    pub title: String,
    pub download_id: Option<String>,
}

/// Radarr's settings these specifications read.
#[derive(Debug, Clone, Default)]
pub struct MovieDecisionSettings {
    /// Minimum age, retention and maximum size (shared with the shows).
    pub indexer: IndexerSettings,
    /// Days after the minimum availability (Radarr's `AvailabilityDelay`).
    pub availability_delay: i32,
    pub allow_hardcoded_subs: bool,
    /// Comma-separated (Radarr's `WhitelistedHardcodedSubs`).
    pub whitelisted_hardcoded_subs: String,
    pub propers: ProperDownloadTypes,
    pub prefer_indexer_flags: bool,
}

/// The movie's side of a decision.
pub struct JudgeFacts<'a> {
    pub movie: &'a MovieFacts,
    /// The movie's profile in the shared shape, with its definitions' sizes.
    pub profile: &'a QualityProfile,
    /// The profile's language (Radarr id; -1 any, -2 original).
    pub profile_language: i32,
    pub file: Option<&'a MovieFileFacts>,
    /// The delay profile's protocols for the movie's tags.
    pub usenet_enabled: bool,
    pub torrent_enabled: bool,
    pub release_profiles: &'a [ReleaseProfile],
    pub settings: &'a MovieDecisionSettings,
    /// The movie folder's free space; `None` when unknown or unchecked.
    pub free_space: Option<FreeSpace>,
    pub last_event: Option<&'a LastMovieEvent>,
    pub delay: &'a DelayProfile,
    /// The publish date of the movie's oldest pending release.
    pub oldest_pending: Option<DateTime<Utc>>,
    /// The movie has a pending release.
    pub has_pending: bool,
    pub imported_grab: Option<&'a ImportedGrab>,
    pub queued: &'a [QueuedMovie],
}

/// The indexer a release came from.
#[derive(Debug, Clone, Default)]
pub struct MovieSourceFacts<'a> {
    /// 0 for a pushed release of no indexer.
    pub id: i32,
    pub name: &'a str,
    pub tags: &'a [i32],
    /// Torznab only.
    pub minimum_seeders: Option<i32>,
    /// Torznab only: `IndexerFlags` bits any of which must be set.
    pub required_flags: &'a [i32],
    /// Set while the indexer is backed off (Radarr's blocked indexer).
    pub blocked_till: Option<DateTime<Utc>>,
}

/// The release being judged.
pub struct MovieSubject<'a> {
    pub mode: Mode,
    /// The movie a search asked for; `None` for RSS.
    pub searched_movie: Option<i32>,
    pub title: &'a str,
    pub size: i64,
    pub publish_date: DateTime<Utc>,
    pub usenet: bool,
    pub seeders: Option<i32>,
    pub indexer_flags: i32,
    pub quality: &'a QualityModel,
    pub release_group: Option<&'a str>,
    pub hardcoded_subs: Option<&'a str>,
    /// Radarr ids, as aggregated.
    pub languages: &'a [i32],
    pub format_names: &'a [String],
    pub format_score: i32,
    pub source: &'a MovieSourceFacts<'a>,
    /// The movie's blocklist holds it (Radarr's `Blocklisted`).
    pub blocklisted: bool,
    /// Pushed through the API (judged as RSS, Radarr's `ReleasePush`).
    pub pushed: bool,
    pub info_hash: Option<&'a str>,
    pub now: DateTime<Utc>,
}

impl MovieSubject<'_> {
    /// Radarr's `UserInvokedSearch`: an interactive or manual search.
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

/// Every rejection of the default priority, in Radarr's order (its
/// specification files' order), then, only when there is none,
/// `FreeSpace`, Radarr's one disk check here. Temporary ones (minimum
/// age, blocked indexer) are the second list.
#[must_use]
pub fn movie_rejections(
    facts: &JudgeFacts<'_>,
    subject: &MovieSubject<'_>,
) -> (Vec<Failure>, Vec<Failure>) {
    let mut permanent: Vec<Failure> = Vec::new();
    let mut temporary: Vec<Failure> = Vec::new();
    permanent.extend(acceptable_size(facts, subject));
    permanent.extend(already_imported(facts, subject));
    temporary.extend(blocked_indexer(subject));
    permanent.extend(blocklist(subject));
    permanent.extend(custom_format_allowed(facts, subject));
    permanent.extend(hardcoded_subs(facts, subject));
    permanent.extend(language(facts, subject));
    permanent.extend(maximum_size(facts, subject));
    temporary.extend(minimum_age(facts, subject));
    permanent.extend(not_sample(subject));
    permanent.extend(protocol(facts, subject));
    permanent.extend(quality_allowed(facts, subject));
    permanent.extend(queue(facts, subject));
    permanent.extend(raw_disk(subject));
    permanent.extend(release_restrictions(facts, subject));
    permanent.extend(repack(facts, subject));
    permanent.extend(required_indexer_flags(subject));
    permanent.extend(retention(facts, subject));
    permanent.extend(availability(facts, subject));
    temporary.extend(delay(facts, subject));
    permanent.extend(history(facts, subject));
    permanent.extend(indexer_tag(facts, subject));
    permanent.extend(monitored_movie(facts, subject));
    temporary.extend(pending(facts, subject));
    permanent.extend(proper(facts, subject));
    permanent.extend(wrong_movie(facts, subject));
    permanent.extend(torrent_seeding(subject));
    permanent.extend(upgrade_allowed(facts, subject));
    permanent.extend(upgrade_disk(facts, subject));
    if permanent.is_empty() && temporary.is_empty() {
        permanent.extend(free_space(facts, subject));
    }
    (permanent, temporary)
}

fn file_scored(file: &MovieFileFacts) -> Scored<'_> {
    Scored {
        quality: &file.quality,
        format_score: file.format_score,
    }
}

fn release_scored<'a>(subject: &MovieSubject<'a>) -> Scored<'a> {
    Scored {
        quality: subject.quality,
        format_score: subject.format_score,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "MB per minute times a runtime, in bytes"
)]
fn megabytes(value: f64) -> i64 {
    (value * MEGABYTE) as i64
}

/// Radarr's `AcceptableSizeSpecification`: the quality's definition's
/// minimum and maximum per minute times the runtime (110 when unknown).
fn acceptable_size(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    if subject.size == 0 {
        return None;
    }
    let sizes = facts.profile.sizes_for(subject.quality.quality);
    let runtime = f64::from(facts.movie.size_runtime());
    if let Some(min) = sizes.min_size {
        let minimum = megabytes(min * runtime);
        if subject.size < minimum {
            return Some((
                "belowMinimumSize",
                format!(
                    "{} is smaller than minimum allowed {} (for {})",
                    size_suffix(subject.size),
                    size_suffix(minimum),
                    facts.movie.title
                ),
            ));
        }
    }
    let max = sizes.max_size.filter(|max| *max != 0.0)?;
    let maximum = megabytes(max * runtime);
    (subject.size > maximum).then(|| {
        (
            "aboveMaximumSize",
            format!(
                "{} is larger than maximum allowed {} (for {})",
                size_suffix(subject.size),
                size_suffix(maximum),
                facts.movie.title
            ),
        )
    })
}

/// Radarr's `BlockedIndexerSpecification` (temporary).
fn blocked_indexer(subject: &MovieSubject<'_>) -> Option<Failure> {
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

/// Radarr's `CustomFormatAllowedByProfileSpecification`.
fn custom_format_allowed(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let minimum = facts.profile.min_format_score;
    (subject.format_score < minimum).then(|| {
        (
            "customFormatMinimumScore",
            format!(
                "Custom Formats {} have score {} below Movie's profile minimum {minimum}",
                subject.format_names.join(", "),
                subject.format_score
            ),
        )
    })
}

/// Radarr's `HardcodeSubsSpecification`: hardcoded subtitles only when
/// allowed or whitelisted.
fn hardcoded_subs(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let subs = subject
        .hardcoded_subs
        .filter(|subs| !subs.trim().is_empty())?;
    if facts.settings.allow_hardcoded_subs {
        return None;
    }
    let lower = subs.to_lowercase();
    let whitelisted = facts
        .settings
        .whitelisted_hardcoded_subs
        .split(',')
        .any(|term| !term.trim().is_empty() && lower.contains(&term.to_lowercase()));
    (!whitelisted).then(|| ("hardcodeSubtitles", format!("Hardcode subs found: {subs}")))
}

/// Radarr's `ToExtendedString` of languages: names joined by ", ".
fn language_names(ids: &[i32]) -> String {
    ids.iter()
        .map(|id| MovieLanguage::by_id(*id).map_or("Unknown", |language| language.name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Radarr's `LanguageSpecification`: the profile's language (or the
/// movie's original one) must be among the release's.
fn language(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let wanted = facts.profile_language;
    if wanted == MovieLanguage::ANY.id {
        return None;
    }
    if wanted == MovieLanguage::ORIGINAL.id {
        let original = facts.movie.original_language;
        return (!subject.languages.contains(&original)).then(|| {
            (
                "wantedLanguage",
                format!(
                    "Original Language ({}) is wanted, but found {}",
                    language_names(&[original]),
                    language_names(subject.languages)
                ),
            )
        });
    }
    (!subject.languages.contains(&wanted)).then(|| {
        (
            "wantedLanguage",
            format!(
                "{} is wanted, but found {}",
                language_names(&[wanted]),
                language_names(subject.languages)
            ),
        )
    })
}

/// Radarr's `MaximumSizeSpecification`.
fn maximum_size(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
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

/// Radarr's `MinimumAgeSpecification` (temporary): a usenet release
/// younger than the minimum age in minutes.
fn minimum_age(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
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

/// Radarr's `NotSampleSpecification`.
fn not_sample(subject: &MovieSubject<'_>) -> Option<Failure> {
    (subject.title.to_lowercase().contains("sample") && subject.size < SAMPLE_SIZE)
        .then(|| ("sample", "Sample".to_owned()))
}

/// Radarr's `ProtocolSpecification`: the delay profile allows the protocol.
fn protocol(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    if subject.usenet && !facts.usenet_enabled {
        return Some((
            "protocolDisabled",
            "Usenet is not enabled for this movie".to_owned(),
        ));
    }
    (!subject.usenet && !facts.torrent_enabled).then(|| {
        (
            "protocolDisabled",
            "Torrent is not enabled for this movie".to_owned(),
        )
    })
}

/// Radarr's `QualityAllowedByProfileSpecification`.
fn quality_allowed(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let index = facts.profile.index_of(subject.quality.quality.id, false);
    (!facts.profile.items[index.index].allowed).then(|| {
        (
            "qualityNotWanted",
            format!("{} is not wanted in profile", subject.quality.quality.name),
        )
    })
}

static DISC: LazyLock<[UpstreamRegex; 3]> = LazyLock::new(|| {
    [
        r"(?:dis[ck])(?:[-_. ]\d+[-_. ])(?:(?:(?:480|720|1080|2160)[ip]|)[-_. ])?(?:Blu\-?ray)",
        r"(?:(?:480|720|1080|2160)[ip]|)[-_. ](?:full)[-_. ](?:Blu\-?ray)",
        r"(?:\d?x?M?DVD-?[R59])(?:[ ._]|$)",
    ]
    .map(|pattern| UpstreamRegex::fixed(pattern, Options::IGNORE_CASE))
});

/// Radarr's `RawDiskSpecification` by title (no indexer here gives a
/// container, Radarr's other test).
fn raw_disk(subject: &MovieSubject<'_>) -> Option<Failure> {
    DISC.iter()
        .any(|regex| regex.is_match(subject.title))
        .then(|| ("raw", "Raw Bluray/DVD release".to_owned()))
}

/// Radarr's `ReleaseRestrictionsSpecification`: the movie's enabled
/// release profiles for its tags and the indexer.
fn release_restrictions(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let profiles: Vec<&ReleaseProfile> = facts
        .release_profiles
        .iter()
        .filter(|profile| profile.applies(&facts.movie.tags, subject.source.id))
        .collect();
    release_profile::restriction_rejection(&profiles, subject.title)
}

/// Radarr's `RepackSpecification`: a repack of the file's quality only
/// from the file's release group, and only when propers are upgraded.
fn repack(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    if !subject.quality.revision.is_repack
        || facts.settings.propers == ProperDownloadTypes::DoNotPrefer
    {
        return None;
    }
    let file = facts.file?;
    if !is_revision_upgrade(&file.quality, subject.quality) {
        return None;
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
    let Some(group) = subject
        .release_group
        .filter(|group| !group.trim().is_empty())
    else {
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

/// Radarr's `RequiredIndexerFlagsSpecification`: a Torznab indexer's
/// required flags, any one of them.
fn required_indexer_flags(subject: &MovieSubject<'_>) -> Option<Failure> {
    let required = subject.source.required_flags;
    if required.is_empty()
        || required
            .iter()
            .any(|flag| subject.indexer_flags & flag == *flag)
    {
        return None;
    }
    let all = required.iter().fold(0, |bits, flag| bits | flag);
    Some((
        "requiredFlags",
        format!(
            "None of the required indexer flags {} where found. Found flags: {}",
            flag_names(all),
            flag_names(subject.indexer_flags)
        ),
    ))
}

/// .NET's `[Flags]` `ToString()` of Radarr's `IndexerFlags`.
const FLAGS: [(i32, &str); 12] = [
    (1, "G_Freeleech"),
    (2, "G_Halfleech"),
    (4, "G_DoubleUpload"),
    (8, "PTP_Golden"),
    (16, "PTP_Approved"),
    (32, "G_Internal"),
    (64, "AHD_Internal"),
    (128, "G_Scene"),
    (256, "G_Freeleech75"),
    (512, "G_Freeleech25"),
    (1024, "AHD_UserRelease"),
    (2048, "Nuked"),
];

/// Radarr's `IndexerFlags` as `ToString()` writes them: names joined by
/// ", ", `0` for none, the number when no name fits.
pub(crate) fn flag_names(bits: i32) -> String {
    if bits == 0 {
        return "0".to_owned();
    }
    let names: Vec<&str> = FLAGS
        .iter()
        .filter(|(bit, _)| bits & bit == *bit)
        .map(|(_, name)| *name)
        .collect();
    if names.is_empty() {
        bits.to_string()
    } else {
        names.join(", ")
    }
}

/// The reverse, as `Enum.TryParse` reads history data: a number, or names
/// separated by commas (case ignored); 0 for anything else.
pub(crate) fn flag_bits(text: &str) -> i32 {
    if let Ok(bits) = text.trim().parse() {
        return bits;
    }
    let mut bits = 0;
    for name in text.split(',').map(str::trim) {
        match FLAGS
            .iter()
            .find(|(_, known)| known.eq_ignore_ascii_case(name))
        {
            Some((bit, _)) => bits |= bit,
            None => return 0,
        }
    }
    bits
}

/// Radarr's `RetentionSpecification`: usenet older than the retention days.
fn retention(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let retention = facts.settings.indexer.retention;
    let age = (subject.now - subject.publish_date).num_days();
    (subject.usenet && retention > 0 && age > i64::from(retention))
        .then(|| ("maximumAge", "Older than configured retention".to_owned()))
}

/// Radarr's `RssSync/AvailabilitySpecification`: not for searches the user
/// started.
fn availability(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    if subject.user_invoked() {
        return None;
    }
    let delay = facts.settings.availability_delay;
    (!facts.movie.is_available(delay, subject.now)).then(|| {
        (
            "availability",
            format!(
                "Movie {} will only be considered available {delay} days after {}",
                movie_name(facts.movie),
                facts.movie.minimum_availability.name()
            ),
        )
    })
}

/// Radarr's `Movie.ToString()`: `[Title (2008)][tt0123456, 1234]`.
fn movie_name(movie: &MovieFacts) -> String {
    format!(
        "[{} ({})][{}, {}]",
        movie.title,
        movie.year,
        movie.imdb_id.as_deref().unwrap_or_default(),
        movie.tmdb_id
    )
}

/// Radarr's `RssSync/IndexerTagSpecification`: an indexer with tags only
/// for movies with one of them. In every mode, as Radarr.
fn indexer_tag(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let tags = subject.source.tags;
    (subject.source.id != 0
        && !tags.is_empty()
        && !tags.iter().any(|tag| facts.movie.tags.contains(tag)))
    .then(|| {
        (
            "noMatchingTag",
            "Movie tags do not match any of the indexer tags".to_owned(),
        )
    })
}

/// Radarr's `RssSync/MonitoredMovieSpecification`: not for searches the
/// user started.
fn monitored_movie(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    (!subject.user_invoked() && !facts.movie.monitored)
        .then(|| ("movieNotMonitored", "Movie is not monitored".to_owned()))
}

/// Radarr's `RssSync/ProperSpecification`: in RSS only, a proper of the
/// file's quality when propers are upgraded and the file is under a week
/// old.
fn proper(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    if subject.mode != Mode::Rss || facts.settings.propers == ProperDownloadTypes::DoNotPrefer {
        return None;
    }
    let file = facts.file?;
    if !is_revision_upgrade(&file.quality, subject.quality) {
        return None;
    }
    if facts.settings.propers == ProperDownloadTypes::DoNotUpgrade {
        return Some((
            "propersDisabled",
            "Proper downloading is disabled".to_owned(),
        ));
    }
    let today = subject.now.date_naive();
    (file.date_added.date_naive() < today - Duration::days(7))
        .then(|| ("properForOldFile", "Proper for old file".to_owned()))
}

/// Radarr's `Search/MovieSpecification`: a search's release must be of
/// the movie searched for.
fn wrong_movie(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let searched = subject.searched_movie?;
    (searched != facts.movie.id).then(|| ("wrongMovie", "Wrong movie".to_owned()))
}

/// Radarr's `TorrentSeedingSpecification`.
fn torrent_seeding(subject: &MovieSubject<'_>) -> Option<Failure> {
    let minimum = subject.source.minimum_seeders?;
    let seeders = subject.seeders?;
    (!subject.usenet && subject.source.id != 0 && seeders < minimum).then(|| {
        (
            "minimumSeeders",
            format!("Not enough seeders: {seeders}. Minimum seeders: {minimum}"),
        )
    })
}

/// Radarr's `UpgradeAllowedSpecification`.
fn upgrade_allowed(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let file = facts.file?;
    (!facts
        .profile
        .is_upgrade_allowed(file_scored(file), release_scored(subject)))
    .then(|| {
        (
            "qualityUpgradesDisabled",
            "Existing file and the Quality profile does not allow upgrades".to_owned(),
        )
    })
}

/// Radarr's `UpgradeDiskSpecification`: the release must upgrade the file.
fn upgrade_disk(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let file = facts.file?;
    let profile = facts.profile;
    if !profile.cutoff_not_met(file_scored(file), Some(subject.quality)) {
        return Some((
            "diskCutoffMet",
            format!(
                "Existing file meets cutoff: {} [{}]",
                profile.effective_cutoff_label(),
                file.format_names.join(", ")
            ),
        ));
    }
    let rejection = profile
        .is_upgradable(
            file_scored(file),
            release_scored(subject),
            facts.settings.propers,
        )
        .err()?;
    Some(match rejection {
        UpgradeRejection::BetterQuality => (
            "diskHigherPreference",
            format!(
                "Existing file on disk is of equal or higher preference: {}",
                quality_label(&file.quality)
            ),
        ),
        UpgradeRejection::BetterRevision => (
            "diskHigherRevision",
            format!(
                "Existing file on disk is of equal or higher revision: {}",
                revision_label(&file.quality.revision)
            ),
        ),
        UpgradeRejection::QualityCutoff => (
            "diskCutoffMet",
            format!(
                "Existing file on disk meets quality cutoff: {}",
                profile.cutoff_entry().label()
            ),
        ),
        UpgradeRejection::CustomFormatCutoff => (
            "diskCustomFormatCutoffMet",
            format!(
                "Existing file on disk meets Custom Format cutoff: {}",
                profile.cutoff_format_score
            ),
        ),
        UpgradeRejection::CustomFormatScore => (
            "diskCustomFormatScore",
            format!(
                "Existing file on disk has a equal or higher Custom Format score: {}",
                file.format_score
            ),
        ),
        UpgradeRejection::MinCustomFormatScore => (
            "diskCustomFormatScoreIncrement",
            format!(
                "Existing file on disk has Custom Format score within Custom Format score increment: {}",
                profile.min_upgrade_format_score
            ),
        ),
        UpgradeRejection::UpgradesNotAllowed => (
            "diskUpgradesNotAllowed",
            format!(
                "Existing file on disk and Quality Profile '{}' does not allow upgrades",
                profile.name
            ),
        ),
    })
}

/// Radarr's `AlreadyImportedSpecification` (completed download handling
/// is always on): with a file, the release of a grab imported at another
/// quality isn't grabbed again, by hash or by title.
fn already_imported(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    facts.file?;
    let grab = facts.imported_grab?;
    if !subject.usenet
        && let Some(hash) = subject.info_hash
        && grab.download_id.as_deref() == Some(hash.to_uppercase().as_str())
    {
        return Some((
            "alreadyImportedSameHash",
            "Has same torrent hash as a grabbed and imported release".to_owned(),
        ));
    }
    (subject.title.to_lowercase() == grab.title.to_lowercase()).then(|| {
        (
            "alreadyImportedSameName",
            "Has same release name as a grabbed and imported release".to_owned(),
        )
    })
}

/// Radarr's `DelaySpecification`: not for searches the user started. A
/// release waits out its protocol's delay unless it's a better revision of
/// the file, the profile's best quality or scored above the minimum (on the
/// preferred protocol), or the movie's oldest pending release has waited
/// longer.
fn delay(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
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
        && let Some(file) = facts.file
        && quality_profile
            .is_upgradable(
                file_scored(file),
                release_scored(subject),
                facts.settings.propers,
            )
            .is_ok()
        && is_revision_upgrade(&file.quality, subject.quality)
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

/// Radarr's `PendingSpecification`: a pushed release, or an automatic
/// search's, waits while the movie has one pending.
fn pending(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let rss = subject.mode == Mode::Rss && !subject.pushed;
    if rss || subject.user_invoked() || !facts.has_pending {
        return None;
    }
    Some((
        "minimumAgeDelayPushed",
        "Release containing at least one matching movie is already pending, delaying pushed release"
            .to_owned(),
    ))
}

/// Radarr's `BlocklistSpecification`.
fn blocklist(subject: &MovieSubject<'_>) -> Option<Failure> {
    subject
        .blocklisted
        .then(|| ("blocklisted", "Release is blocklisted".to_owned()))
}

/// Radarr's `HistorySpecification` (RSS only): a grab in the last 12 hours
/// stands for the download it started. Completed download handling is
/// always on, so older grabs don't count.
fn history(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    if subject.mode.is_search() {
        return None;
    }
    let event = facts.last_event.filter(|event| event.grabbed)?;
    if event.date <= subject.now - Duration::hours(12) {
        return None;
    }
    let profile = facts.profile;
    let label = quality_label(&event.quality);
    let recorded = Scored {
        quality: &event.quality,
        format_score: event.format_score,
    };
    if !profile.cutoff_not_met(recorded, Some(subject.quality)) {
        return Some((
            "historyRecentCutoffMet",
            format!("Recent grab event in history already meets cutoff: {label}"),
        ));
    }
    let rejection = profile
        .is_upgradable(recorded, release_scored(subject), facts.settings.propers)
        .err()?;
    Some(match rejection {
        UpgradeRejection::BetterQuality => (
            "historyHigherPreference",
            format!("Recent grab event in history is of equal or higher preference: {label}"),
        ),
        UpgradeRejection::BetterRevision => (
            "historyHigherRevision",
            format!(
                "Recent grab event in history is of equal or higher revision: {}",
                revision_label(&event.quality.revision)
            ),
        ),
        UpgradeRejection::QualityCutoff => (
            "historyCutoffMet",
            format!(
                "Recent grab event in history meets quality cutoff: {}",
                profile.cutoff_entry().label()
            ),
        ),
        UpgradeRejection::CustomFormatCutoff => (
            "historyCustomFormatCutoffMet",
            format!(
                "Recent grab event in history meets Custom Format cutoff: {}",
                profile.cutoff_format_score
            ),
        ),
        UpgradeRejection::CustomFormatScore => (
            "historyCustomFormatScore",
            format!(
                "Recent grab event in history has an equal or higher Custom Format score: {}",
                event.format_score
            ),
        ),
        UpgradeRejection::MinCustomFormatScore => (
            "historyCustomFormatScoreIncrement",
            format!(
                "Recent grab event in history has Custom Format score within Custom Format score increment: {}",
                profile.min_upgrade_format_score
            ),
        ),
        UpgradeRejection::UpgradesNotAllowed => (
            "historyUpgradesNotAllowed",
            format!(
                "Recent grab event in history and Quality Profile '{}' does not allow upgrades",
                profile.name
            ),
        ),
    })
}

/// Radarr's `QueueSpecification`: a download of the movie already in a
/// client at the cutoff, or not worse, keeps the release back.
fn queue(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
    let profile = facts.profile;
    for queued in facts.queued.iter().filter(|queued| !queued.failed_pending) {
        let label = quality_label(&queued.quality);
        let recorded = Scored {
            quality: &queued.quality,
            format_score: queued.format_score,
        };
        if !profile.cutoff_not_met(recorded, Some(subject.quality)) {
            return Some((
                "queueCutoffMet",
                format!("Quality for release in queue already meets cutoff: {label}"),
            ));
        }
        let failure = match profile.is_upgradable(
            recorded,
            release_scored(subject),
            facts.settings.propers,
        ) {
            Ok(()) => None,
            Err(UpgradeRejection::BetterQuality) => Some((
                "queueHigherPreference",
                format!("Release in queue is of equal or higher preference: {label}"),
            )),
            Err(UpgradeRejection::BetterRevision) => Some((
                "queueHigherRevision",
                format!(
                    "Release in queue is of equal or higher revision: {}",
                    revision_label(&queued.quality.revision)
                ),
            )),
            Err(UpgradeRejection::QualityCutoff) => Some((
                "queueCutoffMet",
                format!(
                    "Release in queue meets quality cutoff: {}",
                    profile.cutoff_entry().label()
                ),
            )),
            Err(UpgradeRejection::CustomFormatCutoff) => Some((
                "queueCustomFormatCutoffMet",
                format!(
                    "Release in queue meets Custom Format cutoff: {}",
                    profile.cutoff_format_score
                ),
            )),
            Err(UpgradeRejection::CustomFormatScore) => Some((
                "queueCustomFormatScore",
                format!(
                    "Release in queue has an equal or higher Custom Format score: {}",
                    queued.format_score
                ),
            )),
            Err(UpgradeRejection::MinCustomFormatScore) => Some((
                "queueCustomFormatScoreIncrement",
                format!(
                    "Release in queue has Custom Format score within Custom Format score increment: {}",
                    profile.min_upgrade_format_score
                ),
            )),
            Err(UpgradeRejection::UpgradesNotAllowed) => Some((
                "queueUpgradesNotAllowed",
                format!(
                    "Release in queue and Quality Profile '{}' does not allow upgrades",
                    profile.name
                ),
            )),
        };
        if failure.is_some() {
            return failure;
        }
        if is_revision_upgrade(&queued.quality, subject.quality)
            && facts.settings.propers == ProperDownloadTypes::DoNotUpgrade
        {
            return Some((
                "queuePropersDisabled",
                "Proper downloading is disabled".to_owned(),
            ));
        }
    }
    None
}

/// Radarr's `FreeSpaceSpecification`.
fn free_space(facts: &JudgeFacts<'_>, subject: &MovieSubject<'_>) -> Option<Failure> {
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
    use denkeeper_parser::movie_quality::MovieQuality as Q;
    use denkeeper_parser::quality::Revision;
    use denkeeper_profiles::movie_profiles::{
        as_quality, as_quality_profile, movie_default_profile,
    };

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap()
    }

    fn movie() -> MovieFacts {
        MovieFacts {
            id: 1,
            tmdb_id: 603,
            imdb_id: Some("tt0133093".to_owned()),
            title: "The Movie".to_owned(),
            year: 2020,
            monitored: true,
            minimum_availability: Availability::Released,
            in_cinemas: Some(now() - Duration::days(200)),
            physical_release: Some(now() - Duration::days(10)),
            digital_release: None,
            runtime: 30,
            original_language: 1,
            tags: Vec::new(),
        }
    }

    /// Radarr's fixture definitions: SDTV 2 to 10 MB a minute.
    fn profile(cutoff: Q, allowed: &[Q], upgrades: bool) -> QualityProfile {
        let default = movie_default_profile("HD", cutoff, allowed);
        let sizes = |id: i32| {
            if id == Q::SDTV.id {
                (Some(2.0), Some(10.0), None)
            } else {
                (None, None, None)
            }
        };
        as_quality_profile(
            1,
            "HD",
            upgrades,
            default.cutoff,
            &default.items,
            (0, 0, 1),
            &[],
            &sizes,
        )
    }

    fn model(quality: Q, version: i32, repack: bool) -> QualityModel {
        QualityModel {
            quality: as_quality(quality),
            revision: Revision {
                version,
                is_repack: repack,
                ..Revision::default()
            },
            ..QualityModel::default()
        }
    }

    struct Case {
        movie: MovieFacts,
        profile: QualityProfile,
        language: i32,
        file: Option<MovieFileFacts>,
        settings: MovieDecisionSettings,
        mode: Mode,
        title: String,
        size: i64,
        quality: QualityModel,
        group: Option<String>,
        subs: Option<String>,
        languages: Vec<i32>,
        flags: i32,
        required_flags: Vec<i32>,
        last_event: Option<LastMovieEvent>,
        blocklisted: bool,
        delay: DelayProfile,
        oldest_pending: Option<DateTime<Utc>>,
        has_pending: bool,
        imported_grab: Option<ImportedGrab>,
        queued: Vec<QueuedMovie>,
        pushed: bool,
        age_hours: i64,
        info_hash: Option<String>,
    }

    impl Case {
        fn new() -> Self {
            Self {
                movie: movie(),
                profile: profile(Q::BLURAY_1080P, &Q::ALL, true),
                language: -1,
                file: None,
                settings: MovieDecisionSettings::default(),
                mode: Mode::Rss,
                title: "The.Movie.2020.1080p.BluRay.x264-GROUP".to_owned(),
                size: 0,
                quality: model(Q::SDTV, 1, false),
                group: Some("GROUP".to_owned()),
                subs: None,
                languages: vec![1],
                flags: 0,
                required_flags: Vec::new(),
                last_event: None,
                blocklisted: false,
                delay: no_delay(),
                oldest_pending: None,
                has_pending: false,
                imported_grab: None,
                queued: Vec::new(),
                pushed: false,
                age_hours: 0,
                info_hash: None,
            }
        }

        fn rejections(&self) -> Vec<&'static str> {
            self.failures()
                .into_iter()
                .map(|(reason, _)| reason)
                .collect()
        }

        fn failures(&self) -> Vec<Failure> {
            let source = MovieSourceFacts {
                id: 1,
                name: "Indexer",
                required_flags: &self.required_flags,
                ..MovieSourceFacts::default()
            };
            let facts = JudgeFacts {
                movie: &self.movie,
                profile: &self.profile,
                profile_language: self.language,
                file: self.file.as_ref(),
                usenet_enabled: true,
                torrent_enabled: true,
                release_profiles: &[],
                settings: &self.settings,
                free_space: None,
                last_event: self.last_event.as_ref(),
                delay: &self.delay,
                oldest_pending: self.oldest_pending,
                has_pending: self.has_pending,
                imported_grab: self.imported_grab.as_ref(),
                queued: &self.queued,
            };
            let subject = MovieSubject {
                mode: self.mode,
                searched_movie: None,
                title: &self.title,
                size: self.size,
                publish_date: now() - Duration::hours(self.age_hours),
                usenet: false,
                seeders: None,
                indexer_flags: self.flags,
                quality: &self.quality,
                release_group: self.group.as_deref(),
                hardcoded_subs: self.subs.as_deref(),
                languages: &self.languages,
                format_names: &[],
                format_score: 0,
                source: &source,
                blocklisted: self.blocklisted,
                pushed: self.pushed,
                info_hash: self.info_hash.as_deref(),
                now: now(),
            };
            let (mut permanent, temporary) = movie_rejections(&facts, &subject);
            permanent.extend(temporary);
            permanent
        }
    }

    #[test]
    fn sizes_are_judged_by_runtime() {
        // Radarr's AcceptableSizeSpecificationFixture.
        for (runtime, megabytes, accepted) in [
            (30, 50, false),
            (30, 250, true),
            (30, 500, false),
            (60, 100, false),
            (60, 500, true),
            (60, 1000, false),
            (0, 1000, true),
            (0, 200, false),
            (30, 0, true),
        ] {
            let mut case = Case::new();
            case.movie.runtime = runtime;
            case.size = megabytes * 1024 * 1024;
            let rejected = case
                .rejections()
                .iter()
                .any(|reason| reason.ends_with("Size"));
            assert_eq!(!rejected, accepted, "{runtime} min, {megabytes} MB");
        }
        let mut case = Case::new();
        case.size = 50 * 1024 * 1024;
        assert_eq!(
            case.failures()[0].1,
            "50.0 MB is smaller than minimum allowed 60.0 MB (for The Movie)"
        );
    }

    #[test]
    fn raw_discs_are_rejected_by_title() {
        // Radarr's RawDiskSpecificationFixture.
        for title in [
            "Series Title S02 Disc 1 1080i Blu-ray DTS-HD MA 2.0 AVC-TrollHD",
            "SERIES TITLE S02 1080P FULL BLURAY AVC DTS-HD MA 5 1",
            "Series.Title.S06.2016.DISC.3.BluRay.1080p.AVC.Atmos.TrueHD7.1-MTeam",
            "Someone.the.Entertainer.Presents.S01.NTSC.3xDVD9.MPEG-2.DD2.0",
            "Series.Title.S00.The.Christmas.Special.2011.PAL.DVD5.DD2.0",
            "Series.of.Desire.2000.S1_D01.NTSC.DVD5",
        ] {
            let mut case = Case::new();
            case.title = title.to_owned();
            assert_eq!(case.rejections(), ["raw"], "{title}");
        }
        for title in [
            "Series Title EP50 USLT NTSC DVDRemux DD2.0",
            "Series.Title.S01.NTSC.DVDRip.DD2.0.x264-PLAiD",
        ] {
            let mut case = Case::new();
            case.title = title.to_owned();
            assert!(case.rejections().is_empty(), "{title}");
        }
    }

    #[test]
    fn a_recent_grab_in_history_holds_off_rss() {
        let mut case = Case::new();
        case.quality = model(Q::BLURAY_720P, 1, false);
        let grab = |hours, quality| LastMovieEvent {
            grabbed: true,
            date: now() - Duration::hours(hours),
            quality: model(quality, 1, false),
            format_score: 0,
        };
        case.last_event = Some(grab(2, Q::BLURAY_1080P));
        assert_eq!(case.rejections(), ["historyRecentCutoffMet"]);
        assert_eq!(
            case.failures()[0].1,
            "Recent grab event in history already meets cutoff: Bluray-1080p v1"
        );
        case.last_event = Some(grab(2, Q::DVD));
        assert!(case.rejections().is_empty(), "an upgrade on the grab");
        // The same quality goes on to the formats: no better score.
        case.last_event = Some(grab(2, Q::BLURAY_720P));
        assert_eq!(case.rejections(), ["historyCustomFormatScore"]);
        case.last_event = Some(grab(13, Q::BLURAY_1080P));
        assert!(case.rejections().is_empty(), "older than 12 hours");
        case.last_event = Some(grab(2, Q::BLURAY_1080P));
        case.mode = Mode::Interactive;
        assert!(case.rejections().is_empty(), "searches skip it");
    }

    /// Delay profile 1 as created: no delay, usenet preferred.
    pub(crate) fn no_delay() -> DelayProfile {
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

    #[test]
    fn the_delay_holds_a_release_until_its_age() {
        let mut case = Case::new();
        case.delay.torrent_delay = 120;
        case.age_hours = 1;
        assert_eq!(case.rejections(), ["minimumAgeDelay"]);
        assert_eq!(case.failures()[0].1, "Waiting for better quality release");
        case.age_hours = 3;
        assert!(case.rejections().is_empty(), "old enough");
        case.age_hours = 1;
        case.oldest_pending = Some(now() - Duration::hours(3));
        assert!(case.rejections().is_empty(), "the oldest pending waited");
        case.oldest_pending = None;
        case.mode = Mode::Interactive;
        assert!(case.rejections().is_empty(), "the user searched");
        case.mode = Mode::Rss;
        case.delay.preferred_protocol = "torrent".to_owned();
        case.delay.bypass_if_highest_quality = true;
        let best = case.profile.last_allowed_quality().unwrap().id;
        case.quality = model(Q::find_by_id(best).unwrap(), 1, false);
        assert!(
            case.rejections().is_empty(),
            "the profile's best on the preferred protocol"
        );
    }

    #[test]
    fn a_push_waits_for_the_movies_pending_release() {
        let mut case = Case::new();
        case.has_pending = true;
        assert!(case.rejections().is_empty(), "RSS sync doesn't");
        case.pushed = true;
        assert_eq!(case.rejections(), ["minimumAgeDelayPushed"]);
        case.pushed = false;
        case.mode = Mode::Search {
            monitored_only: true,
            user_invoked: false,
        };
        assert_eq!(case.rejections(), ["minimumAgeDelayPushed"]);
        case.mode = Mode::Interactive;
        assert!(case.rejections().is_empty());
    }

    #[test]
    fn an_imported_grab_is_not_grabbed_again() {
        let mut case = Case::new();
        case.quality = model(Q::BLURAY_1080P, 2, false);
        case.imported_grab = Some(ImportedGrab {
            title: case.title.to_uppercase(),
            download_id: Some("ABCDEF".to_owned()),
        });
        assert!(case.rejections().is_empty(), "no file, no check");
        case.file = Some(MovieFileFacts {
            quality: model(Q::BLURAY_1080P, 1, false),
            format_names: Vec::new(),
            format_score: 0,
            release_group: None,
            date_added: now(),
        });
        assert!(
            case.rejections().contains(&"alreadyImportedSameName"),
            "{:?}",
            case.rejections()
        );
        case.title = "Another.Name.2020.1080p.BluRay.x264-GROUP".to_owned();
        case.info_hash = Some("abcdef".to_owned());
        assert!(case.rejections().contains(&"alreadyImportedSameHash"));
    }

    #[test]
    fn a_queued_download_keeps_a_release_back() {
        let mut case = Case::new();
        case.quality = model(Q::HDTV_720P, 1, false);
        case.queued = vec![QueuedMovie {
            quality: model(Q::HDTV_720P, 1, false),
            format_score: 0,
            failed_pending: false,
        }];
        assert_eq!(
            case.rejections(),
            ["queueCustomFormatScore"],
            "equal quality"
        );
        case.queued[0].quality = model(Q::BLURAY_720P, 1, false);
        assert_eq!(case.rejections(), ["queueHigherPreference"]);
        case.queued[0].quality = model(Q::BLURAY_1080P, 1, false);
        assert_eq!(case.rejections(), ["queueCutoffMet"]);
        assert_eq!(
            case.failures()[0].1,
            "Quality for release in queue already meets cutoff: Bluray-1080p v1"
        );
        case.queued[0].failed_pending = true;
        assert!(case.rejections().is_empty(), "failed, awaiting handling");
        case.queued[0] = QueuedMovie {
            quality: model(Q::HDTV_720P, 1, false),
            format_score: 0,
            failed_pending: false,
        };
        case.quality = model(Q::BLURAY_1080P, 1, false);
        assert!(case.rejections().is_empty(), "an upgrade of the queued");
    }

    #[test]
    fn a_blocklisted_release_is_rejected() {
        let mut case = Case::new();
        case.blocklisted = true;
        assert_eq!(case.rejections(), ["blocklisted"]);
        assert_eq!(case.failures()[0].1, "Release is blocklisted");
    }

    #[test]
    fn indexer_flags_read_back_from_history_data() {
        assert_eq!(flag_bits(&flag_names(32 | 128)), 160);
        assert_eq!(flag_bits("0"), 0);
        assert_eq!(flag_bits("g_freeleech"), 1);
        assert_eq!(flag_bits("Nothing"), 0);
    }

    #[test]
    fn availability_follows_the_minimum_and_the_delay() {
        let mut case = Case::new();
        assert!(case.rejections().is_empty());
        case.settings.availability_delay = 11;
        assert_eq!(
            case.failures(),
            [(
                "availability",
                "Movie [The Movie (2020)][tt0133093, 603] will only be considered available 11 days after Released".to_owned()
            )]
        );
        case.mode = Mode::Interactive;
        assert!(case.rejections().is_empty(), "a user's search skips it");
        let mut case = Case::new();
        case.movie.minimum_availability = Availability::InCinemas;
        case.movie.in_cinemas = Some(now() + Duration::days(1));
        assert_eq!(case.rejections(), ["availability"]);
        case.movie.minimum_availability = Availability::Announced;
        assert!(case.rejections().is_empty());
        let mut case = Case::new();
        case.movie.physical_release = None;
        assert_eq!(
            case.rejections(),
            Vec::<&str>::new(),
            "90 days after cinemas"
        );
        case.movie.in_cinemas = None;
        assert_eq!(case.rejections(), ["availability"], "no date: never");
        let mut case = Case::new();
        case.movie.monitored = false;
        assert_eq!(case.rejections(), ["movieNotMonitored"]);
    }

    #[test]
    fn languages_hardcoded_subs_and_flags() {
        let mut case = Case::new();
        case.language = 2;
        assert_eq!(case.failures()[0].1, "French is wanted, but found English");
        case.language = -2;
        assert!(case.rejections().is_empty(), "the original, English");
        case.languages = vec![2];
        assert_eq!(
            case.failures()[0].1,
            "Original Language (English) is wanted, but found French"
        );
        let mut case = Case::new();
        case.subs = Some("KORSUBS".to_owned());
        assert_eq!(case.failures()[0].1, "Hardcode subs found: KORSUBS");
        case.settings.whitelisted_hardcoded_subs = "nlsub, korsub".to_owned();
        assert_eq!(
            case.rejections(),
            ["hardcodeSubtitles"],
            "' korsub' doesn't match"
        );
        case.settings.whitelisted_hardcoded_subs = "nlsub,korsub".to_owned();
        assert!(case.rejections().is_empty());
        let mut case = Case::new();
        case.required_flags = vec![1, 8];
        case.flags = 2;
        assert_eq!(
            case.failures()[0].1,
            "None of the required indexer flags G_Freeleech, PTP_Golden where found. Found flags: G_Halfleech"
        );
        case.flags = 8 | 2;
        assert!(case.rejections().is_empty());
    }

    fn file(quality: Q, group: Option<&str>) -> MovieFileFacts {
        MovieFileFacts {
            quality: model(quality, 1, false),
            format_names: Vec::new(),
            format_score: 0,
            release_group: group.map(str::to_owned),
            date_added: now() - Duration::days(1),
        }
    }

    #[test]
    fn repacks_need_the_files_release_group() {
        // Radarr's RepackSpecificationFixture.
        let mut case = Case::new();
        case.profile = profile(Q::BLURAY_1080P, &[Q::WEBDL_720P, Q::BLURAY_1080P], true);
        case.quality = model(Q::WEBDL_720P, 2, true);
        case.title = "The.Movie.2020.720p.WEB-DL.REPACK-GROUP".to_owned();
        assert!(case.rejections().is_empty(), "no file");
        case.file = Some(file(Q::WEBDL_720P, Some("GROUP")));
        assert!(case.rejections().is_empty(), "the file's group");
        case.group = Some("OTHER".to_owned());
        assert_eq!(case.rejections(), ["repackReleaseGroupDoesNotMatch"]);
        case.file = Some(file(Q::WEBDL_720P, None));
        assert_eq!(case.rejections(), ["repackUnknownReleaseGroup"]);
        case.settings.propers = ProperDownloadTypes::DoNotPrefer;
        assert!(
            case.rejections().is_empty(),
            "repacks not preferred: no repack check, and v2 still ranks above v1"
        );
        let mut case = Case::new();
        case.profile = profile(Q::BLURAY_1080P, &[Q::WEBDL_720P, Q::BLURAY_1080P], true);
        case.quality = model(Q::WEBDL_720P, 2, true);
        case.file = Some(file(Q::WEBDL_720P, Some("GROUP")));
        case.settings.propers = ProperDownloadTypes::DoNotUpgrade;
        assert_eq!(
            case.rejections(),
            ["repackDisabled", "propersDisabled"],
            "in RSS Radarr's proper check fires too"
        );
    }

    #[test]
    fn the_file_must_be_upgraded() {
        let mut case = Case::new();
        case.profile = profile(
            Q::WEBDL_720P,
            &[Q::SDTV, Q::WEBDL_720P, Q::BLURAY_1080P],
            true,
        );
        case.quality = model(Q::BLURAY_1080P, 1, false);
        case.file = Some(file(Q::WEBDL_720P, None));
        assert_eq!(
            case.failures(),
            [(
                "diskCutoffMet",
                "Existing file meets cutoff: WEB 720p (WEBDL-720p, WEBRip-720p) []".to_owned()
            )]
        );
        case.file = Some(file(Q::SDTV, None));
        assert!(case.rejections().is_empty());
        case.profile.upgrade_allowed = false;
        assert_eq!(
            case.rejections(),
            ["qualityUpgradesDisabled", "diskCutoffMet"]
        );
        let mut case = Case::new();
        case.quality = model(Q::SDTV, 1, false);
        case.file = Some(file(Q::WEBDL_720P, None));
        assert_eq!(
            case.failures()[0].1,
            "Existing file on disk is of equal or higher preference: WEBDL-720p v1"
        );
    }
}

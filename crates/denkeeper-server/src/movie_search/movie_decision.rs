//! Radarr's `DownloadDecisionMaker` for one release and a movie it was
//! matched to, and its `DownloadDecisionComparer` ordering (D133). Pure:
//! the caller parses, matches and loads what is judged.

use std::cmp::Ordering;

use chrono::{DateTime, Utc};
use denkeeper_db::movies::{MovieBlocklistRow, MovieFileRow, MoviePendingRelease};
use denkeeper_db::profiles::DelayProfile;
use denkeeper_indexers::{DownloadProtocol, ReleaseInfo};
use denkeeper_matching::find_movie::MovieMatchType;
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_parser::movie_quality_parser::MovieQualityModel;
use denkeeper_parser::movie_title_parser::{parse_movie_title, simplify_release_title};
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;
use denkeeper_parser::quality::Revision;
use denkeeper_profiles::custom_format::{CustomFormat, FormatInput};
use denkeeper_profiles::quality_profile::QualityProfile;
use denkeeper_profiles::release_profile::ReleaseProfile;
use denkeeper_profiles::upgradable::ProperDownloadTypes;

use crate::movie_search::movie_languages::{LanguageMovie, release_languages};
use crate::movie_search::movie_specs::{
    ImportedGrab, JudgeFacts, LastMovieEvent, MovieDecisionSettings, MovieFacts, MovieFileFacts,
    MovieSourceFacts, MovieSubject, QueuedMovie, movie_rejections,
};
use crate::search::release_comparer::{Recorded, blocklisted};
use crate::search::release_search::{Rejection, age_score, log10_rounded};
use crate::search::release_specs::{FreeSpace, Mode};
use crate::search::series_judge::formats_of;

/// A movie with what its releases are judged against.
#[derive(Debug, Clone)]
pub struct MovieJudge {
    pub movie: MovieFacts,
    /// The movie's profile in the shared shape, with its definitions' sizes.
    pub profile: QualityProfile,
    /// The profile's language (Radarr id; -1 any, -2 original).
    pub profile_language: i32,
    /// The movies' custom formats.
    pub formats: Vec<CustomFormat>,
    pub file: Option<MovieFileFacts>,
    /// The movie's delay profile: protocols allowed and preferred.
    pub usenet_enabled: bool,
    pub torrent_enabled: bool,
    pub preferred_protocol: DownloadProtocol,
    pub release_profiles: Vec<ReleaseProfile>,
    pub free_space: Option<FreeSpace>,
    pub blocklist: Vec<MovieBlocklistRow>,
    pub last_event: Option<LastMovieEvent>,
    /// The delay profile for the movie's tags.
    pub delay: DelayProfile,
    /// The movie's pending releases.
    pub pending: Vec<MoviePendingRelease>,
    pub imported_grab: Option<ImportedGrab>,
    /// The movie's downloads in the clients (D138).
    pub queued: Vec<QueuedMovie>,
}

impl MovieJudge {
    /// Radarr's `BlocklistService.Blocklisted` over the movie's rows (D136).
    #[must_use]
    pub fn blocklisted(&self, release: &ReleaseInfo, indexer: &str) -> bool {
        blocklisted(
            self.blocklist.iter().map(|row| Recorded {
                title: &row.source_title,
                protocol: &row.protocol,
                indexer: row.indexer.as_deref(),
                published_date: row.published_date,
                size: row.size.unwrap_or(0),
                torrent_info_hash: row.torrent_info_hash.as_deref(),
            }),
            release,
            indexer,
        )
    }

    /// [`recorded_formats`] for this movie.
    #[must_use]
    pub fn recorded_formats(
        &self,
        title: &str,
        quality: MovieQualityModel,
        languages: &[i32],
        size: i64,
        indexer_flags: i32,
        indexer: Option<&str>,
    ) -> (Vec<(i32, String)>, i32) {
        recorded_formats(
            &self.profile,
            &self.formats,
            &self.movie,
            &Recording {
                title,
                quality,
                languages,
                size,
                indexer_flags,
                indexer,
            },
        )
    }
}

/// A recorded release (a history or blocklist row), as Radarr's
/// `ParseCustomFormat` reads it.
#[derive(Debug, Clone, Copy)]
pub struct Recording<'a> {
    pub title: &'a str,
    pub quality: MovieQualityModel,
    /// Radarr ids.
    pub languages: &'a [i32],
    /// Bytes; 0 when unknown.
    pub size: i64,
    /// Radarr's bits.
    pub indexer_flags: i32,
    /// The indexer it came from, when known (D191).
    pub indexer: Option<&'a str>,
}

/// Radarr's `ParseCustomFormat` for a recorded release: the title parsed
/// for its group and edition, with the recorded quality, languages, size
/// and flags and the movie's year. The formats (id, name) and their score
/// in `profile`.
#[must_use]
pub fn recorded_formats(
    profile: &QualityProfile,
    formats: &[CustomFormat],
    movie: &MovieFacts,
    recording: &Recording<'_>,
) -> (Vec<(i32, String)>, i32) {
    let title = recording.title;
    let mut parsed = parse_movie_title(title, false).unwrap_or_else(|| ParsedMovieInfo {
        movie_titles: vec![movie.title.clone()],
        original_title: title.to_owned(),
        release_title: title.to_owned(),
        simple_release_title: simplify_release_title(title),
        quality: recording.quality,
        release_group: None,
        release_hash: String::new(),
        edition: String::new(),
        year: 0,
        imdb_id: String::new(),
        tmdb_id: 0,
        hardcoded_subs: None,
        languages: Vec::new(),
    });
    parsed.quality = recording.quality;
    parsed.year = movie.year;
    let mut input = FormatInput::from_movie(
        &parsed,
        recording.size,
        recording.languages,
        Some(movie.year),
        Some(movie.original_language),
    );
    input.indexer_flags = recording.indexer_flags;
    input.indexer = recording.indexer;
    formats_of(profile, formats, &input)
}

/// Radarr's `ParseCustomFormat` for a movie file: its scene name, else its
/// original file's name, else its own name as the simple release title;
/// its own name as the file name; the file's quality, languages, group,
/// edition, size and flags; the movie's year. The formats (id, name) and
/// their score in `profile`.
#[must_use]
pub fn file_formats(
    profile: &QualityProfile,
    formats: &[CustomFormat],
    movie: &MovieFacts,
    file: &MovieFileRow,
) -> (Vec<(i32, String)>, i32) {
    let name = |path: &str| {
        path.rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    let release_title = file
        .scene_name
        .clone()
        .filter(|scene| !scene.trim().is_empty())
        .or_else(|| {
            file.original_file_path
                .as_deref()
                .filter(|path| !path.trim().is_empty())
                .map(name)
        })
        .unwrap_or_else(|| name(&file.relative_path));
    let quality = stored_quality(
        file.quality_id,
        file.revision_version,
        file.revision_real,
        file.revision_is_repack,
    );
    let parsed = ParsedMovieInfo {
        movie_titles: vec![movie.title.clone()],
        original_title: String::new(),
        release_title: String::new(),
        simple_release_title: simplify_release_title(&release_title),
        quality,
        release_group: file.release_group.clone(),
        release_hash: String::new(),
        edition: file.edition.clone().unwrap_or_default(),
        year: movie.year,
        imdb_id: String::new(),
        tmdb_id: 0,
        hardcoded_subs: None,
        languages: Vec::new(),
    };
    let file_name = name(&file.relative_path);
    let mut input = FormatInput::from_movie(
        &parsed,
        file.size,
        &file.languages,
        Some(movie.year),
        Some(movie.original_language),
    );
    input.filename = Some(&file_name);
    input.indexer_flags = file.indexer_flags;
    input.indexer = file.indexer.as_deref();
    formats_of(profile, formats, &input)
}

/// A stored quality id and revision as Radarr's `QualityModel`; an unknown
/// id is Unknown.
#[must_use]
pub fn stored_quality(id: i32, version: i16, real: i16, is_repack: bool) -> MovieQualityModel {
    MovieQualityModel {
        quality: MovieQuality::find_by_id(id).unwrap_or(MovieQuality::UNKNOWN),
        revision: Revision {
            version: i32::from(version),
            real: i32::from(real),
            is_repack,
        },
        ..MovieQualityModel::default()
    }
}

/// The indexer a release came from.
#[derive(Debug, Clone, Default)]
pub struct MovieSource {
    /// 0 for a pushed release of no indexer.
    pub id: i32,
    pub name: String,
    pub priority: i32,
    pub tags: Vec<i32>,
    /// Torznab only.
    pub minimum_seeders: Option<i32>,
    /// Torznab only: `IndexerFlags` bits, any of which must be set.
    pub required_flags: Vec<i32>,
    /// Radarr language ids the indexer gives "multi" releases.
    pub multi_languages: Vec<i32>,
    pub blocked_till: Option<DateTime<Utc>>,
}

/// How releases are being decided on.
#[derive(Debug, Clone)]
pub struct MovieContext {
    pub mode: Mode,
    /// The searched movie; `None` for RSS.
    pub searched_movie: Option<i32>,
    /// A release pushed through the API (Radarr's message differs).
    pub pushed: bool,
    pub settings: MovieDecisionSettings,
    pub now: DateTime<Utc>,
}

/// One release and what was made of it (Radarr's `DownloadDecision`
/// around a `RemoteMovie`).
#[derive(Debug, Clone)]
pub struct MovieDecision {
    pub release: ReleaseInfo,
    pub source: MovieSource,
    pub parsed: Option<ParsedMovieInfo>,
    pub movie_id: Option<i32>,
    /// How the movie was found (Radarr's `MovieMatchType`), set by the
    /// caller that matched it; `None` for unknown.
    pub match_type: Option<MovieMatchType>,
    /// Radarr language ids, as aggregated.
    pub languages: Vec<i32>,
    /// (id, name), by name.
    pub custom_formats: Vec<(i32, String)>,
    pub custom_format_score: i32,
    pub rejections: Vec<Rejection>,
    /// Radarr's `qualityWeight`: the profile's index ×100, then `REAL` ×10
    /// and the version.
    pub quality_weight: i32,
    ranking: MovieRanking,
}

/// What the comparer reads beyond the release.
#[derive(Debug, Clone, Copy, Default)]
struct MovieRanking {
    quality_index: usize,
    preferred_protocol: bool,
    /// Bytes for the runtime at the quality's preferred size, when known.
    preferred_size: Option<i64>,
    compare_revisions: bool,
    flag_score: Option<i32>,
}

impl MovieDecision {
    #[must_use]
    pub fn approved(&self) -> bool {
        self.rejections.is_empty()
    }

    #[must_use]
    pub fn temporarily_rejected(&self) -> bool {
        !self.rejections.is_empty() && self.rejections.iter().all(|rejection| rejection.temporary)
    }
}

fn rejection(reason: &'static str, message: String, temporary: bool) -> Rejection {
    Rejection {
        reason,
        message,
        temporary,
    }
}

/// Radarr's decision for `release`: `parsed` is what its title parsed to
/// (`None` or without a title when it didn't), `judge` the movie it was
/// matched to. `None` where Radarr makes no decision: an unparsable
/// release in RSS.
#[must_use]
pub fn decide_movie(
    release: ReleaseInfo,
    source: MovieSource,
    parsed: Option<ParsedMovieInfo>,
    judge: Option<&MovieJudge>,
    context: &MovieContext,
) -> Option<MovieDecision> {
    let mut decision = MovieDecision {
        release,
        source,
        parsed: None,
        movie_id: None,
        match_type: None,
        languages: Vec::new(),
        custom_formats: Vec::new(),
        custom_format_score: 0,
        rejections: Vec::new(),
        quality_weight: 0,
        ranking: MovieRanking::default(),
    };
    let Some(parsed) = parsed.filter(|parsed| {
        parsed
            .movie_titles
            .first()
            .is_some_and(|title| !title.trim().is_empty())
    }) else {
        if !context.mode.is_search() {
            return None;
        }
        decision.languages =
            denkeeper_parser::movie_language_parser::parse_movie_languages(&decision.release.title)
                .iter()
                .map(|language| language.id)
                .collect();
        decision.rejections.push(rejection(
            "unableToParse",
            "Unable to parse release".to_owned(),
            false,
        ));
        return Some(decision);
    };
    let Some(judge) = judge else {
        decision.languages = release_languages(
            &parsed,
            &decision.release.title,
            &indexer_languages(&decision.release),
            &decision.source.multi_languages,
            None,
        );
        let message = if context.pushed {
            "Unknown Movie. Unable to match to existing movie in Library using release title."
        } else {
            "Unknown Movie. Unable to match to correct movie using release title."
        };
        decision
            .rejections
            .push(rejection("unknownMovie", message.to_owned(), false));
        decision.parsed = Some(parsed);
        return Some(decision);
    };
    decision.movie_id = Some(judge.movie.id);
    decision.languages = release_languages(
        &parsed,
        &decision.release.title,
        &indexer_languages(&decision.release),
        &decision.source.multi_languages,
        Some(LanguageMovie {
            title: &judge.movie.title,
            original_language: judge.movie.original_language,
        }),
    );
    let mut input = FormatInput::from_movie(
        &parsed,
        decision.release.size,
        &decision.languages,
        Some(judge.movie.year),
        Some(judge.movie.original_language),
    );
    let flags = decision.release.indexer_flags.radarr_bits();
    input.indexer_flags = flags;
    input.indexer = Some(decision.source.name.as_str()).filter(|name| !name.is_empty());
    let (custom_formats, custom_format_score) = formats_of(&judge.profile, &judge.formats, &input);
    let format_names: Vec<String> = custom_formats
        .iter()
        .map(|(_, name)| name.clone())
        .collect();
    let quality = denkeeper_profiles::movie_profiles::as_quality_model(&parsed.quality);
    let usenet = decision.release.protocol == DownloadProtocol::Usenet;
    let source_facts = MovieSourceFacts {
        id: decision.source.id,
        name: &decision.source.name,
        tags: &decision.source.tags,
        minimum_seeders: decision.source.minimum_seeders,
        required_flags: &decision.source.required_flags,
        blocked_till: decision.source.blocked_till,
    };
    let facts = JudgeFacts {
        movie: &judge.movie,
        profile: &judge.profile,
        profile_language: judge.profile_language,
        file: judge.file.as_ref(),
        usenet_enabled: judge.usenet_enabled,
        torrent_enabled: judge.torrent_enabled,
        release_profiles: &judge.release_profiles,
        settings: &context.settings,
        free_space: judge.free_space,
        last_event: judge.last_event.as_ref(),
        delay: &judge.delay,
        oldest_pending: judge
            .pending
            .iter()
            .map(|pending| pending.publish_date)
            .min(),
        has_pending: !judge.pending.is_empty(),
        imported_grab: judge.imported_grab.as_ref(),
        queued: &judge.queued,
    };
    let blocklisted = judge.blocklisted(&decision.release, &decision.source.name);
    let subject = MovieSubject {
        mode: context.mode,
        searched_movie: context.searched_movie,
        title: &decision.release.title,
        size: decision.release.size,
        publish_date: decision.release.publish_date,
        usenet,
        seeders: decision.release.seeders,
        indexer_flags: flags,
        quality: &quality,
        release_group: parsed.release_group.as_deref(),
        hardcoded_subs: parsed.hardcoded_subs.as_deref(),
        languages: &decision.languages,
        format_names: &format_names,
        format_score: custom_format_score,
        source: &source_facts,
        blocklisted,
        pushed: context.pushed,
        info_hash: decision
            .release
            .info_hash
            .as_deref()
            .filter(|hash| !hash.trim().is_empty()),
        now: context.now,
    };
    let (permanent, temporary) = movie_rejections(&facts, &subject);
    let mut rejections: Vec<Rejection> = permanent
        .into_iter()
        .map(|(reason, message)| rejection(reason, message, false))
        .collect();
    rejections.extend(
        temporary
            .into_iter()
            .map(|(reason, message)| rejection(reason, message, true)),
    );
    let quality_index = judge.profile.index_of(quality.quality.id, false).index;
    let ranking = MovieRanking {
        quality_index,
        preferred_protocol: decision.release.protocol == judge.preferred_protocol,
        preferred_size: preferred_size(judge, &quality),
        compare_revisions: context.settings.propers != ProperDownloadTypes::DoNotPrefer,
        flag_score: context
            .settings
            .prefer_indexer_flags
            .then(|| flag_score(flags)),
    };
    decision.quality_weight = i32::try_from(quality_index).unwrap_or(i32::MAX / 100) * 100
        + quality.revision.real * 10
        + quality.revision.version;
    decision.rejections = rejections;
    decision.custom_formats = custom_formats;
    decision.custom_format_score = custom_format_score;
    decision.ranking = ranking;
    decision.parsed = Some(parsed);
    Some(decision)
}

/// Radarr's decision when a release can't be processed (its catch in
/// `GetDecisions`): several movies fit the title (upstream's
/// `MultipleMoviesFoundException`).
#[must_use]
pub fn unprocessable(
    release: ReleaseInfo,
    source: MovieSource,
    parsed: ParsedMovieInfo,
) -> MovieDecision {
    MovieDecision {
        languages: parsed
            .languages
            .iter()
            .map(|language| language.id)
            .collect(),
        release,
        source,
        parsed: Some(parsed),
        movie_id: None,
        match_type: None,
        custom_formats: Vec::new(),
        custom_format_score: 0,
        rejections: vec![rejection(
            "error",
            "Unexpected error processing release".to_owned(),
            false,
        )],
        quality_weight: 0,
        ranking: MovieRanking::default(),
    }
}

/// The indexer's languages for the release, as Radarr ids.
fn indexer_languages(release: &ReleaseInfo) -> Vec<i32> {
    release.movie_languages.clone()
}

/// Bytes at the quality's preferred size for the movie's runtime; `None`
/// without a preferred size or a runtime (Radarr then prefers the
/// largest).
fn preferred_size(
    judge: &MovieJudge,
    quality: &denkeeper_parser::quality::QualityModel,
) -> Option<i64> {
    let preferred = judge.profile.sizes_for(quality.quality).preferred_size?;
    (judge.movie.runtime > 0).then(|| {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "at most a few GB per minute"
        )]
        let per_minute = (preferred * 1024.0 * 1024.0) as i64;
        per_minute * i64::from(judge.movie.runtime)
    })
}

/// Radarr's `ScoreFlags`: 2 for double upload, freeleech, PTP approved and
/// golden, internal; 1 for halfleech.
fn flag_score(flags: i32) -> i32 {
    [(4, 2), (1, 2), (16, 2), (8, 2), (32, 2), (2, 1)]
        .iter()
        .filter(|(bit, _)| flags & bit == *bit)
        .map(|(_, score)| score)
        .sum()
}

/// Radarr's `PrioritizeDecisionsForMovies`: per movie in order of
/// appearance, best first; releases of no movie after them in their order.
pub fn prioritize_movies(decisions: &mut [MovieDecision], now: DateTime<Utc>) {
    let mut order: Vec<i32> = Vec::new();
    for decision in decisions.iter() {
        if let Some(id) = decision.movie_id
            && !order.contains(&id)
        {
            order.push(id);
        }
    }
    let rank = |decision: &MovieDecision| match decision.movie_id {
        Some(id) => order.iter().position(|known| *known == id).unwrap_or(0),
        None => order.len(),
    };
    decisions.sort_by(|a, b| {
        rank(a).cmp(&rank(b)).then_with(|| {
            if a.movie_id.is_some() {
                compare_movie_decisions(b, a, now)
            } else {
                Ordering::Equal
            }
        })
    });
}

/// Radarr's `DownloadDecisionComparer` (greater is better): quality and
/// revision (unless propers aren't preferred), custom format score, the
/// preferred protocol, indexer priority (lower first), indexer flags when
/// preferred, seeders and peers for torrents, age for usenet, size near the
/// preferred one.
fn compare_movie_decisions(a: &MovieDecision, b: &MovieDecision, now: DateTime<Utc>) -> Ordering {
    let (x, y) = (&a.ranking, &b.ranking);
    let quality = || {
        let by_index = x.quality_index.cmp(&y.quality_index);
        // Both or neither: one ranked and one not must compare the same
        // way round, or the sort's order isn't total.
        if !(x.compare_revisions && y.compare_revisions) {
            return by_index;
        }
        by_index.then_with(|| {
            let revision = |decision: &MovieDecision| {
                decision
                    .parsed
                    .as_ref()
                    .map(|parsed| parsed.quality.revision)
            };
            revision(a).cmp(&revision(b))
        })
    };
    let torrent = |decision: &MovieDecision| decision.release.protocol == DownloadProtocol::Torrent;
    let usenet = |decision: &MovieDecision| decision.release.protocol == DownloadProtocol::Usenet;
    let peers = || {
        if !(torrent(a) && torrent(b)) {
            return Ordering::Equal;
        }
        let log = |count: Option<i32>| count.filter(|count| *count > 0).map_or(0, log10_rounded);
        log(a.release.seeders)
            .cmp(&log(b.release.seeders))
            .then_with(|| log(a.release.peers).cmp(&log(b.release.peers)))
    };
    let age = || {
        if !(usenet(a) && usenet(b)) {
            return Ordering::Equal;
        }
        age_score(a.release.publish_date, now).cmp(&age_score(b.release.publish_date, now))
    };
    let size = |decision: &MovieDecision| {
        const STEP: i64 = 200 * 1024 * 1024;
        match decision.ranking.preferred_size {
            Some(preferred) => -((decision.release.size - preferred) / STEP * STEP).abs(),
            None => decision.release.size / STEP * STEP,
        }
    };
    quality()
        .then_with(|| a.custom_format_score.cmp(&b.custom_format_score))
        .then_with(|| x.preferred_protocol.cmp(&y.preferred_protocol))
        .then_with(|| b.source.priority.cmp(&a.source.priority))
        .then_with(|| x.flag_score.unwrap_or(0).cmp(&y.flag_score.unwrap_or(0)))
        .then_with(peers)
        .then_with(age)
        .then_with(|| size(a).cmp(&size(b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movie_search::movie_specs::Availability;
    use chrono::{Duration, TimeZone};
    use denkeeper_indexers::IndexerFlags;
    use denkeeper_parser::movie_quality::MovieQuality as Q;
    use denkeeper_parser::movie_title_parser::parse_movie_title;
    use denkeeper_profiles::custom_format::{Condition, Pattern, Specification};
    use denkeeper_profiles::movie_profiles::{as_quality_profile, movie_default_profile};

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap()
    }

    fn judge() -> MovieJudge {
        let default = movie_default_profile(
            "HD",
            Q::BLURAY_1080P,
            &[
                Q::WEBDL_720P,
                Q::BLURAY_720P,
                Q::WEBDL_1080P,
                Q::BLURAY_1080P,
            ],
        );
        let sizes = |_: i32| (None, None, Some(95.0));
        let profile = as_quality_profile(
            1,
            "HD",
            true,
            default.cutoff,
            &default.items,
            (0, 0, 1),
            &[(7, 50)],
            &sizes,
        );
        MovieJudge {
            movie: MovieFacts {
                id: 9,
                tmdb_id: 603,
                imdb_id: None,
                title: "The Movie".to_owned(),
                year: 2020,
                monitored: true,
                minimum_availability: Availability::Announced,
                in_cinemas: None,
                physical_release: None,
                digital_release: None,
                runtime: 100,
                original_language: 1,
                tags: Vec::new(),
            },
            profile,
            profile_language: -1,
            formats: vec![CustomFormat {
                id: 7,
                name: "IMAX".to_owned(),
                include_when_renaming: false,
                specifications: vec![Specification {
                    name: "IMAX".to_owned(),
                    negate: false,
                    required: false,
                    condition: Condition::Edition(Pattern::new("imax").unwrap()),
                }],
            }],
            file: None,
            usenet_enabled: true,
            torrent_enabled: true,
            preferred_protocol: DownloadProtocol::Usenet,
            release_profiles: Vec::new(),
            free_space: None,
            blocklist: Vec::new(),
            last_event: None,
            delay: crate::movie_search::movie_specs::tests::no_delay(),
            pending: Vec::new(),
            imported_grab: None,
            queued: Vec::new(),
        }
    }

    fn release(
        title: &str,
        megabytes: i64,
        protocol: DownloadProtocol,
        age_hours: i64,
    ) -> ReleaseInfo {
        ReleaseInfo {
            guid: title.to_owned(),
            title: title.to_owned(),
            size: megabytes * 1024 * 1024,
            download_url: None,
            info_url: None,
            comment_url: None,
            publish_date: now() - Duration::hours(age_hours),
            languages: Vec::new(),
            tvdb_id: 0,
            tvrage_id: 0,
            tmdb_id: 0,
            movie_languages: Vec::new(),
            imdb_id: None,
            indexer_flags: IndexerFlags::default(),
            protocol,
            info_hash: None,
            magnet_url: None,
            seeders: None,
            peers: None,
        }
    }

    fn context(mode: Mode) -> MovieContext {
        MovieContext {
            mode,
            searched_movie: Some(9),
            pushed: false,
            settings: MovieDecisionSettings::default(),
            now: now(),
        }
    }

    fn decide(
        release: ReleaseInfo,
        priority: i32,
        judge: Option<&MovieJudge>,
        mode: Mode,
    ) -> Option<MovieDecision> {
        let parsed = parse_movie_title(&release.title, false);
        let source = MovieSource {
            id: 1,
            name: "Indexer".to_owned(),
            priority,
            ..MovieSource::default()
        };
        decide_movie(release, source, parsed, judge, &context(mode))
    }

    #[test]
    fn releases_are_decided_as_radarr() {
        let judge = judge();
        let usenet = DownloadProtocol::Usenet;
        assert!(
            decide(release("garbage", 1, usenet, 1), 25, None, Mode::Rss).is_none(),
            "a title that doesn't parse gets no decision"
        );
        let unparsed = decide(
            release("garbage", 1, usenet, 1),
            25,
            None,
            Mode::Interactive,
        )
        .unwrap();
        assert_eq!(unparsed.rejections[0].message, "Unable to parse release");
        let unknown = decide(
            release("Other.2020.1080p.BluRay-X", 1, usenet, 1),
            25,
            None,
            Mode::Interactive,
        )
        .unwrap();
        assert_eq!(
            unknown.rejections[0].message,
            "Unknown Movie. Unable to match to correct movie using release title."
        );
        let imax = decide(
            release(
                "The.Movie.2020.IMAX.1080p.BluRay.x264-GROUP",
                8000,
                usenet,
                1,
            ),
            25,
            Some(&judge),
            Mode::Interactive,
        )
        .unwrap();
        assert!(imax.approved(), "{:?}", imax.rejections);
        assert_eq!(imax.custom_formats, [(7, "IMAX".to_owned())]);
        assert_eq!(imax.custom_format_score, 50);
        assert_eq!(imax.languages, [1], "the movie's language fills in");
        let sdtv = decide(
            release("The.Movie.2020.HDTV.x264-GROUP", 800, usenet, 1),
            25,
            Some(&judge),
            Mode::Interactive,
        )
        .unwrap();
        assert_eq!(sdtv.rejections[0].message, "SDTV is not wanted in profile");
    }

    #[test]
    fn a_revision_counts_only_when_both_rankings_compare_it() {
        let judge = judge();
        let decided = |title: &str| {
            decide(
                release(title, 9000, DownloadProtocol::Usenet, 1),
                25,
                Some(&judge),
                Mode::Interactive,
            )
            .unwrap()
        };
        let plain = decided("The.Movie.2020.1080p.WEB-DL-A");
        let mut proper = decided("The.Movie.2020.1080p.PROPER.WEB-DL-A");
        assert!(plain.ranking.compare_revisions, "propers are preferred");
        proper.ranking.compare_revisions = false;
        let now = now();
        assert_eq!(
            compare_movie_decisions(&plain, &proper, now),
            compare_movie_decisions(&proper, &plain, now).reverse(),
            "the comparison is the same both ways round"
        );
    }

    #[test]
    fn releases_are_ordered_as_radarr() {
        // Radarr's PrioritizeDownloadDecisionFixture, in short.
        let judge = judge();
        let (usenet, torrent) = (DownloadProtocol::Usenet, DownloadProtocol::Torrent);
        let titles = |decisions: &[MovieDecision]| -> Vec<String> {
            decisions
                .iter()
                .map(|decision| decision.release.guid.clone())
                .collect()
        };
        let decided = |title: &str, megabytes: i64, protocol, age, priority| {
            decide(
                release(title, megabytes, protocol, age),
                priority,
                Some(&judge),
                Mode::Interactive,
            )
            .unwrap()
        };
        let mut decisions = vec![
            decided("The.Movie.2020.720p.WEB-DL-A", 9000, usenet, 1, 25),
            decided("The.Movie.2020.1080p.WEB-DL-B", 9000, usenet, 1, 25),
            decided("The.Movie.2020.IMAX.720p.WEB-DL-C", 9000, usenet, 1, 25),
            decided("The.Movie.2020.1080p.WEB-DL-D", 9000, torrent, 1, 25),
            decided("The.Movie.2020.1080p.WEB-DL-E", 9000, usenet, 1, 10),
            decided("The.Movie.2020.1080p.WEB-DL-F", 9000, usenet, 200, 10),
            decided("The.Movie.2020.1080p.WEB-DL-G", 9400, usenet, 200, 10),
        ];
        prioritize_movies(&mut decisions, now());
        assert_eq!(
            titles(&decisions),
            [
                "The.Movie.2020.1080p.WEB-DL-E",
                "The.Movie.2020.1080p.WEB-DL-G",
                "The.Movie.2020.1080p.WEB-DL-F",
                "The.Movie.2020.1080p.WEB-DL-B",
                "The.Movie.2020.1080p.WEB-DL-D",
                "The.Movie.2020.IMAX.720p.WEB-DL-C",
                "The.Movie.2020.720p.WEB-DL-A",
            ]
        );
    }
}

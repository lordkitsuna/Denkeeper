//! Lidarr's `DownloadDecisionMaker` for one release and the artist and
//! albums it was mapped to, and its `DownloadDecisionComparer` ordering
//! (D177). Pure: the caller parses, maps and loads what is judged.

use std::cmp::Ordering;

use chrono::{DateTime, Utc};
use denkeeper_db::music::TrackFileRow;
use denkeeper_db::profiles::DelayProfile;
use denkeeper_indexers::{DownloadProtocol, ReleaseInfo};
use denkeeper_matching::find_music::year_match;
use denkeeper_parser::music_quality_parser::{MusicQualityModel, parse_music_quality};
use denkeeper_parser::music_title_parser::{ParsedAlbumInfo, parse_album_title};
use denkeeper_profiles::custom_format::{CustomFormat, FormatInput};
use denkeeper_profiles::music_profiles::music_quality_model;
use denkeeper_profiles::quality_profile::QualityProfile;
use denkeeper_profiles::release_profile::ReleaseProfile;
use denkeeper_profiles::upgradable::ProperDownloadTypes;

use crate::music_search::music_specs::{
    MusicAlbumFacts, MusicArtistFacts, MusicDecisionSettings, MusicJudgeFacts, MusicSourceFacts,
    MusicSubject, QueuedAlbums, SearchedMusic, music_rejections,
};
use crate::search::release_comparer::{Recorded, blocklisted};
use crate::search::release_search::{Rejection, age_score, log10_rounded};
use crate::search::release_specs::{FreeSpace, Mode};
use crate::search::series_judge::formats_of;

/// Lidarr's `IndexerFlags` are Sonarr's first seven bits.
const LIDARR_FLAGS: i32 = 127;

/// A blocklisted release of the artist, as Lidarr's `Blocklisted` reads
/// it.
#[derive(Debug, Clone)]
pub struct BlockedRelease {
    pub title: String,
    /// `usenet` or `torrent`.
    pub protocol: String,
    pub indexer: Option<String>,
    pub published_date: Option<DateTime<Utc>>,
    /// Bytes; 0 when unknown.
    pub size: i64,
    pub info_hash: Option<String>,
}

/// A pending release of some of the artist's albums.
#[derive(Debug, Clone)]
pub struct PendingAlbums {
    pub album_ids: Vec<i32>,
    pub publish_date: DateTime<Utc>,
}

/// An artist with what its releases are judged against.
#[derive(Debug, Clone)]
pub struct MusicJudge {
    pub artist: MusicArtistFacts,
    /// The artist's profile in the shared shape, sizes in kilobits a
    /// second.
    pub profile: QualityProfile,
    /// The music custom formats.
    pub formats: Vec<CustomFormat>,
    /// The artist's albums, with their files and history.
    pub albums: Vec<MusicAlbumFacts>,
    pub release_profiles: Vec<ReleaseProfile>,
    pub free_space: Option<FreeSpace>,
    pub blocklist: Vec<BlockedRelease>,
    /// The music delay profile for the artist's tags.
    pub delay: DelayProfile,
    pub pending: Vec<PendingAlbums>,
    /// The artist's downloads in the clients.
    pub queued: Vec<QueuedAlbums>,
}

impl MusicJudge {
    /// Lidarr's `BlocklistService.Blocklisted` over the artist's rows.
    #[must_use]
    pub fn blocklisted(&self, release: &ReleaseInfo, indexer: &str) -> bool {
        blocklisted(
            self.blocklist.iter().map(|row| Recorded {
                title: &row.title,
                protocol: &row.protocol,
                indexer: row.indexer.as_deref(),
                published_date: row.published_date,
                size: row.size,
                torrent_info_hash: row.info_hash.as_deref(),
            }),
            release,
            indexer,
        )
    }

    /// Lidarr's `ParseCustomFormat` for a release or a recorded one: its
    /// title (parsed, else whole) and group, size and flags. The formats
    /// (id, name) and their score in the artist's profile.
    #[must_use]
    pub fn formats_for(
        &self,
        release_title: &str,
        release_group: Option<&str>,
        size: i64,
        indexer_flags: i32,
    ) -> (Vec<(i32, String)>, i32) {
        let input = FormatInput {
            release_title: Some(release_title),
            release_group,
            size,
            indexer_flags: indexer_flags & LIDARR_FLAGS,
            ..FormatInput::default()
        };
        formats_of(&self.profile, &self.formats, &input)
    }
}

/// Lidarr's `ParseCustomFormat` for a recorded release (a history or
/// blocklist row): the title parsed for its release title and group,
/// with the recorded size and flags. The formats (id, name) and their
/// score in `profile`.
#[must_use]
pub fn recorded_formats(
    profile: &QualityProfile,
    formats: &[CustomFormat],
    source_title: &str,
    size: i64,
    indexer_flags: i32,
) -> (Vec<(i32, String)>, i32) {
    let parsed = parse_album_title(source_title);
    let input = FormatInput {
        release_title: Some(
            parsed
                .as_ref()
                .map_or(source_title, |parsed| parsed.release_title.as_str()),
        ),
        release_group: parsed
            .as_ref()
            .and_then(|parsed| parsed.release_group.as_deref()),
        size,
        indexer_flags: indexer_flags & LIDARR_FLAGS,
        ..FormatInput::default()
    };
    formats_of(profile, formats, &input)
}

/// Lidarr's `ParseCustomFormat(TrackFile, Artist)`: the scene name as
/// the release title, else the original file's name, else the file's
/// own; its group, size, flags and file name. The formats (id, name) and
/// their score in `profile`.
#[must_use]
pub fn track_file_formats(
    profile: &QualityProfile,
    formats: &[CustomFormat],
    file: &TrackFileRow,
) -> (Vec<(i32, String)>, i32) {
    let file_name = |path: &str| {
        std::path::Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    };
    let filename = file_name(&file.path);
    let release_title = file
        .scene_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            file.original_file_path
                .as_deref()
                .filter(|path| !path.trim().is_empty())
                .and_then(file_name)
        })
        .or_else(|| filename.clone())
        .unwrap_or_default();
    let input = FormatInput {
        release_title: Some(&release_title),
        filename: filename.as_deref(),
        release_group: file.release_group.as_deref(),
        size: file.size,
        indexer_flags: file.indexer_flags & LIDARR_FLAGS,
        ..FormatInput::default()
    };
    formats_of(profile, formats, &input)
}

/// The indexer a release came from.
#[derive(Debug, Clone, Default)]
pub struct MusicSource {
    /// 0 for a pushed release of no indexer.
    pub id: i32,
    pub name: String,
    pub priority: i32,
    pub tags: Vec<i32>,
    /// Torznab only.
    pub minimum_seeders: Option<i32>,
    /// Days.
    pub early_release_limit: Option<i32>,
    pub blocked_till: Option<DateTime<Utc>>,
}

/// How releases are being decided on.
#[derive(Debug, Clone)]
pub struct MusicContext {
    pub mode: Mode,
    /// What a search asked for; `None` for RSS and pushed releases.
    pub searched: Option<SearchedMusic>,
    pub settings: MusicDecisionSettings,
    pub now: DateTime<Utc>,
}

/// What mapping found for a parsed release (Lidarr's `RemoteAlbum`).
#[derive(Debug, Clone, Copy)]
pub enum MusicMatch<'a> {
    /// No artist in the library fits.
    NoArtist,
    /// The artist, and the ids of the albums the release is for (empty
    /// when none could be found).
    Artist(&'a MusicJudge, &'a [i32]),
}

/// One release and what was made of it (Lidarr's `DownloadDecision`
/// around a `RemoteAlbum`).
#[derive(Debug, Clone)]
pub struct MusicDecision {
    pub release: ReleaseInfo,
    pub source: MusicSource,
    pub parsed: Option<ParsedAlbumInfo>,
    /// The quality: the parsed one, else the title's.
    pub quality: MusicQualityModel,
    pub artist_id: Option<i32>,
    pub album_ids: Vec<i32>,
    /// (id, name), by name.
    pub custom_formats: Vec<(i32, String)>,
    pub custom_format_score: i32,
    pub rejections: Vec<Rejection>,
    /// Lidarr's `DownloadAllowed`: the release maps to albums.
    pub download_allowed: bool,
    ranking: MusicRanking,
}

/// What the comparer reads beyond the release.
#[derive(Debug, Clone, Copy, Default)]
struct MusicRanking {
    quality_index: usize,
    compare_revisions: bool,
    year_score: f64,
    preferred_protocol: bool,
    discography: bool,
    album_count: usize,
    /// Bytes for the albums' length at the quality's preferred size,
    /// when both are known.
    preferred_size: Option<i64>,
}

impl MusicDecision {
    #[must_use]
    pub fn approved(&self) -> bool {
        self.rejections.is_empty()
    }

    #[must_use]
    pub fn temporarily_rejected(&self) -> bool {
        !self.rejections.is_empty() && self.rejections.iter().all(|rejection| rejection.temporary)
    }
}

fn rejection(reason: &'static str, message: &str, temporary: bool) -> Rejection {
    Rejection {
        reason,
        message: message.to_owned(),
        temporary,
    }
}

/// Lidarr's catch around a release it couldn't process (several artists
/// with the parsed name): rejected, with no artist or albums.
#[must_use]
pub fn unexpected(release: ReleaseInfo, source: MusicSource) -> MusicDecision {
    MusicDecision {
        quality: parse_music_quality(&release.title, None, 0, 0),
        release,
        source,
        parsed: None,
        artist_id: None,
        album_ids: Vec::new(),
        custom_formats: Vec::new(),
        custom_format_score: 0,
        rejections: vec![rejection(
            "unexpectedError",
            "Unexpected error processing release",
            false,
        )],
        download_allowed: false,
        ranking: MusicRanking::default(),
    }
}

/// Lidarr's decision for `release`: `parsed` is what its title parsed to
/// (`None`, or without an artist, when it didn't), `found` what mapping
/// made of it. `None` where Lidarr makes no decision: an unparsable
/// release outside a search.
#[must_use]
pub fn decide_music(
    release: ReleaseInfo,
    source: MusicSource,
    parsed: Option<ParsedAlbumInfo>,
    found: MusicMatch<'_>,
    context: &MusicContext,
) -> Option<MusicDecision> {
    let mut decision = MusicDecision {
        quality: parse_music_quality(&release.title, None, 0, 0),
        release,
        source,
        parsed: None,
        artist_id: None,
        album_ids: Vec::new(),
        custom_formats: Vec::new(),
        custom_format_score: 0,
        rejections: Vec::new(),
        download_allowed: false,
        ranking: MusicRanking::default(),
    };
    let searched = context.searched.as_ref();
    let Some(parsed) = parsed.filter(|parsed| !parsed.artist_name.trim().is_empty()) else {
        searched?;
        decision
            .rejections
            .push(rejection("unableToParse", "Unable to parse release", false));
        return Some(decision);
    };
    decision.quality = parsed.quality;
    let MusicMatch::Artist(judge, album_ids) = found else {
        decision
            .rejections
            .push(rejection("unknownArtist", "Unknown Artist", false));
        // Lidarr puts the searched artist in for a forced grab.
        if let Some(searched) = searched {
            decision.artist_id = Some(searched.artist_id);
            decision.album_ids.clone_from(&searched.album_ids);
        }
        decision.parsed = Some(parsed);
        return Some(decision);
    };
    decision.artist_id = Some(judge.artist.id);
    if album_ids.is_empty() {
        decision.rejections.push(rejection(
            "unknownAlbum",
            "Unable to parse albums from release name",
            false,
        ));
        if let Some(searched) = searched {
            decision.album_ids.clone_from(&searched.album_ids);
        }
        decision.parsed = Some(parsed);
        return Some(decision);
    }
    decision.album_ids = album_ids.to_vec();
    decision.download_allowed = true;
    let albums: Vec<MusicAlbumFacts> = album_ids
        .iter()
        .filter_map(|id| {
            judge
                .albums
                .iter()
                .find(|album| album.identity.id == *id)
                .cloned()
        })
        .collect();
    let flags = decision.release.indexer_flags.0;
    let (custom_formats, custom_format_score) = judge.formats_for(
        &parsed.release_title,
        parsed.release_group.as_deref(),
        decision.release.size,
        flags,
    );
    let format_names: Vec<String> = custom_formats
        .iter()
        .map(|(_, name)| name.clone())
        .collect();
    let quality = music_quality_model(&parsed.quality);
    let usenet = decision.release.protocol == DownloadProtocol::Usenet;
    let source_facts = MusicSourceFacts {
        id: decision.source.id,
        name: &decision.source.name,
        tags: &decision.source.tags,
        minimum_seeders: decision.source.minimum_seeders,
        early_release_limit: decision.source.early_release_limit,
        blocked_till: decision.source.blocked_till,
    };
    let oldest_pending = judge
        .pending
        .iter()
        .filter(|pending| pending.album_ids.iter().any(|id| album_ids.contains(id)))
        .map(|pending| pending.publish_date)
        .min();
    let facts = MusicJudgeFacts {
        artist: &judge.artist,
        profile: &judge.profile,
        albums: &albums,
        release_profiles: &judge.release_profiles,
        settings: &context.settings,
        free_space: judge.free_space,
        delay: &judge.delay,
        oldest_pending,
        queued: &judge.queued,
    };
    let subject = MusicSubject {
        mode: context.mode,
        searched,
        title: &decision.release.title,
        size: decision.release.size,
        publish_date: decision.release.publish_date,
        usenet,
        seeders: decision.release.seeders,
        quality: &quality,
        release_group: parsed.release_group.as_deref(),
        album_title: &parsed.album_title,
        discography: parsed.discography,
        release_year: parsed.release_year,
        format_names: &format_names,
        format_score: custom_format_score,
        source: &source_facts,
        blocklisted: judge.blocklisted(&decision.release, &decision.source.name),
        info_hash: decision
            .release
            .info_hash
            .as_deref()
            .filter(|hash| !hash.trim().is_empty()),
        now: context.now,
    };
    let (permanent, temporary) = music_rejections(&facts, &subject);
    decision.rejections = permanent
        .iter()
        .map(|(reason, message)| rejection(reason, message, false))
        .chain(
            temporary
                .iter()
                .map(|(reason, message)| rejection(reason, message, true)),
        )
        .collect();
    let year_score = match parsed.release_year {
        Some(year) if !albums.is_empty() => {
            let total: f64 = albums
                .iter()
                .map(|album| year_match(album.identity.release_date, Some(year)).score_adjustment)
                .sum();
            #[expect(clippy::cast_precision_loss, reason = "a handful of albums")]
            let count = albums.len() as f64;
            total / count
        }
        _ => 0.0,
    };
    decision.ranking = MusicRanking {
        quality_index: judge.profile.index_of(quality.quality.id, false).index,
        compare_revisions: context.settings.propers != ProperDownloadTypes::DoNotPrefer,
        year_score,
        preferred_protocol: (if usenet { "usenet" } else { "torrent" })
            == judge.delay.preferred_protocol,
        discography: parsed.discography,
        album_count: albums.len(),
        preferred_size: preferred_size(judge, &quality, &albums),
    };
    decision.custom_formats = custom_formats;
    decision.custom_format_score = custom_format_score;
    decision.parsed = Some(parsed);
    Some(decision)
}

/// Bytes for the albums' longest releases at the quality's preferred
/// kilobits a second; `None` without either (Lidarr then prefers the
/// largest).
fn preferred_size(
    judge: &MusicJudge,
    quality: &denkeeper_parser::quality::QualityModel,
    albums: &[MusicAlbumFacts],
) -> Option<i64> {
    let preferred = judge.profile.sizes_for(quality.quality).preferred_size?;
    let seconds = albums.iter().map(|album| album.durations.1).sum::<i64>() / 1000;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "kilobits a second as bytes a second"
    )]
    let per_second = (preferred * 128.0).round_ties_even() as i64;
    (seconds > 0).then(|| seconds * per_second)
}

/// Lidarr's `PrioritizeDecisions`: releases that map to albums per artist
/// in order of appearance, best first; the others after them in their
/// order.
pub fn prioritize_music(decisions: &mut [MusicDecision], now: DateTime<Utc>) {
    let mut order: Vec<i32> = Vec::new();
    for decision in decisions
        .iter()
        .filter(|decision| decision.download_allowed)
    {
        if let Some(id) = decision.artist_id
            && !order.contains(&id)
        {
            order.push(id);
        }
    }
    let rank = |decision: &MusicDecision| match decision.artist_id {
        Some(id) if decision.download_allowed => {
            order.iter().position(|known| *known == id).unwrap_or(0)
        }
        _ => order.len(),
    };
    decisions.sort_by(|a, b| {
        rank(a).cmp(&rank(b)).then_with(|| {
            if a.download_allowed && b.download_allowed {
                compare_music_decisions(b, a, now)
            } else {
                Ordering::Equal
            }
        })
    });
}

/// Lidarr's `DownloadDecisionComparer` (greater is better): quality and
/// revision (unless propers aren't preferred), custom format score, the
/// year's match, the preferred protocol, indexer priority (lower first),
/// seeders and peers for torrents, a discography then fewer albums, age
/// for usenet, size near the preferred one.
fn compare_music_decisions(a: &MusicDecision, b: &MusicDecision, now: DateTime<Utc>) -> Ordering {
    let (x, y) = (&a.ranking, &b.ranking);
    let quality = || {
        let by_index = x.quality_index.cmp(&y.quality_index);
        // Both or neither: one ranked and one not must compare the same
        // way round, or the sort's order isn't total.
        if !(x.compare_revisions && y.compare_revisions) {
            return by_index;
        }
        by_index.then_with(|| a.quality.revision.cmp(&b.quality.revision))
    };
    let torrent = |decision: &MusicDecision| decision.release.protocol == DownloadProtocol::Torrent;
    let usenet = |decision: &MusicDecision| decision.release.protocol == DownloadProtocol::Usenet;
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
    let size = |decision: &MusicDecision| {
        const STEP: i64 = 100 * 1024 * 1024;
        let floor = |bytes: i64| bytes.div_euclid(STEP) * STEP;
        match decision.ranking.preferred_size {
            Some(preferred) => -floor(decision.release.size - preferred).abs(),
            None => floor(decision.release.size),
        }
    };
    quality()
        .then_with(|| a.custom_format_score.cmp(&b.custom_format_score))
        .then_with(|| x.year_score.total_cmp(&y.year_score))
        .then_with(|| x.preferred_protocol.cmp(&y.preferred_protocol))
        .then_with(|| b.source.priority.cmp(&a.source.priority))
        .then_with(peers)
        .then_with(|| x.discography.cmp(&y.discography))
        .then_with(|| y.album_count.cmp(&x.album_count))
        .then_with(age)
        .then_with(|| size(a).cmp(&size(b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::music_search::music_specs::tests::{album, delay_profile, now, profile};
    use chrono::Duration;
    use denkeeper_indexers::IndexerFlags;
    use denkeeper_parser::music_quality::MusicQuality as Q;
    use denkeeper_parser::music_title_parser::parse_album_title;
    use denkeeper_parser::quality::Revision;

    const MB: i64 = 1024 * 1024;

    fn release(
        title: &str,
        megabytes: i64,
        protocol: DownloadProtocol,
        age_hours: i64,
    ) -> ReleaseInfo {
        ReleaseInfo {
            guid: title.to_owned(),
            title: title.to_owned(),
            size: megabytes * MB,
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

    /// The prioritize fixture's artist: every quality allowed, an album
    /// of an hour.
    fn judge(preferred_kbps: Option<f64>) -> MusicJudge {
        let mut profile = profile(true, Q::FLAC);
        for item in &mut profile.items {
            item.min_size = None;
            item.max_size = None;
            item.preferred_size = preferred_kbps;
        }
        let albums = [1, 2]
            .map(|id| {
                let mut album = album(id);
                album.durations = (3_600_000, 3_600_000);
                album
            })
            .to_vec();
        MusicJudge {
            artist: MusicArtistFacts {
                id: 1,
                name: "Artist".to_owned(),
                monitored: true,
                tags: Vec::new(),
            },
            profile,
            formats: Vec::new(),
            albums,
            release_profiles: Vec::new(),
            free_space: None,
            blocklist: Vec::new(),
            delay: delay_profile(),
            pending: Vec::new(),
            queued: Vec::new(),
        }
    }

    fn context(mode: Mode) -> MusicContext {
        MusicContext {
            mode,
            searched: None,
            settings: MusicDecisionSettings {
                completed_download_handling: true,
                ..MusicDecisionSettings::default()
            },
            now: now(),
        }
    }

    fn parsed(quality: Q, revision: Revision) -> ParsedAlbumInfo {
        let mut parsed = parse_album_title("Artist - Album 1 [MP3]").expect("parses");
        parsed.quality = MusicQualityModel {
            quality,
            revision,
            ..MusicQualityModel::default()
        };
        parsed
    }

    /// A decision of `judge` for albums `ids` at `quality`.
    fn decided(
        judge: &MusicJudge,
        ids: &[i32],
        quality: Q,
        revision: Revision,
        info: ReleaseInfo,
        settings: Option<MusicDecisionSettings>,
    ) -> MusicDecision {
        let mut context = context(Mode::Rss);
        if let Some(settings) = settings {
            context.settings = settings;
        }
        decide_music(
            info,
            MusicSource {
                id: 1,
                name: "Indexer".to_owned(),
                priority: 25,
                ..MusicSource::default()
            },
            Some(parsed(quality, revision)),
            MusicMatch::Artist(judge, ids),
            &context,
        )
        .expect("decided")
    }

    fn version(version: i32, real: i32) -> Revision {
        Revision {
            version,
            real,
            ..Revision::default()
        }
    }

    fn first(mut decisions: Vec<MusicDecision>) -> MusicDecision {
        prioritize_music(&mut decisions, now());
        decisions.remove(0)
    }

    fn usenet(title: &str, megabytes: i64, age_days: i64) -> ReleaseInfo {
        release(title, megabytes, DownloadProtocol::Usenet, age_days * 24)
    }

    #[test]
    fn unparsable_and_unknown_releases_are_rejected_as_lidarr() {
        let judge = judge(None);
        let rss = context(Mode::Rss);
        let info = usenet("garbage", 100, 1);
        assert!(
            decide_music(
                info.clone(),
                MusicSource::default(),
                None,
                MusicMatch::NoArtist,
                &rss
            )
            .is_none(),
            "RSS skips what it can't parse"
        );
        let searched = MusicContext {
            searched: Some(SearchedMusic {
                artist_id: 1,
                album_ids: vec![2],
                album_title: None,
            }),
            ..context(Mode::Interactive)
        };
        let unparsed = decide_music(
            info.clone(),
            MusicSource::default(),
            None,
            MusicMatch::NoArtist,
            &searched,
        )
        .expect("a search's decision");
        assert_eq!(unparsed.rejections[0].message, "Unable to parse release");
        let unknown = decide_music(
            info.clone(),
            MusicSource::default(),
            Some(parsed(Q::FLAC, Revision::default())),
            MusicMatch::NoArtist,
            &searched,
        )
        .expect("decided");
        assert_eq!(unknown.rejections[0].message, "Unknown Artist");
        assert_eq!(
            (unknown.artist_id, unknown.album_ids.as_slice()),
            (Some(1), &[2][..]),
            "the searched artist, for a forced grab"
        );
        let no_albums = decide_music(
            info,
            MusicSource::default(),
            Some(parsed(Q::FLAC, Revision::default())),
            MusicMatch::Artist(&judge, &[]),
            &rss,
        )
        .expect("decided");
        assert_eq!(
            no_albums.rejections[0].message,
            "Unable to parse albums from release name"
        );
        assert!(
            !no_albums.download_allowed,
            "a release without albums can't be downloaded"
        );
        let found = decided(
            &judge,
            &[1],
            Q::FLAC,
            Revision::default(),
            usenet("a", 400, 1),
            None,
        );
        assert!(found.approved(), "{:?}", found.rejections);
        assert_eq!(found.quality.quality, Q::FLAC);
    }

    // PrioritizeDownloadDecisionFixture.

    #[test]
    fn quality_and_revisions_come_first() {
        let judge = judge(None);
        let pick = |a: (Q, Revision), b: (Q, Revision)| {
            first(vec![
                decided(&judge, &[1], a.0, a.1, usenet("a", 0, 0), None),
                decided(&judge, &[1], b.0, b.1, usenet("b", 0, 0), None),
            ])
            .release
            .title
        };
        assert_eq!(
            pick((Q::MP3_256, version(1, 0)), (Q::MP3_256, version(1, 1))),
            "b",
            "reals"
        );
        assert_eq!(
            pick((Q::MP3_256, version(1, 0)), (Q::MP3_256, version(2, 0))),
            "b",
            "propers"
        );
        assert_eq!(
            pick((Q::MP3_192, version(1, 0)), (Q::MP3_256, version(1, 0))),
            "b",
            "quality"
        );
        let not_preferred = MusicDecisionSettings {
            propers: ProperDownloadTypes::DoNotPrefer,
            ..MusicDecisionSettings::default()
        };
        let mut scored = decided(
            &judge,
            &[1],
            Q::MP3_256,
            version(1, 0),
            usenet("scored", 0, 0),
            Some(not_preferred.clone()),
        );
        scored.custom_format_score = 10;
        let proper = decided(
            &judge,
            &[1],
            Q::MP3_256,
            version(2, 0),
            usenet("proper", 0, 0),
            Some(not_preferred),
        );
        assert_eq!(
            first(vec![proper, scored]).release.title,
            "scored",
            "the score over a proper when propers aren't preferred"
        );
    }

    #[test]
    fn a_revision_counts_only_when_both_rankings_compare_it() {
        let judge = judge(None);
        let plain = decided(
            &judge,
            &[1],
            Q::MP3_256,
            version(1, 0),
            usenet("plain", 0, 0),
            None,
        );
        let mut proper = decided(
            &judge,
            &[1],
            Q::MP3_256,
            version(2, 0),
            usenet("proper", 0, 0),
            None,
        );
        assert!(plain.ranking.compare_revisions, "propers are preferred");
        proper.ranking.compare_revisions = false;
        let now = now();
        assert_eq!(
            compare_music_decisions(&plain, &proper, now),
            compare_music_decisions(&proper, &plain, now).reverse(),
            "the comparison is the same both ways round"
        );
    }

    #[test]
    fn age_then_size_decide_among_equals() {
        let judge = judge(None);
        let flac = |info| decided(&judge, &[1], Q::MP3_256, version(1, 0), info, None);
        let winner = first(vec![
            decided(
                &judge,
                &[1],
                Q::MP3_192,
                version(1, 0),
                usenet("sd", 100, 1),
                None,
            ),
            flac(usenet("small old", 1200, 1000)),
            flac(usenet("small young", 1250, 10)),
            flac(usenet("large young", 3000, 1)),
        ]);
        assert_eq!(winner.release.title, "large young");
        assert_eq!(
            first(vec![
                flac(usenet("older", 0, 10)),
                flac(usenet("younger", 0, 5))
            ])
            .release
            .title,
            "younger"
        );
    }

    #[test]
    fn sizes_near_the_preferred_one_win() {
        // 1000 kbps for an hour is 439.5 MB.
        let thousand = judge(Some(1000.0));
        let sized = |name, megabytes| {
            decided(
                &thousand,
                &[1],
                Q::MP3_256,
                version(1, 0),
                usenet(name, megabytes, 1),
                None,
            )
        };
        assert_eq!(
            first(vec![sized("small", 120), sized("large", 400)])
                .release
                .title,
            "large"
        );
        // 700 kbps for an hour is 307.6 MB.
        let seven_hundred = judge(Some(700.0));
        let sized = |name, megabytes| {
            decided(
                &seven_hundred,
                &[1],
                Q::MP3_256,
                version(1, 0),
                usenet(name, megabytes, 1),
                None,
            )
        };
        assert_eq!(
            first(vec![
                sized("100", 100),
                sized("200", 200),
                sized("300", 300),
                sized("500", 500),
            ])
            .release
            .title,
            "300"
        );
    }

    #[test]
    fn protocol_priority_peers_and_albums_order_the_rest() {
        let mut judge = judge(None);
        let at = |judge: &MusicJudge, name: &str, protocol, ids: &[i32]| {
            decided(
                judge,
                ids,
                Q::MP3_256,
                version(1, 0),
                release(name, 0, protocol, 0),
                None,
            )
        };
        let torrent = DownloadProtocol::Torrent;
        let nzb = DownloadProtocol::Usenet;
        assert_eq!(
            first(vec![
                at(&judge, "t", torrent, &[1]),
                at(&judge, "u", nzb, &[1])
            ])
            .release
            .title,
            "u"
        );
        judge.delay.preferred_protocol = "torrent".to_owned();
        assert_eq!(
            first(vec![
                at(&judge, "u", nzb, &[1]),
                at(&judge, "t", torrent, &[1])
            ])
            .release
            .title,
            "t"
        );
        let mut few = at(&judge, "few", torrent, &[1]);
        few.release.seeders = Some(10);
        let mut many = at(&judge, "many", torrent, &[1]);
        many.release.seeders = Some(100);
        assert_eq!(first(vec![few, many]).release.title, "many", "seeders");
        let mut low = at(&judge, "low", torrent, &[1]);
        low.source.priority = 10;
        let high = at(&judge, "high", torrent, &[1]);
        assert_eq!(
            first(vec![high, low]).release.title,
            "low",
            "indexer priority"
        );
        assert_eq!(
            first(vec![
                at(&judge, "two", torrent, &[1, 2]),
                at(&judge, "one", torrent, &[1])
            ])
            .release
            .title,
            "one",
            "a single album over several"
        );
        let mut discography = at(&judge, "discography", torrent, &[1, 2]);
        discography.ranking.discography = true;
        assert_eq!(
            first(vec![at(&judge, "one", torrent, &[1]), discography])
                .release
                .title,
            "discography",
            "a discography over a single album"
        );
        let mut discography = at(&judge, "discography", torrent, &[1, 2]);
        discography.ranking.discography = true;
        let better = decided(
            &judge,
            &[1],
            Q::FLAC,
            version(1, 0),
            release("flac", 0, torrent, 0),
            None,
        );
        assert_eq!(first(vec![discography, better]).release.title, "flac");
    }

    #[test]
    fn matching_years_win_and_unmapped_releases_come_last() {
        let judge = judge(None);
        // The albums are from 2020.
        let year = |name: &str, year: i32| {
            let mut parsed = parsed(Q::MP3_256, version(1, 0));
            parsed.release_year = Some(year);
            decide_music(
                usenet(name, 0, 1),
                MusicSource::default(),
                Some(parsed),
                MusicMatch::Artist(&judge, &[1]),
                &context(Mode::Rss),
            )
            .expect("decided")
        };
        assert_eq!(
            first(vec![year("2018", 2018), year("2020", 2020)])
                .release
                .title,
            "2020"
        );
        let unmapped = decide_music(
            usenet("unmapped", 0, 0),
            MusicSource::default(),
            Some(parsed(Q::FLAC, Revision::default())),
            MusicMatch::Artist(&judge, &[]),
            &context(Mode::Rss),
        )
        .expect("decided");
        let mapped = decided(
            &judge,
            &[1],
            Q::MP3_192,
            version(1, 0),
            usenet("mapped", 0, 1),
            None,
        );
        assert_eq!(first(vec![unmapped, mapped]).release.title, "mapped");
    }
}

//! Lidarr's album and artist searches (`ReleaseSearchService`; D177): the
//! artist's [`MusicJudge`] loaded from the library, its music indexers
//! searched with Lidarr's requests, every release parsed, mapped
//! (`ParsingService.Map`), decided, deduplicated and ordered; and the
//! decisions on the RSS feeds that `/api/v1/release` shows without a
//! search.

use std::collections::HashMap;

use chrono::Utc;
use denkeeper_db::client_settings::{self, IndexerSettings};
use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::indexers::{self, IndexerRow};
use denkeeper_db::music::{
    self, AlbumMatchRow, ArtistJudgeRow, MusicHistoryRow, MusicQualityDefinitionRow,
    MusicQualityProfileRow, TrackFileRow, TrackFileSelection,
};
use denkeeper_db::profiles::{self, DelayProfile};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::{AlbumQuery, Flavor, MusicSearchCriteria, ReleaseInfo};
use denkeeper_matching::find_music::{
    self, MusicAlbumIdentity, MusicArtistIdentity, MusicSearchCriteria as MatchCriteria,
};
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_quality_parser::MusicQualityModel;
use denkeeper_parser::music_title_parser::{
    AlbumSearchPattern, ParsedAlbumInfo, parse_album_title,
};
use denkeeper_parser::quality::Revision;
use denkeeper_profiles::Library;
use denkeeper_profiles::music_profiles::{music_as_quality_profile, music_quality_model};
use denkeeper_profiles::quality_profile::QualityProfile;
use denkeeper_profiles::release_profile::ReleaseProfile;
use tokio::task::JoinSet;

use crate::client_cache;
use crate::music_search::music_decision::{
    BlockedRelease, MusicContext, MusicDecision, MusicJudge, MusicMatch, MusicSource,
    PendingAlbums, decide_music, prioritize_music, recorded_formats, track_file_formats,
    unexpected,
};
use crate::music_search::music_grab::music_flag_bits;
use crate::music_search::music_specs::{
    ImportedAlbumGrab, LastAlbumEvent, MusicAlbumFacts, MusicArtistFacts, MusicDecisionSettings,
    QueuedAlbums, SearchedMusic, TrackFileFacts,
};
use crate::search::release_search::{SearchMemos, memos_for};
use crate::search::release_specs::{FreeSpace, Mode};

#[derive(Debug, thiserror::Error)]
pub enum MusicSearchError {
    /// A missing artist or album.
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// An artist with what deciding on its releases reads. Its local albums
/// (D198) aren't among its albums: nothing is searched for, grabbed or
/// upgraded for them.
pub struct LoadedArtist {
    pub row: ArtistJudgeRow,
    pub identity: MusicArtistIdentity,
    pub albums: Vec<AlbumMatchRow>,
    pub judge: MusicJudge,
}

/// What a search is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicTarget {
    /// Lidarr's `AlbumSearch`: one album.
    Album(i32),
    /// Lidarr's `ArtistSearch`: the artist's monitored albums.
    Artist(i32),
}

/// A music profile in the shared shape, with its definitions' sizes.
#[must_use]
pub fn music_profile(
    row: &MusicQualityProfileRow,
    definitions: &[MusicQualityDefinitionRow],
) -> QualityProfile {
    // `MusicSizes` is `'static`.
    let definitions = definitions.to_vec();
    let sizes = move |quality: i32| {
        definitions
            .iter()
            .find(|definition| definition.quality == quality)
            .map_or((None, None, None), |definition| {
                (
                    definition.min_size,
                    definition.max_size,
                    definition.preferred_size,
                )
            })
    };
    music_as_quality_profile(
        row.id,
        &row.name,
        row.upgrade_allowed,
        row.cutoff,
        &row.items,
        (row.min_format_score, row.cutoff_format_score, 0),
        &row.format_items,
        &sizes,
    )
}

/// Loads `artist_id`'s judge; `None` when there is no such artist. Its
/// queue is the music clients' downloads of the artist (19g4c), its
/// pending releases the held ones (19g5a); track files come with their
/// import (19h), until then the judge has none.
///
/// # Errors
/// The database's; an artist whose profile is gone is `RowNotFound`.
pub async fn load_artist(
    pool: &PgPool,
    artist_id: i32,
) -> Result<Option<LoadedArtist>, sqlx::Error> {
    load_artist_in(pool, artist_id, &MusicShared::load(pool).await?).await
}

/// What every artist's judge reads alike: loaded once by a command that
/// judges many albums, rather than per album.
pub struct MusicShared {
    identities: Vec<MusicArtistIdentity>,
    profiles: Vec<MusicQualityProfileRow>,
    definitions: Vec<MusicQualityDefinitionRow>,
    formats: Vec<denkeeper_profiles::custom_format::CustomFormat>,
    delay_profiles: Vec<DelayProfile>,
    release_profiles: Vec<ReleaseProfile>,
    media: denkeeper_api::MediaManagementSettingsResource,
}

impl MusicShared {
    /// # Errors
    /// The database's.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let release_profiles = music::music_release_profiles(pool)
            .await?
            .into_iter()
            .map(|profile| ReleaseProfile {
                id: profile.id,
                enabled: profile.enabled,
                required: profile.required,
                ignored: profile.ignored,
                indexer_ids: if profile.indexer_id == 0 {
                    Vec::new()
                } else {
                    vec![profile.indexer_id]
                },
                tags: profile.tags,
                ..ReleaseProfile::default()
            })
            .collect();
        Ok(Self {
            identities: music::music_artist_identities(pool).await?,
            profiles: music::music_quality_profiles(pool).await?,
            definitions: music::music_quality_definitions(pool).await?,
            formats: profiles::formats_in(pool, Library::Music).await?,
            delay_profiles: music::music_delay_profiles(pool).await?,
            release_profiles,
            media: crate::media_settings::media_management(pool).await?,
        })
    }
}

/// [`load_artist`] with the shared parts already loaded. The artist's own
/// (albums, files, history, queue) are read each time, so a search after
/// a grab sees it.
///
/// # Errors
/// The database's; `RowNotFound` for an artist without its profile.
pub async fn load_artist_in(
    pool: &PgPool,
    artist_id: i32,
    shared: &MusicShared,
) -> Result<Option<LoadedArtist>, sqlx::Error> {
    let Some(row) = music::artist_judge_row(pool, artist_id).await? else {
        return Ok(None);
    };
    let identity = shared
        .identities
        .iter()
        .find(|identity| identity.id == artist_id)
        .cloned()
        .ok_or(sqlx::Error::RowNotFound)?;
    let profile_row = shared
        .profiles
        .iter()
        .find(|profile| profile.id == row.quality_profile_id)
        .ok_or(sqlx::Error::RowNotFound)?;
    let profile = music_profile(profile_row, &shared.definitions);
    let formats = shared.formats.clone();
    // Profile 1 always applies when no other does.
    let delay = DelayProfile::best_for(&shared.delay_profiles, &row.tags)
        .cloned()
        .ok_or(sqlx::Error::RowNotFound)?;
    let release_profiles = shared.release_profiles.clone();
    let media = &shared.media;
    let free_space = if media.skip_free_space_check_when_grabbing {
        None
    } else {
        let path = row.path.clone();
        let available =
            tokio::task::spawn_blocking(move || crate::import::import_download::free_space(&path))
                .await
                .ok()
                .flatten();
        available.map(|available| FreeSpace {
            available,
            minimum: i64::from(media.minimum_free_space_when_importing) * 1024 * 1024,
        })
    };
    let albums: Vec<AlbumMatchRow> = music::artist_album_matches(pool, artist_id)
        .await?
        .into_iter()
        .filter(|album| !album.local)
        .collect();
    let blocklist = music::music_blocklist_of(pool, artist_id)
        .await?
        .into_iter()
        .map(|row| BlockedRelease {
            title: row.source_title,
            protocol: row.protocol,
            indexer: row.indexer,
            published_date: row.published_date,
            size: row.size.unwrap_or(0),
            info_hash: row.torrent_info_hash,
        })
        .collect();
    let history = music::music_history_of(pool, artist_id, None).await?;
    let files = music::track_files(pool, &TrackFileSelection::Artist(artist_id)).await?;
    let missing_tracks = music::albums_missing_tracks(pool, artist_id).await?;
    let paths: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
    // Lidarr's `DeletedTrackFileSpecification` asks the disk.
    let on_disk: Vec<bool> = tokio::task::spawn_blocking(move || {
        paths
            .iter()
            .map(|path| std::path::Path::new(path).is_file())
            .collect()
    })
    .await
    .unwrap_or_default();
    let mut queued = Vec::new();
    let artist_downloads: Vec<TrackedDownload> = downloads::music_queue_downloads(pool)
        .await?
        .into_iter()
        .filter(|download| download.artist_id == Some(artist_id))
        .collect();
    let releases = queued_releases(pool, &artist_downloads.iter().collect::<Vec<_>>()).await?;
    for download in artist_downloads {
        let Some(release) = releases.get(&download.view.download_id).copied() else {
            continue;
        };
        let (_, format_score) = recorded_formats(
            &profile,
            &formats,
            &download.view.title,
            download.view.total_size,
            release.indexer_flags,
        );
        queued.push(QueuedAlbums {
            album_ids: download.album_ids.clone(),
            quality: music_quality_model(&release.quality),
            format_score,
            failed_pending: download.state == "failedPending",
        });
    }
    let album_facts: Vec<MusicAlbumFacts> = albums
        .iter()
        .map(|album| {
            let of_album: Vec<(&TrackFileRow, bool)> = files
                .iter()
                .zip(on_disk.iter().copied().chain(std::iter::repeat(true)))
                .filter(|(file, _)| file.album_id == Some(album.identity.id))
                .collect();
            // Lidarr scores the album's first file's formats.
            let file_format_score = of_album.first().map_or(0, |(file, _)| {
                track_file_formats(&profile, &formats, file).1
            });
            MusicAlbumFacts {
                identity: album.identity.clone(),
                durations: album.durations,
                files: of_album
                    .iter()
                    .map(|(file, exists)| TrackFileFacts {
                        quality: music_quality_model(&stored_music_quality(
                            file.quality_id,
                            file.revision_version,
                            file.revision_real,
                            file.revision_is_repack,
                        )),
                        release_group: file.release_group.clone(),
                        date_added: file.date_added,
                        exists: *exists,
                    })
                    .collect(),
                tracks_missing: missing_tracks.contains(&album.identity.id),
                file_format_score,
                last_event: None,
                imported_grab: None,
            }
        })
        .collect();
    let mut judge = MusicJudge {
        artist: MusicArtistFacts {
            id: row.id,
            name: row.name.clone(),
            monitored: row.monitored,
            tags: row.tags.clone(),
        },
        profile,
        formats,
        albums: album_facts,
        release_profiles,
        free_space,
        blocklist,
        delay,
        pending: music::music_pending_of(pool, artist_id)
            .await?
            .into_iter()
            .map(|release| PendingAlbums {
                album_ids: release.album_ids,
                publish_date: release.publish_date,
            })
            .collect(),
        queued,
    };
    let events: Vec<(usize, Option<LastAlbumEvent>, Option<ImportedAlbumGrab>)> = judge
        .albums
        .iter()
        .enumerate()
        .map(|(index, album)| {
            let of_album: Vec<&MusicHistoryRow> = history
                .iter()
                .filter(|event| event.album_id == Some(album.identity.id))
                .collect();
            let last = of_album.first().map(|event| last_event(&judge, event));
            (index, last, imported_grab(&of_album))
        })
        .collect();
    for (index, last, imported) in events {
        judge.albums[index].last_event = last;
        judge.albums[index].imported_grab = imported;
    }
    Ok(Some(LoadedArtist {
        row,
        identity,
        albums,
        judge,
    }))
}

/// A stored music quality; an id Lidarr doesn't have reads as unknown.
#[must_use]
pub fn stored_music_quality(
    quality_id: i32,
    version: i16,
    real: i16,
    is_repack: bool,
) -> MusicQualityModel {
    MusicQualityModel {
        quality: MusicQuality::find_by_id(quality_id).unwrap_or(MusicQuality::UNKNOWN),
        revision: Revision {
            version: i32::from(version),
            real: i32::from(real),
            is_repack,
        },
        ..MusicQualityModel::default()
    }
}

fn history_quality(event: &MusicHistoryRow) -> MusicQualityModel {
    stored_music_quality(
        event.quality_id,
        event.revision_version,
        event.revision_real,
        event.revision_is_repack,
    )
}

/// An album's most recent event, scored as Lidarr's
/// `ParseCustomFormat(EntityHistory)`: the title's release group, the
/// data's size and flags.
fn last_event(judge: &MusicJudge, event: &MusicHistoryRow) -> LastAlbumEvent {
    let parsed = parse_album_title(&event.source_title);
    let size = event.data["size"]
        .as_str()
        .and_then(|size| size.parse().ok())
        .unwrap_or(0);
    let flags = event.data["indexerFlags"]
        .as_str()
        .map_or(0, music_flag_bits);
    let title = parsed
        .as_ref()
        .map_or(event.source_title.as_str(), |parsed| {
            parsed.release_title.as_str()
        });
    let group = parsed
        .as_ref()
        .and_then(|parsed| parsed.release_group.as_deref());
    let (_, format_score) = judge.formats_for(title, group, size, flags);
    LastAlbumEvent {
        grabbed: event.event_type == "grabbed",
        date: event.date,
        quality: music_quality_model(&history_quality(event)),
        format_score,
    }
}

/// Lidarr's `AlreadyImportedSpecification` reading: the album's last grab
/// when its download was imported at another quality.
fn imported_grab(of_album: &[&MusicHistoryRow]) -> Option<ImportedAlbumGrab> {
    let grabbed = of_album
        .iter()
        .find(|event| event.event_type == "grabbed")?;
    let imported = of_album.iter().find(|event| {
        event.event_type == "downloadImported" && event.download_id == grabbed.download_id
    })?;
    (history_quality(grabbed) != history_quality(imported)).then(|| ImportedAlbumGrab {
        title: grabbed.source_title.clone(),
        download_id: grabbed.download_id.clone(),
    })
}

/// Lidarr's decision settings: the shared indexer options, completed
/// download handling, the propers setting (D54's) and its own
/// `autoUnmonitorPreviouslyDownloadedTracks` (stored beside the shared
/// media management options; off until set).
///
/// # Errors
/// The database's.
pub async fn music_decision_settings(pool: &PgPool) -> Result<MusicDecisionSettings, sqlx::Error> {
    let indexer = match client_settings::indexer_settings(pool).await {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(%error, "indexer settings unreadable; upstream's defaults used");
            IndexerSettings::default()
        }
    };
    let clients = client_settings::download_client_settings(pool).await?;
    let media = crate::media_settings::media_management(pool).await?;
    let stored = client_settings::media_management_settings(pool).await?;
    Ok(MusicDecisionSettings {
        indexer,
        propers: crate::media_settings::propers(&media),
        completed_download_handling: clients.enable_completed_download_handling,
        auto_unmonitor_deleted: stored
            .get("autoUnmonitorPreviouslyDownloadedTracks")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    })
}

/// Lidarr's interactive search for an album or an artist, best first.
///
/// # Errors
/// [`MusicSearchError::Failed`] for an album or artist that doesn't
/// exist, or a local album or artist (D198), which has nothing to search
/// for.
pub async fn interactive_music_search(
    pool: &PgPool,
    target: MusicTarget,
) -> Result<Vec<MusicDecision>, MusicSearchError> {
    let artist_id = match target {
        MusicTarget::Artist(id) => id,
        MusicTarget::Album(album_id) => {
            let artist_id = music::album_artist(pool, album_id).await?.ok_or_else(|| {
                MusicSearchError::Failed(format!("Album with ID {album_id} does not exist"))
            })?;
            if music::is_local_album(pool, album_id).await? {
                return Err(MusicSearchError::Failed(LOCAL_ALBUM.to_owned()));
            }
            artist_id
        }
    };
    let Some(artist) = load_artist(pool, artist_id).await? else {
        return Err(MusicSearchError::Failed(format!(
            "Artist with ID {artist_id} does not exist"
        )));
    };
    if artist.row.local {
        return Err(MusicSearchError::Failed(LOCAL_ARTIST.to_owned()));
    }
    let mut decisions = search_music(pool, artist, target, Mode::Interactive).await?;
    prioritize_music(&mut decisions, Utc::now());
    Ok(decisions)
}

/// What an interactive search of a local album (D198) says.
pub const LOCAL_ALBUM: &str =
    "This is a local album, not one of MusicBrainz's: there's nothing to search for.";

/// What an interactive search of a local artist (D198) says.
pub const LOCAL_ARTIST: &str =
    "This is a local artist, not one of MusicBrainz's: there's nothing to search for.";

/// Lidarr's `AlbumSearch` or `ArtistSearch`: the artist's music indexers
/// (interactive ones for [`Mode::Interactive`], automatic ones otherwise)
/// searched and their releases decided, deduplicated.
///
/// # Errors
/// The database's.
pub async fn search_music(
    pool: &PgPool,
    artist: LoadedArtist,
    target: MusicTarget,
    mode: Mode,
) -> Result<Vec<MusicDecision>, sqlx::Error> {
    let bulk = MusicBulk::load(pool).await?;
    search_music_in(pool, artist, target, mode, &bulk).await
}

/// How many of the artist's MusicBrainz aliases a search asks the
/// indexers for, in its last tier when the name found nothing (D191):
/// each one is another request per indexer (D192).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasSearch {
    /// Up to the indexers' limit: an interactive search, or one album's
    /// or artist's.
    Full,
    /// Only the first that reads differently from the name: one album of
    /// a search of many (missing, cutoff unmet, several albums), which
    /// would otherwise multiply the requests by every album.
    One,
}

/// The aliases a search of `kind` passes the indexers, from `criteria`'s
/// (the artist's).
fn searched_aliases(criteria: &MusicSearchCriteria, kind: AliasSearch) -> Vec<String> {
    match kind {
        AliasSearch::Full => criteria.aliases.clone(),
        AliasSearch::One => criteria.alias_queries(true).into_iter().take(1).collect(),
    }
}

/// What a search of many albums reads once: the judges' shared parts
/// (the identities with them) and the decision settings.
pub struct MusicBulk {
    pub shared: MusicShared,
    settings: MusicDecisionSettings,
    /// [`AliasSearch::Full`] as loaded; a search of many albums sets
    /// [`AliasSearch::One`].
    pub aliases: AliasSearch,
}

impl MusicBulk {
    /// # Errors
    /// The database's.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        Ok(Self {
            shared: MusicShared::load(pool).await?,
            settings: music_decision_settings(pool).await?,
            aliases: AliasSearch::Full,
        })
    }
}

/// [`search_music`] with what a bulk search loaded once. A local artist,
/// or an album that isn't among the artist's searchable ones (a local
/// album, D198), is searched for nowhere: no decisions.
///
/// # Errors
/// The database's.
pub async fn search_music_in(
    pool: &PgPool,
    artist: LoadedArtist,
    target: MusicTarget,
    mode: Mode,
    bulk: &MusicBulk,
) -> Result<Vec<MusicDecision>, sqlx::Error> {
    if artist.row.local {
        tracing::debug!(
            artist_id = artist.row.id,
            "local artist: nothing to search for"
        );
        return Ok(Vec::new());
    }
    if let MusicTarget::Album(album_id) = target
        && !artist
            .albums
            .iter()
            .any(|album| album.identity.id == album_id)
    {
        tracing::debug!(album_id, "local album: nothing to search for");
        return Ok(Vec::new());
    }
    let interactive = mode == Mode::Interactive;
    let indexers = music_search_indexers(pool, &artist.row.tags, interactive).await?;
    let searched_albums: Vec<&AlbumMatchRow> = match target {
        MusicTarget::Album(album_id) => artist
            .albums
            .iter()
            .filter(|album| album.identity.id == album_id)
            .collect(),
        MusicTarget::Artist(_) => artist
            .albums
            .iter()
            .filter(|album| album.identity.monitored)
            .collect(),
    };
    let mut criteria = MusicSearchCriteria {
        artist_name: artist.row.name.clone(),
        aliases: artist.identity.aliases.clone(),
        album: match (target, searched_albums.first()) {
            (MusicTarget::Album(_), Some(album)) => Some(AlbumQuery {
                title: album.identity.title.clone(),
                disambiguation: album.disambiguation.clone(),
                year: album
                    .identity
                    .release_date
                    .map_or(0, |date| chrono::Datelike::year(&date)),
            }),
            _ => None,
        },
    };
    criteria.aliases = searched_aliases(&criteria, bulk.aliases);
    tracing::info!(artist = %artist.row.name, indexers = indexers.len(), "searching indexers");
    let memos = memos_for(&indexers);
    let releases = dispatch(pool, &indexers, &criteria, &memos).await;
    // Lidarr's `UpdateLastSearchTime`, once an indexer was asked.
    if !indexers.is_empty() {
        let album_ids: Vec<i32> = searched_albums
            .iter()
            .map(|album| album.identity.id)
            .collect();
        music::set_album_last_search(pool, &album_ids, Utc::now()).await?;
    }
    let searched = SearchedMusic {
        artist_id: artist.row.id,
        album_ids: searched_albums
            .iter()
            .map(|album| album.identity.id)
            .collect(),
        album_title: match target {
            MusicTarget::Album(_) => searched_albums
                .first()
                .map(|album| album.identity.title.clone()),
            MusicTarget::Artist(_) => None,
        },
    };
    let context = MusicContext {
        mode,
        searched: Some(searched),
        settings: bulk.settings.clone(),
        now: Utc::now(),
    };
    let decisions = decide_music_in(pool, releases, &context, Some(artist), &bulk.shared).await?;
    Ok(dedupe(decisions))
}

/// Lidarr's `FetchAndParseRssService.Fetch`: every RSS-enabled music
/// indexer not backing off, at once; one failing is logged and skipped.
///
/// # Errors
/// The database's.
pub async fn fetch_music_feeds(
    pool: &PgPool,
) -> Result<Vec<(MusicSource, ReleaseInfo)>, sqlx::Error> {
    let rows: Vec<IndexerRow> = indexers::indexers(pool, Library::Music)
        .await?
        .into_iter()
        .filter(|row| row.definition.enable_rss)
        .collect();
    let rows = crate::search::indexer_health::available(pool, rows).await;
    let mut tasks = JoinSet::new();
    for row in rows {
        let pool = pool.clone();
        tasks.spawn(async move {
            let definition = &row.definition;
            let indexer = match client_cache::music_indexer(
                row.id,
                &definition.implementation,
                &definition.settings,
            ) {
                Ok(indexer) => indexer,
                Err(error) => {
                    tracing::warn!(indexer = %definition.name, %error, "indexer can't be built");
                    return Vec::new();
                }
            };
            let source = source_of(row.id, definition, &indexer);
            let outcome = indexer.fetch_recent_music().await;
            crate::search::indexer_health::record(&pool, row.id, &definition.name, &outcome).await;
            match outcome {
                Ok(releases) => releases
                    .into_iter()
                    .map(|release| (source.clone(), release))
                    .collect(),
                Err(error) => {
                    tracing::warn!(indexer = %definition.name, %error, "indexer feed failed");
                    Vec::new()
                }
            }
        });
    }
    let mut releases = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(found) => releases.extend(found),
            Err(error) => tracing::error!(%error, "indexer feed task failed"),
        }
    }
    Ok(releases)
}

/// The RSS feeds of the music indexers with RSS on, decided as Lidarr's
/// `GetRss` does for `/api/v1/release`, best first.
///
/// # Errors
/// The database's.
pub async fn music_rss_decisions(pool: &PgPool) -> Result<Vec<MusicDecision>, sqlx::Error> {
    let releases = fetch_music_feeds(pool).await?;
    let context = MusicContext {
        mode: Mode::Rss,
        searched: None,
        settings: music_decision_settings(pool).await?,
        now: Utc::now(),
    };
    let mut decisions = decide_music_releases(pool, releases, &context, None).await?;
    prioritize_music(&mut decisions, Utc::now());
    Ok(decisions)
}

/// How a release's title was read and mapped.
pub(crate) enum Mapped {
    /// Nothing an artist could be read from.
    Unparsed,
    /// Several artists have the name: Lidarr's decision maker fails on
    /// the release.
    Ambiguous,
    NoArtist(ParsedAlbumInfo),
    Artist(ParsedAlbumInfo, i32, Vec<i32>),
}

/// Lidarr's `GetAlbumDecisions`: each release parsed (with the search's
/// artist and albums when the title alone doesn't read), mapped to a
/// library artist and its albums (the searched artist first), parsed
/// again with the search's names when that found nothing, and judged as
/// that artist, in order. `searched` is the loaded artist a search was
/// for; any other artist a release maps to is loaded.
///
/// # Errors
/// The database's, loading an artist.
pub async fn decide_music_releases(
    pool: &PgPool,
    releases: Vec<(MusicSource, ReleaseInfo)>,
    context: &MusicContext,
    searched: Option<LoadedArtist>,
) -> Result<Vec<MusicDecision>, sqlx::Error> {
    let shared = MusicShared::load(pool).await?;
    decide_music_in(pool, releases, context, searched, &shared).await
}

/// [`decide_music_releases`] with the shared judge parts (the identities
/// among them) already loaded.
async fn decide_music_in(
    pool: &PgPool,
    releases: Vec<(MusicSource, ReleaseInfo)>,
    context: &MusicContext,
    searched: Option<LoadedArtist>,
    shared: &MusicShared,
) -> Result<Vec<MusicDecision>, sqlx::Error> {
    let identities = &shared.identities;
    let mut loaded: HashMap<i32, LoadedArtist> = HashMap::new();
    if let Some(artist) = searched {
        loaded.insert(artist.row.id, artist);
    }
    let searched_id = context.searched.as_ref().map(|searched| searched.artist_id);
    // Which artists the releases name, so their albums can be loaded.
    for (_, release) in &releases {
        let Some(parsed) = parse_album_title(&release.title) else {
            continue;
        };
        if let Ok(Some(artist)) = find_music::find_artist_by_name(identities, &parsed.artist_name)
            .map(|found| {
                found.or_else(|| {
                    find_music::find_artist_by_name_inexact(identities, &parsed.artist_name)
                })
            })
            && !loaded.contains_key(&artist.id)
            && let Some(other) = load_artist_in(pool, artist.id, shared).await?
        {
            loaded.insert(artist.id, other);
        }
    }
    let mut decisions = Vec::new();
    let target = searched_id.and_then(|id| loaded.get(&id));
    let searched = Searched::of(target, context);
    for (source, release) in releases {
        let mapped = map(identities, &loaded, &searched, &release.title);
        let decision = match mapped {
            Mapped::Unparsed => decide_music(release, source, None, MusicMatch::NoArtist, context),
            Mapped::Ambiguous => Some(unexpected(release, source)),
            Mapped::NoArtist(parsed) => {
                decide_music(release, source, Some(parsed), MusicMatch::NoArtist, context)
            }
            Mapped::Artist(parsed, artist_id, album_ids) => {
                match loaded.get(&artist_id) {
                    Some(artist) => decide_music(
                        release,
                        source,
                        Some(parsed),
                        MusicMatch::Artist(&artist.judge, &album_ids),
                        context,
                    ),
                    // Gone since it was read: as no artist.
                    None => {
                        decide_music(release, source, Some(parsed), MusicMatch::NoArtist, context)
                    }
                }
            }
        };
        decisions.extend(decision);
    }
    Ok(decisions)
}

/// The search's albums as matching reads them.
fn criteria_albums<'a>(
    target: &'a LoadedArtist,
    context: &MusicContext,
) -> Vec<&'a MusicAlbumIdentity> {
    let ids = context
        .searched
        .as_ref()
        .map(|searched| searched.album_ids.as_slice())
        .unwrap_or_default();
    target
        .albums
        .iter()
        .map(|album| &album.identity)
        .filter(|album| ids.contains(&album.id))
        .collect()
}

/// What a search's titles are mapped by: the searched artist, its
/// searched albums and their pattern, made once per search, not per
/// release (D181).
pub(crate) struct Searched<'a> {
    target: Option<&'a LoadedArtist>,
    albums: Vec<MusicAlbumIdentity>,
    pattern: Option<AlbumSearchPattern>,
}

impl<'a> Searched<'a> {
    pub(crate) fn of(target: Option<&'a LoadedArtist>, context: &MusicContext) -> Self {
        let albums: Vec<MusicAlbumIdentity> = target
            .map(|target| {
                criteria_albums(target, context)
                    .into_iter()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let pattern = target.and_then(|target| {
            let titles: Vec<&str> = albums.iter().map(|album| album.title.as_str()).collect();
            AlbumSearchPattern::new(&target.identity.name, &titles)
        });
        Self {
            target,
            albums,
            pattern,
        }
    }
}

/// Lidarr's parse and `Map` for one title, with its second try by the
/// search's names.
pub(crate) fn map(
    identities: &[MusicArtistIdentity],
    loaded: &HashMap<i32, LoadedArtist>,
    searched: &Searched<'_>,
    title: &str,
) -> Mapped {
    let criteria = searched.target.map(|target| MatchCriteria {
        artist: &target.identity,
        albums: &searched.albums,
    });
    let by_criteria = || searched.pattern.as_ref()?.parse(title);
    let parsed = parse_album_title(title)
        .or_else(by_criteria)
        .filter(|parsed| !parsed.artist_name.trim().is_empty());
    let Some(parsed) = parsed else {
        return Mapped::Unparsed;
    };
    let albums_of = |artist: &MusicArtistIdentity| {
        loaded
            .get(&artist.id)
            .map(|loaded| {
                loaded
                    .albums
                    .iter()
                    .map(|album| album.identity.clone())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mapping = match find_music::map_release(&parsed, identities, criteria, albums_of) {
        Ok(mapping) => mapping,
        Err(_) => return Mapped::Ambiguous,
    };
    let found =
        |mapping: &find_music::MusicMapping| mapping.artist.is_some() && !mapping.albums.is_empty();
    // Lidarr parses again by the search's names when the title parsed
    // but mapped to nothing.
    let (parsed, mapping) = match by_criteria() {
        Some(again) if !found(&mapping) && !again.artist_name.trim().is_empty() => {
            match find_music::map_release(&again, identities, criteria, albums_of) {
                Ok(remapped) => (again, remapped),
                Err(_) => return Mapped::Ambiguous,
            }
        }
        _ => (parsed, mapping),
    };
    match mapping.artist {
        None => Mapped::NoArtist(parsed),
        Some(artist) => {
            let ids = mapping.albums.iter().map(|album| album.id).collect();
            Mapped::Artist(parsed, artist.id, ids)
        }
    }
}

/// Lidarr's `DeDupeDecisions`: one decision per guid, the one with the
/// fewest rejections, then the indexer of the highest priority.
fn dedupe(decisions: Vec<MusicDecision>) -> Vec<MusicDecision> {
    let mut kept: Vec<MusicDecision> = Vec::new();
    for decision in decisions {
        match kept
            .iter_mut()
            .find(|known| known.release.guid == decision.release.guid)
        {
            Some(known) => {
                let better = (decision.rejections.len(), decision.source.priority)
                    < (known.rejections.len(), known.source.priority);
                if better {
                    *known = decision;
                }
            }
            None => kept.push(decision),
        }
    }
    kept
}

/// Music indexers enabled for the search kind that share a tag with the
/// artist, or have none, and aren't backing off.
async fn music_search_indexers(
    pool: &PgPool,
    artist_tags: &[i32],
    interactive: bool,
) -> Result<Vec<IndexerRow>, sqlx::Error> {
    let rows: Vec<IndexerRow> = indexers::indexers(pool, Library::Music)
        .await?
        .into_iter()
        .filter(|row| {
            if interactive {
                row.definition.enable_interactive_search
            } else {
                row.definition.enable_automatic_search
            }
        })
        .filter(|row| {
            row.definition.tags.is_empty()
                || row
                    .definition
                    .tags
                    .iter()
                    .any(|tag| artist_tags.contains(tag))
        })
        .collect();
    Ok(crate::search::indexer_health::available(pool, rows).await)
}

/// A music indexer's row as the source of its releases; only its name
/// when the indexer can't be built.
pub(crate) fn music_source(row: &IndexerRow) -> MusicSource {
    let definition = &row.definition;
    match client_cache::music_indexer(row.id, &definition.implementation, &definition.settings) {
        Ok(indexer) => source_of(row.id, definition, &indexer),
        Err(_) => MusicSource {
            id: row.id,
            name: definition.name.clone(),
            priority: definition.priority,
            tags: definition.tags.clone(),
            ..MusicSource::default()
        },
    }
}

fn source_of(
    id: i32,
    definition: &denkeeper_db::indexers::IndexerDefinition,
    indexer: &denkeeper_indexers::Indexer,
) -> MusicSource {
    let torznab = indexer.flavor() == Flavor::Torznab;
    let settings = indexer.settings();
    MusicSource {
        id,
        name: definition.name.clone(),
        priority: definition.priority,
        tags: definition.tags.clone(),
        minimum_seeders: torznab.then_some(settings.minimum_seeders),
        early_release_limit: settings.early_release_limit,
        blocked_till: None,
    }
}

/// Every indexer at once; one failing is logged and contributes nothing.
async fn dispatch(
    pool: &PgPool,
    indexers: &[IndexerRow],
    criteria: &MusicSearchCriteria,
    memos: &SearchMemos,
) -> Vec<(MusicSource, ReleaseInfo)> {
    let mut tasks = JoinSet::new();
    for row in indexers {
        let definition = row.definition.clone();
        let indexer_id = row.id;
        let criteria = criteria.clone();
        let memos = std::sync::Arc::clone(memos);
        let pool = pool.clone();
        tasks.spawn(async move {
            let indexer = match client_cache::music_indexer(
                indexer_id,
                &definition.implementation,
                &definition.settings,
            ) {
                Ok(indexer) => indexer,
                Err(error) => {
                    tracing::warn!(indexer = %definition.name, %error, "indexer can't be built");
                    return Vec::new();
                }
            };
            let source = source_of(indexer_id, &definition, &indexer);
            let outcome = indexer
                .search_music(&criteria, memos.get(&indexer_id))
                .await;
            crate::search::indexer_health::record(&pool, indexer_id, &definition.name, &outcome)
                .await;
            match outcome {
                Ok(releases) => releases
                    .into_iter()
                    .map(|release| (source.clone(), release))
                    .collect(),
                Err(error) => {
                    tracing::warn!(indexer = %definition.name, %error, "indexer search failed");
                    Vec::new()
                }
            }
        });
    }
    let mut releases = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(found) => releases.extend(found),
            Err(error) => tracing::error!(%error, "indexer search task failed"),
        }
    }
    releases
}

/// What a queued music download reads besides the client's view.
#[derive(Debug, Clone, Copy)]
pub(crate) struct QueuedRelease {
    /// The title's quality, else the grab's title's (Lidarr's history
    /// fallback), else Unknown.
    pub quality: MusicQualityModel,
    /// The grab's indexer flags, as Lidarr's bits.
    pub indexer_flags: i32,
    /// The grab was forced (Lidarr's `downloadForced`).
    pub forced: bool,
}

/// The newest grab of `download` and what the queue reads from it.
///
/// # Errors
/// The database's.
pub(crate) async fn queued_release(
    pool: &PgPool,
    download: &TrackedDownload,
) -> Result<QueuedRelease, sqlx::Error> {
    let grabs = music::music_grabs_of_download(pool, &download.view.download_id).await?;
    Ok(queued_release_of(download, grabs.first()))
}

/// [`queued_release`] for several downloads, their grabs read at once: by
/// download id.
///
/// # Errors
/// The database's.
pub(crate) async fn queued_releases(
    pool: &PgPool,
    downloads: &[&TrackedDownload],
) -> Result<HashMap<String, QueuedRelease>, sqlx::Error> {
    let ids: Vec<String> = downloads
        .iter()
        .map(|download| download.view.download_id.clone())
        .collect();
    let grabs: HashMap<String, MusicHistoryRow> = music::music_latest_grabs(pool, &ids)
        .await?
        .into_iter()
        .filter_map(|grab| Some((grab.download_id.clone()?, grab)))
        .collect();
    Ok(downloads
        .iter()
        .map(|download| {
            let id = &download.view.download_id;
            (id.clone(), queued_release_of(download, grabs.get(id)))
        })
        .collect())
}

/// What the queue reads of `download` given its newest grab.
pub(crate) fn queued_release_of(
    download: &TrackedDownload,
    grab: Option<&MusicHistoryRow>,
) -> QueuedRelease {
    let quality = parse_album_title(&download.view.title)
        .or_else(|| grab.and_then(|grab| parse_album_title(&grab.source_title)))
        .map_or_else(MusicQualityModel::default, |parsed| parsed.quality);
    QueuedRelease {
        quality,
        indexer_flags: grab
            .and_then(|grab| grab.data["indexerFlags"].as_str())
            .map_or(0, music_flag_bits),
        forced: grab
            .and_then(|grab| grab.data["downloadForced"].as_str())
            .is_some_and(|forced| forced.trim().eq_ignore_ascii_case("true")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A search of many albums tries one alias, not every one (D192).
    #[test]
    fn bulk_searches_try_one_alias() {
        let criteria = MusicSearchCriteria {
            artist_name: "Made Up Band".to_owned(),
            aliases: vec![
                "made up band".to_owned(),
                "Invented Group".to_owned(),
                "Fictional Ensemble".to_owned(),
            ],
            album: None,
        };
        assert_eq!(
            searched_aliases(&criteria, AliasSearch::Full),
            criteria.aliases
        );
        assert_eq!(
            searched_aliases(&criteria, AliasSearch::One),
            ["Invented Group"],
            "the first that reads differently from the name"
        );
        let unaliased = MusicSearchCriteria {
            aliases: Vec::new(),
            ..criteria
        };
        assert!(searched_aliases(&unaliased, AliasSearch::One).is_empty());
    }
}

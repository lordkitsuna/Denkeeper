//! Radarr's movie search (`ReleaseSearchService.MovieSearch`; D134): the
//! movie's [`MovieJudge`] loaded from the library, its indexers searched
//! with Radarr's requests, every release decided, deduplicated and
//! ordered.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::client_settings::{self, IndexerSettings};
use denkeeper_db::downloads::TrackedDownload;
use denkeeper_db::indexers::{self, IndexerRow};
use denkeeper_db::movies::{
    self, MovieFileRow, MovieHistoryRow, MovieQualityDefinitionRow, MovieQualityProfileRow,
    MovieRow,
};
use denkeeper_db::profiles;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::{DownloadProtocol, Flavor, MovieSearchCriteria, ReleaseInfo};
use denkeeper_matching::find_movie::{MovieIdentity, MovieMatch, MovieMatchType, find_movie};
use denkeeper_parser::movie_language::{MovieIsoLanguage, MovieLanguage};
use denkeeper_parser::movie_title_parser::parse_movie_title;
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::{Condition, CustomFormat};
use denkeeper_profiles::movie_profiles::{as_quality_model, as_quality_profile};
use denkeeper_profiles::quality_profile::QualityProfile;
use denkeeper_profiles::release_profile::ReleaseProfile;
use tokio::task::JoinSet;

use crate::client_cache;
use crate::movie_search::movie_decision::{
    MovieContext, MovieDecision, MovieJudge, MovieSource, decide_movie, file_formats,
    prioritize_movies, stored_quality, unprocessable,
};
use crate::movie_search::movie_specs::{
    Availability, ImportedGrab, LastMovieEvent, MovieDecisionSettings, MovieFacts, MovieFileFacts,
    QueuedMovie, flag_bits,
};
use crate::search::release_search::{SearchMemos, memos_for};
use crate::search::release_specs::{FreeSpace, Mode};

#[derive(Debug, thiserror::Error)]
pub enum MovieSearchError {
    /// Radarr's `SearchFailedException` and missing movies: a 400.
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// A movie with what deciding on its releases reads.
#[derive(Clone)]
pub struct LoadedMovie {
    pub row: MovieRow,
    pub judge: MovieJudge,
    /// Radarr's `GetAcceptableLanguages`: languages of the profile's
    /// positively scored language formats, then the profile's own.
    pub wanted_languages: Vec<i32>,
    /// The movie's history, newest first (Radarr's `FindByMovieId`); a
    /// version's own for a version.
    pub history: Vec<MovieHistoryRow>,
    /// The extra version judged for (D186); `None` for the main one.
    pub version: Option<movies::MovieVersionRow>,
}

/// The movie's file, or the version's, as the upgrade specifications read
/// it; `None` when it has none.
fn movie_file_facts(
    row: &MovieRow,
    file: Option<MovieFileRow>,
    profile: &QualityProfile,
    formats: &[CustomFormat],
) -> Option<MovieFileFacts> {
    let file = file?;
    let (found, format_score) = file_formats(profile, formats, &movie_facts(row), &file);
    let quality = stored_quality(
        file.quality_id,
        file.revision_version,
        file.revision_real,
        file.revision_is_repack,
    );
    Some(MovieFileFacts {
        quality: as_quality_model(&quality),
        format_names: found.into_iter().map(|(_, name)| name).collect(),
        format_score,
        release_group: file.release_group,
        date_added: file.date_added,
    })
}

/// Loads `movie_id`'s judge; `None` when there is no such movie.
///
/// # Errors
/// The database's; a movie whose profile is gone is `RowNotFound`.
pub async fn load_movie(pool: &PgPool, movie_id: i32) -> Result<Option<LoadedMovie>, sqlx::Error> {
    load_movie_in(pool, movie_id, &MovieShared::load(pool).await?).await
}

/// The movies' queue (Radarr's `QueueService`) with the extra version
/// each download is for (D186), read once for the judges of a command
/// rather than once per judge (D192).
pub struct MovieQueue {
    downloads: Vec<TrackedDownload>,
    /// Tracked download id to version id, for the versions' downloads.
    versions: HashMap<i32, i32>,
}

impl MovieQueue {
    /// # Errors
    /// The database's.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let downloads = denkeeper_db::downloads::movie_queue_downloads(pool).await?;
        let ids: Vec<i32> = downloads.iter().map(|row| row.id).collect();
        let versions: HashMap<i32, i32> = movies::download_versions(pool, &ids)
            .await?
            .into_iter()
            .collect();
        Ok(Self {
            downloads,
            versions,
        })
    }

    /// The version a queued download is for; `None` for the main one.
    #[must_use]
    pub fn version_of(&self, tracked_download_id: i32) -> Option<i32> {
        self.versions.get(&tracked_download_id).copied()
    }

    /// `movie_id`'s queued downloads for `version` (`None`: the main
    /// version's).
    #[must_use]
    pub fn of(&self, movie_id: i32, version: Option<i32>) -> Vec<&TrackedDownload> {
        self.downloads
            .iter()
            .filter(|row| row.movie_id == Some(movie_id) && self.version_of(row.id) == version)
            .collect()
    }

    /// The movies with a download of their main version in the queue.
    #[must_use]
    pub fn main_movies(&self) -> Vec<i32> {
        self.downloads
            .iter()
            .filter(|row| self.version_of(row.id).is_none())
            .filter_map(|row| row.movie_id)
            .collect()
    }
}

/// What every movie's judge reads alike: loaded once by a command that
/// judges many movies, rather than per movie.
pub struct MovieShared {
    profiles: Vec<MovieQualityProfileRow>,
    definitions: Vec<MovieQualityDefinitionRow>,
    formats: Vec<CustomFormat>,
    delay_profiles: Vec<profiles::DelayProfile>,
    release_profiles: Vec<ReleaseProfile>,
    media: MediaManagementSettingsResource,
    queue: MovieQueue,
}

impl MovieShared {
    /// # Errors
    /// The database's.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let release_profiles = movies::movie_release_profiles(pool)
            .await?
            .into_iter()
            .map(|profile| ReleaseProfile {
                id: profile.id,
                name: profile.name,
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
            profiles: movies::movie_quality_profiles(pool).await?,
            definitions: movies::movie_quality_definitions(pool).await?,
            formats: profiles::formats_in(pool, Library::Movies).await?,
            delay_profiles: movies::movie_delay_profiles(pool).await?,
            release_profiles,
            media: crate::media_settings::media_management(pool).await?,
            queue: MovieQueue::load(pool).await?,
        })
    }

    /// Reads the queue again: for a command that judges movies one after
    /// another while it, and others, grab.
    ///
    /// # Errors
    /// The database's.
    pub async fn reload_queue(&mut self, pool: &PgPool) -> Result<(), sqlx::Error> {
        self.queue = MovieQueue::load(pool).await?;
        Ok(())
    }
}

/// [`load_movie`] with the shared parts already loaded.
///
/// # Errors
/// The database's; `RowNotFound` for a movie without its profile.
pub async fn load_movie_in(
    pool: &PgPool,
    movie_id: i32,
    shared: &MovieShared,
) -> Result<Option<LoadedMovie>, sqlx::Error> {
    load_judge_in(pool, movie_id, None, shared).await
}

/// The judge of an extra version of `movie_id` (D186): the movie judged
/// by the version's profile against the version's file, downloads and
/// history; `None` when the movie has no such version.
///
/// # Errors
/// The database's; `RowNotFound` for a version without its profile.
pub async fn load_movie_version(
    pool: &PgPool,
    movie_id: i32,
    version_id: i32,
) -> Result<Option<LoadedMovie>, sqlx::Error> {
    let Some(version) = movies::movie_version(pool, movie_id, version_id).await? else {
        return Ok(None);
    };
    load_judge_in(
        pool,
        movie_id,
        Some(version),
        &MovieShared::load(pool).await?,
    )
    .await
}

/// [`load_movie_version`] for a version already read, with the shared
/// parts already loaded.
///
/// # Errors
/// The database's; `RowNotFound` for a version without its profile.
pub async fn load_version_in(
    pool: &PgPool,
    version: movies::MovieVersionRow,
    shared: &MovieShared,
) -> Result<Option<LoadedMovie>, sqlx::Error> {
    load_judge_in(pool, version.movie_id, Some(version), shared).await
}

/// The judges of several extra versions of `movie_id` (those of
/// `versions` that are its), in their order: the movie, its free space,
/// blocklist and version files read once for them all (D192). Empty
/// when there is no such movie.
///
/// # Errors
/// The database's; `RowNotFound` for a version without its profile.
pub async fn load_versions_in(
    pool: &PgPool,
    movie_id: i32,
    versions: Vec<movies::MovieVersionRow>,
    shared: &MovieShared,
) -> Result<Vec<LoadedMovie>, sqlx::Error> {
    let versions: Vec<movies::MovieVersionRow> = versions
        .into_iter()
        .filter(|version| version.movie_id == movie_id)
        .collect();
    if versions.is_empty() {
        return Ok(Vec::new());
    }
    let Some(base) = MovieBase::load(pool, movie_id, shared).await? else {
        return Ok(Vec::new());
    };
    let mut files = movies::movie_version_files(pool, &[movie_id]).await?;
    let mut loaded = Vec::with_capacity(versions.len());
    for version in versions {
        let file = files
            .iter()
            .position(|found| found.version_id == version.id)
            .map(|at| files.swap_remove(at).file);
        loaded.push(judge_of(pool, &base, Some(version), file, shared).await?);
    }
    Ok(loaded)
}

/// What every judge of one movie, its own and its versions', reads
/// alike.
struct MovieBase {
    row: MovieRow,
    /// The delay profile for the movie's tags.
    delay: profiles::DelayProfile,
    free_space: Option<FreeSpace>,
    blocklist: Vec<movies::MovieBlocklistRow>,
}

impl MovieBase {
    /// `None` when there is no such movie.
    async fn load(
        pool: &PgPool,
        movie_id: i32,
        shared: &MovieShared,
    ) -> Result<Option<Self>, sqlx::Error> {
        let Some(row) = movies::movie(pool, movie_id).await? else {
            return Ok(None);
        };
        // Profile 1 always applies when no other does.
        let delay = profiles::DelayProfile::best_for(&shared.delay_profiles, &row.tags)
            .cloned()
            .ok_or(sqlx::Error::RowNotFound)?;
        let media = &shared.media;
        let free_space = if media.skip_free_space_check_when_grabbing || row.path.is_empty() {
            None
        } else {
            let path = row.path.clone();
            let available = tokio::task::spawn_blocking(move || {
                crate::import::import_download::free_space(&path)
            })
            .await
            .ok()
            .flatten();
            available.map(|available| FreeSpace {
                available,
                minimum: i64::from(media.minimum_free_space_when_importing) * 1024 * 1024,
            })
        };
        let blocklist = movies::movie_blocklist_of(pool, movie_id).await?;
        Ok(Some(Self {
            row,
            delay,
            free_space,
            blocklist,
        }))
    }
}

async fn load_judge_in(
    pool: &PgPool,
    movie_id: i32,
    version: Option<movies::MovieVersionRow>,
    shared: &MovieShared,
) -> Result<Option<LoadedMovie>, sqlx::Error> {
    let Some(base) = MovieBase::load(pool, movie_id, shared).await? else {
        return Ok(None);
    };
    let file = match &version {
        None => movies::movie_files(pool, Some(&[movie_id]), None)
            .await?
            .into_iter()
            .next(),
        Some(version) => movies::movie_version_files(pool, &[movie_id])
            .await?
            .into_iter()
            .find(|found| found.version_id == version.id)
            .map(|found| found.file),
    };
    judge_of(pool, &base, version, file, shared).await.map(Some)
}

/// The judge over `base`: the main version's, or `version`'s with its
/// profile, its `file`, history and downloads (D186).
async fn judge_of(
    pool: &PgPool,
    base: &MovieBase,
    version: Option<movies::MovieVersionRow>,
    file: Option<MovieFileRow>,
    shared: &MovieShared,
) -> Result<LoadedMovie, sqlx::Error> {
    let row = &base.row;
    let movie_id = row.id;
    let profile_id = version
        .as_ref()
        .map_or(row.quality_profile_id, |version| version.quality_profile_id);
    let profile_row = shared
        .profiles
        .iter()
        .find(|profile| profile.id == profile_id)
        .ok_or(sqlx::Error::RowNotFound)?;
    let profile = movie_profile(profile_row, &shared.definitions);
    let formats = shared.formats.clone();
    let wanted_languages =
        wanted_languages(&profile_row.format_items, &formats, profile_row.language);
    let delay = base.delay.clone();
    let history = match &version {
        None => movies::movie_history_of(pool, movie_id, None).await?,
        Some(version) => movies::movie_version_history(pool, version.id).await?,
    };
    let file = movie_file_facts(row, file, &profile, &formats);
    let mut facts = movie_facts(row);
    if let Some(version) = &version {
        facts.monitored = row.monitored && version.monitored;
    }
    let mut judge = MovieJudge {
        movie: facts,
        profile,
        profile_language: profile_row.language,
        formats,
        file,
        usenet_enabled: delay.enable_usenet,
        torrent_enabled: delay.enable_torrent,
        preferred_protocol: if delay.preferred_protocol == "torrent" {
            DownloadProtocol::Torrent
        } else {
            DownloadProtocol::Usenet
        },
        release_profiles: shared.release_profiles.clone(),
        free_space: base.free_space,
        blocklist: base.blocklist.clone(),
        last_event: None,
        delay,
        // Held releases are the main version's until versions are
        // searched on their own (D186, 20d).
        pending: if version.is_some() {
            Vec::new()
        } else {
            movies::movie_pending_of(pool, movie_id).await?
        },
        imported_grab: imported_grab(&history),
        queued: Vec::new(),
    };
    judge.last_event = history.first().map(|event| last_event(&judge, event));
    // Each version judges its own downloads only (D186).
    let wanted_version = version.as_ref().map(|version| version.id);
    judge.queued = shared
        .queue
        .of(movie_id, wanted_version)
        .into_iter()
        .filter_map(|row| queued_movie(&judge, &history, row))
        .collect();
    Ok(LoadedMovie {
        row: row.clone(),
        judge,
        wanted_languages,
        history,
        version,
    })
}

/// A movie profile in the shared shape, with its definitions' sizes.
#[must_use]
pub fn movie_profile(
    row: &MovieQualityProfileRow,
    definitions: &[MovieQualityDefinitionRow],
) -> QualityProfile {
    // `MovieSizes` is `'static`.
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
    as_quality_profile(
        row.id,
        &row.name,
        row.upgrade_allowed,
        row.cutoff,
        &row.items,
        (
            row.min_format_score,
            row.cutoff_format_score,
            row.min_upgrade_format_score,
        ),
        &row.format_items,
        &sizes,
    )
}

/// The history spec's view of a row: its quality and its formats' score.
fn last_event(judge: &MovieJudge, event: &MovieHistoryRow) -> LastMovieEvent {
    let quality = stored_quality(
        event.quality_id,
        event.revision_version,
        event.revision_real,
        event.revision_is_repack,
    );
    let (_, format_score) = judge.recorded_formats(
        &event.source_title,
        quality,
        &event.languages,
        history_size(event),
        history_flags(event),
        event.data["indexer"].as_str(),
    );
    LastMovieEvent {
        grabbed: event.event_type == "grabbed",
        date: event.date,
        quality: as_quality_model(&quality),
        format_score,
    }
}

/// A download of the movie as Radarr's queue reads it: the title's quality
/// and languages, the grab's flags, scored in the movie's profile. A title
/// that doesn't parse has nothing to compare and is left out, as Radarr's
/// queue item without a parsed release.
fn queued_movie(
    judge: &MovieJudge,
    history: &[MovieHistoryRow],
    row: &denkeeper_db::downloads::TrackedDownload,
) -> Option<QueuedMovie> {
    let parsed = parse_movie_title(&row.view.title, false)?;
    let languages: Vec<i32> = parsed
        .languages
        .iter()
        .map(|language| language.id)
        .collect();
    let grab = history.iter().find(|event| {
        event.event_type == "grabbed"
            && event.download_id.as_deref() == Some(row.view.download_id.as_str())
    });
    let flags = grab.map_or(0, history_flags);
    let (_, format_score) = judge.recorded_formats(
        &row.view.title,
        parsed.quality,
        &languages,
        row.view.total_size,
        flags,
        row.indexer.as_deref(),
    );
    Some(QueuedMovie {
        quality: as_quality_model(&parsed.quality),
        format_score,
        failed_pending: row.state == "failedPending",
    })
}

/// Radarr's `AlreadyImportedSpecification`'s reading of the history
/// (newest first): the last grab, when a download of it was imported at
/// another quality.
fn imported_grab(history: &[MovieHistoryRow]) -> Option<ImportedGrab> {
    let grabbed = history.iter().find(|event| event.event_type == "grabbed")?;
    let imported = history.iter().find(|event| {
        event.event_type == "downloadFolderImported" && event.download_id == grabbed.download_id
    })?;
    let quality = |event: &MovieHistoryRow| {
        (
            event.quality_id,
            event.revision_version,
            event.revision_real,
            event.revision_is_repack,
        )
    };
    (quality(grabbed) != quality(imported)).then(|| ImportedGrab {
        title: grabbed.source_title.clone(),
        download_id: grabbed.download_id.clone(),
    })
}

/// The history data's `size`; 0 when absent.
#[must_use]
pub fn history_size(event: &MovieHistoryRow) -> i64 {
    event.data["size"]
        .as_str()
        .and_then(|size| size.parse().ok())
        .unwrap_or(0)
}

/// The history data's `indexerFlags` as bits.
#[must_use]
pub fn history_flags(event: &MovieHistoryRow) -> i32 {
    event.data["indexerFlags"].as_str().map_or(0, flag_bits)
}

#[must_use]
pub fn movie_facts(row: &MovieRow) -> MovieFacts {
    MovieFacts {
        id: row.id,
        tmdb_id: row.tmdb_id,
        imdb_id: row.imdb_id.clone(),
        title: row.title.clone(),
        year: row.year,
        monitored: row.monitored,
        minimum_availability: Availability::parse(&row.minimum_availability),
        in_cinemas: row.in_cinemas,
        physical_release: row.physical_release,
        digital_release: row.digital_release,
        runtime: row.runtime,
        original_language: original_language(row.original_language.as_deref()),
        tags: row.tags.clone(),
    }
}

/// Radarr's id for TMDB's language code; English when unknown, as its
/// `MapMovie`.
fn original_language(code: Option<&str>) -> i32 {
    code.and_then(|code| MovieIsoLanguage::find(&code.to_lowercase()))
        .map_or(MovieLanguage::ENGLISH.id, |iso| iso.language.id)
}

fn wanted_languages(
    format_items: &[(i32, i32)],
    formats: &[CustomFormat],
    profile_language: i32,
) -> Vec<i32> {
    let mut wanted: Vec<i32> = Vec::new();
    for format in formats {
        let scored = format_items
            .iter()
            .any(|(id, score)| *id == format.id && *score > 0);
        if !scored {
            continue;
        }
        for specification in &format.specifications {
            if let Condition::Language { value, .. } = &specification.condition
                && !specification.negate
                && *value > 0
                && !wanted.contains(value)
            {
                wanted.push(*value);
            }
        }
    }
    wanted.push(profile_language);
    wanted
}

/// Radarr's search criteria: the movie's ids and year; its title (TMDB's
/// too when another was chosen, D191), original title and translations
/// into wanted languages, blank ones and repeats (ignoring case) left out.
async fn criteria(pool: &PgPool, movie: &LoadedMovie) -> Result<MovieSearchCriteria, sqlx::Error> {
    let translations = movies::translations(pool, &[movie.row.id]).await?;
    let tmdb_title = movies::title_choices(pool, movie.row.id)
        .await?
        .map(|choices| choices.tmdb_title);
    let mut titles: Vec<String> = Vec::new();
    let candidates = [
        Some(movie.row.title.clone()),
        tmdb_title,
        movie.row.original_title.clone(),
    ]
    .into_iter()
    .flatten()
    .chain(
        translations
            .into_iter()
            .filter(|(_, translation)| movie.wanted_languages.contains(&translation.language_id))
            .map(|(_, translation)| translation.title),
    );
    for title in candidates {
        if !title.trim().is_empty()
            && !titles
                .iter()
                .any(|known| known.to_lowercase() == title.to_lowercase())
        {
            titles.push(title);
        }
    }
    Ok(MovieSearchCriteria {
        tmdb_id: movie.row.tmdb_id,
        imdb_id: movie.row.imdb_id.clone(),
        year: movie.row.year,
        scene_titles: titles,
    })
}

/// Movie indexers enabled for the search kind that share a tag with the
/// movie, or have none, and aren't backing off.
pub async fn movie_search_indexers(
    pool: &PgPool,
    movie_tags: &[i32],
    interactive: bool,
) -> Result<Vec<IndexerRow>, sqlx::Error> {
    let rows: Vec<IndexerRow> = indexers::indexers(pool, Library::Movies)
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
                    .any(|tag| movie_tags.contains(tag))
        })
        .collect();
    Ok(crate::search::indexer_health::available(pool, rows).await)
}

/// Radarr's decision settings: the shared indexer options, its own, and
/// the propers setting (D54's, shared with the shows).
///
/// # Errors
/// The database's.
pub async fn movie_decision_settings(pool: &PgPool) -> Result<MovieDecisionSettings, sqlx::Error> {
    let indexer = match client_settings::indexer_settings(pool).await {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(%error, "indexer settings unreadable; upstream's defaults used");
            IndexerSettings::default()
        }
    };
    let movies = client_settings::movie_indexer_settings(pool).await?;
    let media = crate::media_settings::media_management(pool).await?;
    Ok(MovieDecisionSettings {
        indexer,
        availability_delay: movies.availability_delay,
        allow_hardcoded_subs: movies.allow_hardcoded_subs,
        whitelisted_hardcoded_subs: movies.whitelisted_hardcoded_subs,
        propers: crate::media_settings::propers(&media),
        prefer_indexer_flags: movies.prefer_indexer_flags,
    })
}

/// Radarr's interactive search for `movie_id`, best first.
///
/// # Errors
/// [`MovieSearchError::Failed`] for a movie that doesn't exist.
pub async fn interactive_movie_search(
    pool: &PgPool,
    movie_id: i32,
) -> Result<Vec<MovieDecision>, MovieSearchError> {
    let Some(movie) = load_movie(pool, movie_id).await? else {
        return Err(MovieSearchError::Failed(format!(
            "Movie with ID {movie_id} does not exist"
        )));
    };
    let (decisions, _) = search_movie(pool, movie, Mode::Interactive).await?;
    let mut decisions = decisions;
    prioritize_movies(&mut decisions, Utc::now());
    Ok(decisions)
}

/// Radarr's `MovieSearch`: the movie's indexers (interactive ones for
/// [`Mode::Interactive`], automatic ones otherwise) searched and their
/// releases judged, deduplicated; with the judges loaded.
///
/// # Errors
/// The database's.
pub async fn search_movie(
    pool: &PgPool,
    movie: LoadedMovie,
    mode: Mode,
) -> Result<(Vec<MovieDecision>, HashMap<i32, MovieJudge>), sqlx::Error> {
    let bulk = MovieBulk::load(pool).await?;
    search_movie_in(pool, movie, mode, &bulk).await
}

/// What a search of many movies reads once: the judges' shared parts,
/// the library's identities for matching, the decision settings.
pub struct MovieBulk {
    pub shared: MovieShared,
    identities: Vec<MovieIdentity>,
    pub(crate) settings: MovieDecisionSettings,
}

impl MovieBulk {
    /// # Errors
    /// The database's.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        Ok(Self {
            shared: MovieShared::load(pool).await?,
            identities: movies::movie_identities(pool).await?,
            settings: movie_decision_settings(pool).await?,
        })
    }
}

/// [`search_movie`] with what a bulk search loaded once.
///
/// # Errors
/// The database's.
pub async fn search_movie_in(
    pool: &PgPool,
    movie: LoadedMovie,
    mode: Mode,
    bulk: &MovieBulk,
) -> Result<(Vec<MovieDecision>, HashMap<i32, MovieJudge>), sqlx::Error> {
    let movie_id = movie.row.id;
    let interactive = mode == Mode::Interactive;
    let indexers = movie_search_indexers(pool, &movie.row.tags, interactive).await?;
    tracing::info!(movie = %movie.row.title, indexers = indexers.len(), "searching indexers");
    let criteria = criteria(pool, &movie).await?;
    let memos = memos_for(&indexers);
    let releases = dispatch(pool, &indexers, &criteria, &memos).await;
    if !indexers.is_empty() {
        movies::set_movie_last_search_time(pool, movie_id, Utc::now()).await?;
    }
    let context = MovieContext {
        mode,
        searched_movie: Some(movie_id),
        pushed: false,
        settings: bulk.settings.clone(),
        now: Utc::now(),
    };
    let judges = HashMap::from([(movie_id, movie.judge)]);
    let (decisions, judges) = decide_in(
        pool,
        releases,
        &context,
        judges,
        &bulk.identities,
        &bulk.shared,
    )
    .await?;
    Ok((dedupe(decisions), judges))
}

/// What a release's title and ids found.
/// Radarr's `GetDecisions`: each release matched to a library movie (the
/// searched one first) and judged as that movie, in order. `judges` holds
/// those already loaded; the others matched are loaded and returned with
/// them. Releases another movie's ids point to are judged as that movie,
/// which a search then rejects as the wrong one.
///
/// # Errors
/// The database's, loading a judge.
pub async fn decide_movie_releases(
    pool: &PgPool,
    releases: Vec<(MovieSource, ReleaseInfo)>,
    context: &MovieContext,
    judges: HashMap<i32, MovieJudge>,
) -> Result<(Vec<MovieDecision>, HashMap<i32, MovieJudge>), sqlx::Error> {
    let identities = movies::movie_identities(pool).await?;
    let shared = MovieShared::load(pool).await?;
    decide_in(pool, releases, context, judges, &identities, &shared).await
}

/// [`decide_movie_releases`] over identities and shared judge parts
/// already loaded.
async fn decide_in(
    pool: &PgPool,
    releases: Vec<(MovieSource, ReleaseInfo)>,
    context: &MovieContext,
    mut judges: HashMap<i32, MovieJudge>,
    identities: &[MovieIdentity],
    shared: &MovieShared,
) -> Result<(Vec<MovieDecision>, HashMap<i32, MovieJudge>), sqlx::Error> {
    let target = context
        .searched_movie
        .and_then(|id| identities.iter().find(|identity| identity.id == id));
    let matched: Vec<(MovieSource, ReleaseInfo, Matched)> = releases
        .into_iter()
        .map(|(source, release)| {
            let matched = match_release(identities, target, &release);
            (source, release, matched)
        })
        .collect();
    for (_, _, matched) in &matched {
        if let Matched::Movie(_, id, _) = matched
            && !judges.contains_key(id)
            && let Some(other) = load_movie_in(pool, *id, shared).await?
        {
            judges.insert(*id, other.judge);
        }
    }
    let decisions = matched
        .into_iter()
        .filter_map(|(source, release, matched)| match matched {
            Matched::Unparsed(parsed) => decide_movie(release, source, parsed, None, context),
            Matched::Ambiguous(parsed) => Some(unprocessable(release, source, parsed)),
            Matched::Unknown(parsed) => decide_movie(release, source, Some(parsed), None, context),
            Matched::Movie(parsed, id, by) => {
                decide_movie(release, source, Some(parsed), judges.get(&id), context).map(
                    |mut decision| {
                        decision.match_type = Some(by);
                        decision
                    },
                )
            }
        })
        .collect();
    Ok((decisions, judges))
}

enum Matched {
    /// No title parsed (what parsed, if anything).
    Unparsed(Option<ParsedMovieInfo>),
    /// Several movies fit (upstream's `MultipleMoviesFoundException`).
    Ambiguous(ParsedMovieInfo),
    Unknown(ParsedMovieInfo),
    Movie(ParsedMovieInfo, i32, MovieMatchType),
}

/// Radarr's `Map` with search criteria: the indexer's ids first (any
/// library movie), then the searched movie by title.
fn match_release(
    identities: &[MovieIdentity],
    target: Option<&MovieIdentity>,
    release: &ReleaseInfo,
) -> Matched {
    let parsed = parse_movie_title(&release.title, false);
    let Some(parsed) = parsed.filter(|parsed| {
        parsed
            .movie_titles
            .first()
            .is_some_and(|title| !title.trim().is_empty())
    }) else {
        return Matched::Unparsed(parse_movie_title(&release.title, false));
    };
    let imdb_id = release.imdb_id.clone().unwrap_or_default();
    match find_movie(identities, &parsed, &imdb_id, release.tmdb_id, target) {
        MovieMatch::Found { movie_id, by } => Matched::Movie(parsed, movie_id, by),
        MovieMatch::Ambiguous { .. } => Matched::Ambiguous(parsed),
        MovieMatch::NotFound => Matched::Unknown(parsed),
    }
}

/// Radarr's `DeDupeDecisions`: one decision per guid, the one with the
/// fewest rejections, then the indexer of the highest priority.
fn dedupe(decisions: Vec<MovieDecision>) -> Vec<MovieDecision> {
    let mut kept: Vec<MovieDecision> = Vec::new();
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

/// A movie indexer as a release's source; an indexer that can't be built
/// gives only its name, priority and tags.
#[must_use]
pub fn movie_source(row: &IndexerRow) -> MovieSource {
    let definition = &row.definition;
    match client_cache::movie_indexer(row.id, &definition.implementation, &definition.settings) {
        Ok(indexer) => source_of(row.id, definition, &indexer),
        Err(_) => MovieSource {
            id: row.id,
            name: definition.name.clone(),
            priority: definition.priority,
            tags: definition.tags.clone(),
            ..MovieSource::default()
        },
    }
}

fn source_of(
    id: i32,
    definition: &denkeeper_db::indexers::IndexerDefinition,
    indexer: &denkeeper_indexers::Indexer,
) -> MovieSource {
    let torznab = indexer.flavor() == Flavor::Torznab;
    let settings = indexer.settings();
    MovieSource {
        id,
        name: definition.name.clone(),
        priority: definition.priority,
        tags: definition.tags.clone(),
        minimum_seeders: torznab.then_some(settings.minimum_seeders),
        required_flags: if torznab {
            settings.required_flags.clone()
        } else {
            Vec::new()
        },
        multi_languages: settings.multi_languages.clone(),
        blocked_till: None,
    }
}

/// Every indexer at once; one failing is logged and contributes nothing.
async fn dispatch(
    pool: &PgPool,
    indexers: &[IndexerRow],
    criteria: &MovieSearchCriteria,
    memos: &SearchMemos,
) -> Vec<(MovieSource, ReleaseInfo)> {
    let mut tasks = JoinSet::new();
    for row in indexers {
        let definition = row.definition.clone();
        let indexer_id = row.id;
        let criteria = criteria.clone();
        let memos = Arc::clone(memos);
        let pool = pool.clone();
        tasks.spawn(async move {
            let indexer = match client_cache::movie_indexer(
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
                .search_movie(&criteria, memos.get(&indexer_id))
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

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_profiles::custom_format::Specification;

    fn language_format(id: i32, value: i32, negate: bool) -> CustomFormat {
        CustomFormat {
            id,
            name: format!("Language {value}"),
            include_when_renaming: false,
            specifications: vec![Specification {
                name: "Language".to_owned(),
                negate,
                required: false,
                condition: Condition::Language {
                    value,
                    except: false,
                },
            }],
        }
    }

    #[test]
    fn wanted_languages_are_the_scored_language_formats_and_the_profiles() {
        let formats = [
            language_format(1, 2, false),
            language_format(2, 3, false),
            language_format(3, 4, true),
            language_format(4, -2, false),
        ];
        let items = [(1, 10), (2, 0), (3, 10), (4, 10)];
        assert_eq!(wanted_languages(&items, &formats, -1), [2, -1]);
    }

    #[test]
    fn original_languages_are_radarrs_ids() {
        assert_eq!(original_language(Some("fr")), MovieLanguage::FRENCH.id);
        assert_eq!(original_language(None), MovieLanguage::ENGLISH.id);
    }
}

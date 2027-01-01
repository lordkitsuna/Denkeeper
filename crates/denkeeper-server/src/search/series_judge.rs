//! [`SeriesJudge`]: everything one series brings to deciding on releases,
//! loaded once per search or RSS sync (D24, D25).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use chrono::{DateTime, Utc};
use denkeeper_db::blocklist::BlocklistEntry;
use denkeeper_db::downloads::TrackedDownload;
use denkeeper_db::downloads::TrackedState;
use denkeeper_db::history::LatestEvent as HistoryEvent;
use denkeeper_db::history::{self, HistoryEventType};
use denkeeper_db::library::FileQuality;
use denkeeper_db::library::{self, EpisodeFilter, EpisodeView, SeriesSearchInfo};
use denkeeper_db::profiles;
use denkeeper_db::sqlx::PgPool;
use denkeeper_matching::library::SeriesLibrary;
use denkeeper_parser::language::Language;
use denkeeper_parser::quality::QualityModel;
use denkeeper_parser::title_parser::parse_title;
use denkeeper_profiles::custom_format::{CustomFormat, FormatInput, matching_formats};
use denkeeper_profiles::{ProperDownloadTypes, QualityProfile};

use crate::search::grab::VersionedDownload;
use crate::search::languages::{original_language, release_languages, stored_languages};
use crate::search::profile_specs::{self, LatestEvent, Queued, SeriesFacts};
use crate::search::release_comparer::Recorded;

pub struct SeriesJudge {
    pub info: SeriesSearchInfo,
    pub library: Option<SeriesLibrary>,
    pub profile: QualityProfile,
    /// Every episode of the series by id.
    pub episodes: HashMap<i32, EpisodeView>,
    file_qualities: HashMap<i32, QualityModel>,
    /// The media management settings' propers and repacks (D54).
    propers: ProperDownloadTypes,
    /// The season pack upgrade rule (D94).
    season_pack_upgrade: crate::media_settings::SeasonPackUpgrade,
    file_release_groups: HashMap<i32, String>,
    /// When each episode file was added, by id.
    file_dates: HashMap<i32, DateTime<Utc>>,
    queued: Vec<Queued>,
    /// The series' downloads in the queue that are another version's
    /// (the main one's, for an extra version's judge; D192).
    queued_elsewhere: Vec<library::TrackedSeriesDownload>,
    history: HashMap<i32, LatestEvent>,
    blocklist: Vec<BlocklistEntry>,
    /// Every custom format (D27).
    pub formats: Vec<CustomFormat>,
    file_scores: HashMap<i32, i32>,
    /// Each file's languages, when known (D260).
    file_languages: HashMap<i32, Vec<Language>>,
    /// The delay profile for the series' tags (D38).
    pub delay_profile: profiles::DelayProfile,
    /// The series' pending releases (D38).
    pub pending: Vec<denkeeper_db::downloads::PendingRelease>,
    /// Every release profile (D40); which apply depends on the indexer.
    pub release_profiles: Vec<denkeeper_profiles::release_profile::ReleaseProfile>,
    /// The series folder's free space and the minimum to keep, unless the
    /// check is skipped or the space unknown (D94).
    pub free_space: Option<crate::search::release_specs::FreeSpace>,
    /// The ids of the version's files recorded but not on disk, looked for
    /// only with "Unmonitor Deleted Episodes" on; `None` otherwise
    /// (upstream's `RssSync/DeletedEpisodeFileSpecification`).
    pub missing_files: Option<HashSet<i32>>,
    /// "Episode Title Required" with the naming settings it reads; `None`
    /// when it is "never" (D94).
    pub episode_title: Option<EpisodeTitleRule>,
    /// The anime naming format has an absolute episode number (upstream's
    /// `RequiresAbsoluteEpisodeNumber`).
    pub absolute_number_required: bool,
    /// The extra version judged for (D186): its profile, files,
    /// downloads and history; `None` for the main version.
    pub version: Option<library::SeriesVersionRow>,
}

/// Upstream's `EpisodeTitleSpecification` settings.
#[derive(Debug, Clone)]
pub struct EpisodeTitleRule {
    /// "Only for Bulk Season Releases".
    pub bulk_only: bool,
    pub naming: denkeeper_organizer::naming_config::NamingConfig,
}

/// The settings every series' judge reads (D267), read once for a run
/// that loads many.
pub struct SharedSettings {
    formats: Vec<CustomFormat>,
    delay_profiles: Vec<profiles::DelayProfile>,
    release_profiles: Vec<denkeeper_profiles::release_profile::ReleaseProfile>,
    media: denkeeper_api::MediaManagementSettingsResource,
    naming: denkeeper_organizer::NamingConfig,
}

impl SharedSettings {
    /// # Errors
    /// The database's.
    pub async fn load(pool: &PgPool) -> Result<Self, denkeeper_db::sqlx::Error> {
        Ok(Self {
            formats: profiles::custom_formats(pool).await?,
            delay_profiles: profiles::delay_profiles(pool).await?,
            release_profiles: profiles::release_profiles(pool).await?,
            media: crate::media_settings::media_management(pool).await?,
            naming: denkeeper_db::naming_settings::naming_config(pool).await?,
        })
    }
}

impl SeriesJudge {
    /// Whether a release of `quality` scoring `score` in `languages` loses
    /// nothing against the files of `episode_ids` (D257, D260): for each,
    /// its quality and revision (a repack) not lower in the profile, its
    /// custom format score not lower, and every language the file is
    /// known to have among the release's. A file whose quality isn't known
    /// counts as a loss.
    #[must_use]
    pub fn replaces_without_loss(
        &self,
        quality: &QualityModel,
        score: i32,
        languages: &[Language],
        episode_ids: &[i32],
    ) -> bool {
        episode_ids
            .iter()
            .filter_map(|id| self.episodes.get(id)?.episode_file_id)
            .all(|file| {
                self.file_qualities.get(&file).is_some_and(|current| {
                    self.profile.compare_models(quality, current) != std::cmp::Ordering::Less
                        && score >= self.file_scores.get(&file).copied().unwrap_or(0)
                        && self.file_languages.get(&file).is_none_or(|had| {
                            had.iter().all(|language| languages.contains(language))
                        })
                })
            })
    }
}

impl SeriesJudge {
    /// The release profiles for the series and `indexer_id` (upstream's
    /// `EnabledForTags`).
    #[must_use]
    pub fn release_profiles_for(
        &self,
        indexer_id: i32,
    ) -> Vec<&denkeeper_profiles::release_profile::ReleaseProfile> {
        self.release_profiles
            .iter()
            .filter(|profile| profile.applies(&self.info.tags, indexer_id))
            .collect()
    }

    /// The series' judge; `None` when there is no such series. `queue` is
    /// the whole queue (read once per run).
    ///
    /// # Errors
    /// A database error, or a profile that doesn't exist (the foreign key
    /// prevents that).
    pub async fn load(
        pool: &PgPool,
        series_id: i32,
        queue: &[TrackedDownload],
    ) -> Result<Option<Self>, denkeeper_db::sqlx::Error> {
        Self::load_for(pool, series_id, queue, None).await
    }

    /// [`Self::load`] for one version (D186): an extra version's profile,
    /// files, downloads and history, its episodes monitored only while it
    /// is, and no pending releases (they are the main version's); for
    /// `None`, the main version's, leaving the extras' out.
    ///
    /// # Errors
    /// The database's; `RowNotFound` for a profile that's gone.
    pub async fn load_for(
        pool: &PgPool,
        series_id: i32,
        queue: &[TrackedDownload],
        version: Option<library::SeriesVersionRow>,
    ) -> Result<Option<Self>, denkeeper_db::sqlx::Error> {
        let shared = SharedSettings::load(pool).await?;
        Self::load_shared(pool, series_id, queue, version, &shared).await
    }

    /// [`Self::load_for`] with the settings every series shares read once
    /// (D267): an RSS sync loads a judge for each series its feeds name.
    ///
    /// # Errors
    /// As [`Self::load_for`].
    pub async fn load_shared(
        pool: &PgPool,
        series_id: i32,
        queue: &[TrackedDownload],
        version: Option<library::SeriesVersionRow>,
        shared: &SharedSettings,
    ) -> Result<Option<Self>, denkeeper_db::sqlx::Error> {
        let Some(mut info) = library::series_search_info(pool, series_id).await? else {
            return Ok(None);
        };
        if let Some(version) = &version {
            info.quality_profile_id = version.quality_profile_id;
        }
        let library = library::series_library(pool, series_id).await?;
        let original = original_language(info.original_language.as_deref());
        let Some(profile) = profiles::quality_profile(pool, info.quality_profile_id).await? else {
            return Err(denkeeper_db::sqlx::Error::RowNotFound);
        };
        let mut episodes = library::episode_views(
            pool,
            &EpisodeFilter {
                series_ids: Some(vec![series_id]),
                ..EpisodeFilter::default()
            },
        )
        .await?
        .into_iter()
        .map(|episode| (episode.id, episode))
        .collect::<HashMap<i32, EpisodeView>>();
        let formats = shared.formats.clone();
        let files = match &version {
            None => library::episode_file_qualities(pool, series_id).await?,
            Some(version) => {
                let own = library::episode_version_files(pool, series_id, Some(version.id)).await?;
                // The version's files stand where the main ones would.
                let mut held: HashMap<i32, i32> = HashMap::new();
                for file in &own {
                    for episode in &file.episode_ids {
                        held.insert(*episode, file.id);
                    }
                }
                for episode in episodes.values_mut() {
                    episode.episode_file_id = held.get(&episode.id).copied();
                    episode.monitored &= version.monitored;
                }
                own.into_iter()
                    .map(|file| FileQuality {
                        id: file.id,
                        quality: file.quality,
                        release_group: file.release_group,
                        scene_name: file.scene_name,
                        original_file_path: file.original_file_path,
                        relative_path: file.relative_path,
                        size: file.size,
                        languages: file.languages,
                        indexer_flags: file.indexer_flags,
                        indexer: file.indexer,
                        date_added: file.date_added,
                    })
                    .collect()
            }
        };
        let mut file_qualities = HashMap::new();
        let mut file_release_groups = HashMap::new();
        let mut file_scores = HashMap::new();
        let mut file_languages = HashMap::new();
        let mut file_dates = HashMap::new();
        let mut paths = Vec::new();
        for file in files {
            file_dates.insert(file.id, file.date_added);
            let quality = profile_specs::file_quality(&file.quality);
            let (_, score) = file_formats(&profile, &formats, &file, quality.as_ref(), original);
            file_scores.insert(file.id, score);
            let languages = stored_languages(&file.languages);
            if !languages.is_empty() {
                file_languages.insert(file.id, languages);
            }
            if let Some(quality) = quality {
                file_qualities.insert(file.id, quality);
            }
            if let Some(group) = file.release_group {
                file_release_groups.insert(file.id, group);
            }
            paths.push((file.id, file.relative_path));
        }
        let own_queue: Vec<i32> = queue
            .iter()
            .filter(|tracked| tracked.series_id == Some(series_id))
            .map(|tracked| tracked.id)
            .collect();
        let linked: HashMap<i32, i32> = if own_queue.is_empty() {
            HashMap::new()
        } else {
            library::series_download_versions(pool, &own_queue)
                .await?
                .into_iter()
                .collect()
        };
        let version_id = version.as_ref().map(|version| version.id);
        let queued_elsewhere: Vec<library::TrackedSeriesDownload> = queue
            .iter()
            .filter(|tracked| tracked.series_id == Some(series_id))
            .filter(|tracked| linked.get(&tracked.id).copied() != version_id)
            .map(|tracked| library::TrackedSeriesDownload {
                download_id: tracked.view.download_id.clone(),
                title: tracked.view.title.clone(),
                matched_title: tracked.matched_title.clone(),
                version_id: linked.get(&tracked.id).copied(),
            })
            .collect();
        let queued = queue
            .iter()
            .filter(|tracked| {
                tracked.series_id == Some(series_id) && !tracked.episode_ids.is_empty()
            })
            .filter(|tracked| linked.get(&tracked.id).copied() == version_id)
            .filter_map(|tracked| {
                let title = tracked
                    .matched_title
                    .as_deref()
                    .unwrap_or(&tracked.view.title);
                let parsed = parse_title(title)?;
                let titles = episode_titles(&episodes, &tracked.episode_ids);
                let languages = release_languages(&parsed, &[], original, &titles);
                let mut input = FormatInput::from_parsed(&parsed, tracked.view.total_size);
                input.languages = &languages;
                input.original_language = Some(original);
                input.indexer = tracked.indexer.as_deref();
                let (_, format_score) = formats_of(&profile, &formats, &input);
                Some(Queued {
                    episode_ids: tracked.episode_ids.clone(),
                    quality: parsed.quality,
                    format_score,
                    failed_pending: tracked.state == TrackedState::FailedPending,
                })
            })
            .collect();
        let history = history::latest_events_for(pool, series_id, version_id)
            .await?
            .into_iter()
            .filter_map(|event| {
                let format_score = history_score(&profile, &formats, &event, original);
                Some((
                    event.episode_id,
                    LatestEvent {
                        grabbed: event.event_type == HistoryEventType::Grabbed,
                        date: event.date,
                        quality: profile_specs::file_quality(&event.quality)?,
                        format_score,
                    },
                ))
            })
            .collect();
        let blocklist = denkeeper_db::blocklist::series_blocklist(pool, series_id).await?;
        // Profile 1 always applies when no other does.
        let delay_profile = profiles::DelayProfile::best_for(&shared.delay_profiles, &info.tags)
            .cloned()
            .ok_or(denkeeper_db::sqlx::Error::RowNotFound)?;
        let pending = if version.is_some() {
            Vec::new()
        } else {
            denkeeper_db::downloads::series_pending_releases(pool, series_id).await?
        };
        let release_profiles = shared.release_profiles.clone();
        let media = shared.media.clone();
        let propers = crate::media_settings::propers(&media);
        let season_pack_upgrade = crate::media_settings::season_pack_upgrade(&media);
        let free_space = if media.skip_free_space_check_when_grabbing {
            None
        } else if let Some((path, _)) = library::series_location(pool, series_id).await? {
            let available = tokio::task::spawn_blocking(move || crate::disk::free_space(&path))
                .await
                .ok()
                .flatten();
            available.map(|available| crate::search::release_specs::FreeSpace {
                available,
                minimum: crate::media_settings::minimum_free_space_bytes(&media),
            })
        } else {
            None
        };
        // Upstream's `RssSync/DeletedEpisodeFileSpecification` asks the disk.
        let location = if media.auto_unmonitor_previously_downloaded_episodes {
            library::series_location(pool, series_id).await?
        } else {
            None
        };
        let missing_files = match location {
            Some((folder, _)) => {
                let task = tokio::task::spawn_blocking(move || gone_files(&folder, &paths));
                Some(task.await.unwrap_or_default())
            }
            None => None,
        };
        let naming = shared.naming.clone();
        let absolute_number_required =
            denkeeper_organizer::file_name_builder::requires_absolute_episode_number(&naming);
        let episode_title = match media.episode_title_required.as_str() {
            "never" => None,
            required => Some(EpisodeTitleRule {
                bulk_only: required == "bulkSeasonReleases",
                naming,
            }),
        };
        Ok(Some(Self {
            absolute_number_required,
            episode_title,
            free_space,
            missing_files,
            propers,
            season_pack_upgrade,
            pending,
            release_profiles,
            delay_profile,
            formats,
            file_scores,
            blocklist,
            info,
            library,
            profile,
            episodes,
            file_qualities,
            file_languages,
            file_release_groups,
            file_dates,
            queued,
            queued_elsewhere,
            history,
            version,
        }))
    }

    #[must_use]
    pub fn facts(&self) -> SeriesFacts<'_> {
        SeriesFacts {
            profile: &self.profile,
            series_type: self.info.series_type,
            runtime: self.info.runtime,
            episodes: &self.episodes,
            file_qualities: &self.file_qualities,
            file_release_groups: &self.file_release_groups,
            file_scores: &self.file_scores,
            file_dates: &self.file_dates,
            queued: &self.queued,
            history: &self.history,
            propers: self.propers,
            season_pack_upgrade: self.season_pack_upgrade,
        }
    }

    /// Episodes in the queue (upstream's `GetQueuedEpisodeIds`).
    #[must_use]
    pub fn is_queued(&self, episode_id: i32) -> bool {
        self.queued
            .iter()
            .any(|queued| !queued.failed_pending && queued.episode_ids.contains(&episode_id))
    }

    /// The release is already in the queue for another version of the
    /// series (or the main one), by its title or, for a torrent, its info
    /// hash, as for movies (D192): a client would answer a torrent's add
    /// with that download, which isn't this version's to take. A torrent
    /// file's hash, not fetched yet, is checked when it is grabbed.
    #[must_use]
    pub fn queued_elsewhere(&self, release: &denkeeper_indexers::ReleaseInfo) -> bool {
        crate::search::grab::queued_for_another_version(
            &release.title,
            release_hash(release).as_deref(),
            self.version.as_ref().map(|version| version.id),
            self.queued_elsewhere.iter().map(VersionedDownload::from),
        )
    }

    /// The episode is still wanted: it has no file, or its file doesn't
    /// meet the profile's cutoff (upstream's `CutoffNotMet`: the quality
    /// below the cutoff, or the custom format score below the cutoff
    /// score). A file whose quality can't be read isn't wanted again.
    #[must_use]
    pub fn wants(&self, episode: &EpisodeView) -> bool {
        let Some(file_id) = episode.episode_file_id else {
            return true;
        };
        let Some(file) = self.file_qualities.get(&file_id) else {
            return false;
        };
        self.profile.cutoff_not_met(
            denkeeper_profiles::upgradable::Scored {
                quality: file,
                format_score: self.file_score(file_id),
            },
            None,
        )
    }
}

impl SeriesJudge {
    /// Upstream's `BlocklistService.Blocklisted` with `ReleaseComparer`
    /// (D136).
    #[must_use]
    pub fn blocklisted(&self, release: &denkeeper_indexers::ReleaseInfo, indexer: &str) -> bool {
        crate::search::release_comparer::blocklisted(
            self.blocklist.iter().map(|entry| Recorded {
                title: &entry.source_title,
                protocol: &entry.protocol,
                indexer: entry.indexer.as_deref(),
                published_date: entry.published_date,
                size: entry.size.unwrap_or(0),
                torrent_info_hash: entry.torrent_info_hash.as_deref(),
            }),
            release,
            indexer,
        )
    }
}

/// The formats `input` matches (id and name, by name) and their score in
/// the profile (D27).
#[must_use]
pub fn formats_of(
    profile: &QualityProfile,
    formats: &[CustomFormat],
    input: &FormatInput<'_>,
) -> (Vec<(i32, String)>, i32) {
    let matched: Vec<(i32, String)> = matching_formats(formats, input)
        .into_iter()
        .map(|format| (format.id, format.name.clone()))
        .collect();
    let ids: Vec<i32> = matched.iter().map(|(id, _)| *id).collect();
    let score = profile.format_score(&ids);
    (matched, score)
}

/// Upstream's file input: the scene name, else the original file name, else
/// the file name, as the release title; the file's group and size.
pub(crate) fn file_formats(
    profile: &QualityProfile,
    formats: &[CustomFormat],
    file: &FileQuality,
    quality: Option<&QualityModel>,
    original: Language,
) -> (Vec<(i32, String)>, i32) {
    let file_name = |path: &str| path.rsplit(['/', '\\']).next().map(str::to_owned);
    let title = file
        .scene_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| file.original_file_path.as_deref().and_then(file_name))
        .or_else(|| file_name(&file.relative_path));
    let filename = file_name(&file.relative_path);
    let languages = stored_languages(&file.languages);
    let input = FormatInput {
        release_title: title.as_deref(),
        filename: filename.as_deref(),
        release_group: file.release_group.as_deref(),
        source: quality.map(|quality| quality.quality.source),
        resolution: quality.map_or(0, |quality| quality.quality.resolution),
        size: file.size,
        release_type: None,
        languages: &languages,
        original_language: Some(original),
        indexer_flags: file.indexer_flags,
        indexer: file.indexer.as_deref(),
        movie: None,
    };
    formats_of(profile, formats, &input)
}

/// A history event's title as a release (its recorded group first).
fn history_score(
    profile: &QualityProfile,
    formats: &[CustomFormat],
    event: &HistoryEvent,
    original: Language,
) -> i32 {
    let Some(mut parsed) = parse_title(&event.source_title) else {
        return 0;
    };
    if let Some(group) = event
        .data
        .get("releaseGroup")
        .and_then(serde_json::Value::as_str)
    {
        parsed.release_group = Some(group.to_owned());
    }
    let size = event
        .data
        .get("size")
        .and_then(serde_json::Value::as_str)
        .and_then(|size| size.parse().ok())
        .unwrap_or(0);
    // Upstream reads the event's languages; the title's, aggregated, here.
    let languages = release_languages(&parsed, &[], original, &[]);
    let mut input = FormatInput::from_parsed(&parsed, size);
    input.languages = &languages;
    input.original_language = Some(original);
    input.indexer_flags = event
        .data
        .get("indexerFlags")
        .and_then(serde_json::Value::as_str)
        .and_then(indexer_flags_of)
        .unwrap_or(0);
    input.indexer = event
        .data
        .get("indexer")
        .and_then(serde_json::Value::as_str);
    formats_of(profile, formats, &input).1
}

/// History's `indexerFlags`: a number, or upstream's flag names
/// (`"Freeleech, Internal"`).
#[must_use]
pub fn indexer_flags_of(text: &str) -> Option<i32> {
    if let Ok(number) = text.trim().parse() {
        return Some(number);
    }
    const NAMES: [(&str, i32); 9] = [
        ("freeleech", 1),
        ("halfleech", 2),
        ("doubleupload", 4),
        ("internal", 8),
        ("scene", 16),
        ("freeleech75", 32),
        ("freeleech25", 64),
        ("nuked", 128),
        ("subtitles", 256),
    ];
    text.split(',')
        .map(|name| {
            let name = name.trim().to_lowercase();
            NAMES
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, bit)| *bit)
        })
        .try_fold(0, |flags, bit| bit.map(|bit| flags | bit))
}

/// The ids of `files` (id, path relative to `folder`) that aren't on
/// disk. Blocking: call it off the runtime.
fn gone_files(folder: &str, files: &[(i32, String)]) -> HashSet<i32> {
    let folder = Path::new(folder);
    files
        .iter()
        .filter(|(_, relative)| !folder.join(relative).is_file())
        .map(|(id, _)| *id)
        .collect()
}

/// The titles of `ids` among the series' episodes.
pub fn episode_titles<'a>(episodes: &'a HashMap<i32, EpisodeView>, ids: &[i32]) -> Vec<&'a str> {
    ids.iter()
        .filter_map(|id| episodes.get(id)?.title.as_deref())
        .collect()
}

impl SeriesJudge {
    /// A stored file's quality, when it could be read.
    #[must_use]
    pub fn file_quality(&self, file_id: i32) -> Option<&QualityModel> {
        self.file_qualities.get(&file_id)
    }

    /// A stored file's custom format score (0 when unknown).
    #[must_use]
    pub fn file_score(&self, file_id: i32) -> i32 {
        self.file_scores.get(&file_id).copied().unwrap_or(0)
    }
}

/// A torrent release's info hash, lowercase, as a client's download id
/// would be: the feed's, else its magnet's.
fn release_hash(release: &denkeeper_indexers::ReleaseInfo) -> Option<String> {
    if let Some(hash) = release
        .info_hash
        .as_deref()
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
    {
        return Some(hash.to_lowercase());
    }
    let from_url = release
        .download_url
        .as_deref()
        .filter(|url| url.starts_with("magnet:"));
    let magnet = release.magnet_url.as_deref().or(from_url)?;
    denkeeper_download::info_hash_from_magnet(magnet)
        .ok()
        .map(|hash| hash.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use denkeeper_indexers::{DownloadProtocol, IndexerFlags, ReleaseInfo};

    fn release(info_hash: Option<&str>, magnet_url: Option<&str>) -> ReleaseInfo {
        ReleaseInfo {
            guid: "guid".to_owned(),
            title: "Possible.Agents.S01E01.1080p.WEB-DL-VER".to_owned(),
            size: 1,
            download_url: None,
            info_url: None,
            comment_url: None,
            publish_date: chrono::Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).unwrap(),
            languages: Vec::new(),
            movie_languages: Vec::new(),
            tvdb_id: 0,
            tvrage_id: 0,
            tmdb_id: 0,
            imdb_id: None,
            indexer_flags: IndexerFlags::default(),
            protocol: DownloadProtocol::Torrent,
            info_hash: info_hash.map(str::to_owned),
            magnet_url: magnet_url.map(str::to_owned),
            seeders: None,
            peers: None,
        }
    }

    #[test]
    fn gone_files_are_the_ones_not_on_disk() {
        let disk = tempfile::tempdir().unwrap();
        let folder = disk.path().to_str().unwrap().to_owned();
        std::fs::create_dir(disk.path().join("Season 1")).unwrap();
        std::fs::write(disk.path().join("Season 1/s01e01.mkv"), b"video").unwrap();
        let files = [
            (1, "Season 1/s01e01.mkv".to_owned()),
            (2, "Season 1/s01e02.mkv".to_owned()),
            (3, "Season 1".to_owned()),
        ];
        assert_eq!(
            gone_files(&folder, &files),
            HashSet::from([2, 3]),
            "a folder isn't the file"
        );
    }

    #[test]
    fn a_releases_hash_is_the_feeds_else_its_magnets() {
        let hash = "00000000000000000000000000000000000000AB";
        assert_eq!(
            release_hash(&release(Some(hash), None)).as_deref(),
            Some("00000000000000000000000000000000000000ab")
        );
        let magnet = format!("magnet:?xt=urn:btih:{hash}&dn=x");
        assert_eq!(
            release_hash(&release(None, Some(&magnet))).as_deref(),
            Some("00000000000000000000000000000000000000ab")
        );
        assert_eq!(release_hash(&release(Some(" "), None)), None);
        assert_eq!(release_hash(&release(None, None)), None);
    }
}

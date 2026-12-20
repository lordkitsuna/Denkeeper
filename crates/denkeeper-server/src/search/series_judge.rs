//! [`SeriesJudge`]: everything one series brings to deciding on releases,
//! loaded once per search or RSS sync (D24, D25).

use std::collections::HashMap;

use denkeeper_db::blocklist::BlocklistEntry;
use denkeeper_db::downloads::TrackedDownload;
use denkeeper_db::history;
use denkeeper_db::history::LatestEvent as HistoryEvent;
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

use crate::search::languages::{original_language, release_languages, stored_languages};
use crate::search::profile_specs::{self, LatestEvent, Queued, SeriesFacts};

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
    queued: Vec<Queued>,
    history: HashMap<i32, LatestEvent>,
    blocklist: Vec<BlocklistEntry>,
    /// Every custom format (D27).
    pub formats: Vec<CustomFormat>,
    file_scores: HashMap<i32, i32>,
    /// The delay profile for the series' tags (D38).
    pub delay_profile: profiles::DelayProfile,
    /// The series' pending releases (D38).
    pub pending: Vec<denkeeper_db::downloads::PendingRelease>,
    /// Every release profile (D40); which apply depends on the indexer.
    pub release_profiles: Vec<denkeeper_profiles::release_profile::ReleaseProfile>,
    /// The series folder's free space and the minimum to keep, unless the
    /// check is skipped or the space unknown (D94).
    pub free_space: Option<crate::search::release_specs::FreeSpace>,
    /// "Episode Title Required" with the naming settings it reads; `None`
    /// when it is "never" (D94).
    pub episode_title: Option<EpisodeTitleRule>,
}

/// Upstream's `EpisodeTitleSpecification` settings.
#[derive(Debug, Clone)]
pub struct EpisodeTitleRule {
    /// "Only for Bulk Season Releases".
    pub bulk_only: bool,
    pub naming: denkeeper_organizer::naming_config::NamingConfig,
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
        let Some(info) = library::series_search_info(pool, series_id).await? else {
            return Ok(None);
        };
        let library = library::series_library(pool, series_id).await?;
        let original = original_language(info.original_language.as_deref());
        let Some(profile) = profiles::quality_profile(pool, info.quality_profile_id).await? else {
            return Err(denkeeper_db::sqlx::Error::RowNotFound);
        };
        let episodes = library::episode_views(
            pool,
            &EpisodeFilter {
                series_ids: Some(vec![series_id]),
                ..EpisodeFilter::default()
            },
        )
        .await?
        .into_iter()
        .map(|episode| (episode.id, episode))
        .collect();
        let formats = profiles::custom_formats(pool).await?;
        let mut file_qualities = HashMap::new();
        let mut file_release_groups = HashMap::new();
        let mut file_scores = HashMap::new();
        for file in library::episode_file_qualities(pool, series_id).await? {
            let quality = profile_specs::file_quality(&file.quality);
            let (_, score) = file_formats(&profile, &formats, &file, quality.as_ref(), original);
            file_scores.insert(file.id, score);
            if let Some(quality) = quality {
                file_qualities.insert(file.id, quality);
            }
            if let Some(group) = file.release_group {
                file_release_groups.insert(file.id, group);
            }
        }
        let queued = queue
            .iter()
            .filter(|tracked| {
                tracked.series_id == Some(series_id) && !tracked.episode_ids.is_empty()
            })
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
                let (_, format_score) = formats_of(&profile, &formats, &input);
                Some(Queued {
                    episode_ids: tracked.episode_ids.clone(),
                    quality: parsed.quality,
                    format_score,
                    failed_pending: tracked.state == "failedPending",
                })
            })
            .collect();
        let history = history::latest_events(pool, series_id)
            .await?
            .into_iter()
            .filter_map(|event| {
                let format_score = history_score(&profile, &formats, &event, original);
                Some((
                    event.episode_id,
                    LatestEvent {
                        grabbed: event.event_type == "grabbed",
                        date: event.date,
                        quality: profile_specs::file_quality(&event.quality)?,
                        format_score,
                    },
                ))
            })
            .collect();
        let blocklist = denkeeper_db::blocklist::series_blocklist(pool, series_id).await?;
        let delay_profiles = profiles::delay_profiles(pool).await?;
        // Profile 1 always applies when no other does.
        let delay_profile = profiles::DelayProfile::best_for(&delay_profiles, &info.tags)
            .cloned()
            .ok_or(denkeeper_db::sqlx::Error::RowNotFound)?;
        let pending = denkeeper_db::downloads::series_pending_releases(pool, series_id).await?;
        let release_profiles = profiles::release_profiles(pool).await?;
        let media = crate::media_settings::media_management(pool).await?;
        let propers = crate::media_settings::propers(&media);
        let season_pack_upgrade = crate::media_settings::season_pack_upgrade(&media);
        let free_space = if media.skip_free_space_check_when_grabbing {
            None
        } else if let Some((path, _)) = library::series_location(pool, series_id).await? {
            let available = tokio::task::spawn_blocking(move || {
                crate::import::import_download::free_space(&path)
            })
            .await
            .ok()
            .flatten();
            available.map(|available| crate::search::release_specs::FreeSpace {
                available,
                minimum: i64::from(media.minimum_free_space_when_importing) * 1024 * 1024,
            })
        } else {
            None
        };
        let episode_title = match media.episode_title_required.as_str() {
            "never" => None,
            required => Some(EpisodeTitleRule {
                bulk_only: required == "bulkSeasonReleases",
                naming: denkeeper_db::naming_settings::naming_config(pool).await?,
            }),
        };
        Ok(Some(Self {
            episode_title,
            free_space,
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
            file_release_groups,
            queued,
            history,
        }))
    }

    #[must_use]
    pub fn facts(&self) -> SeriesFacts<'_> {
        SeriesFacts {
            profile: &self.profile,
            runtime: self.info.runtime,
            episodes: &self.episodes,
            file_qualities: &self.file_qualities,
            file_release_groups: &self.file_release_groups,
            file_scores: &self.file_scores,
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

    /// The file's quality is below the profile's cutoff, or there is no
    /// file: the episode is still wanted.
    #[must_use]
    pub fn wants(&self, episode: &EpisodeView) -> bool {
        let Some(file) = episode
            .episode_file_id
            .and_then(|id| self.file_qualities.get(&id))
        else {
            return episode.episode_file_id.is_none();
        };
        self.profile.cutoff_not_met(
            denkeeper_profiles::upgradable::Scored {
                quality: file,
                format_score: 0,
            },
            None,
        )
    }
}

impl SeriesJudge {
    /// Upstream's `BlocklistService.Blocklisted` with `ReleaseComparer`: a
    /// torrent by its info hash when it has one, else by title and indexer
    /// (and, for usenet, publish date).
    #[must_use]
    pub fn blocklisted(&self, release: &denkeeper_indexers::ReleaseInfo, indexer: &str) -> bool {
        let same_indexer = |entry: &BlocklistEntry| {
            entry.indexer.as_deref().is_none_or(|blocked| {
                blocked.trim().is_empty() || blocked.eq_ignore_ascii_case(indexer)
            })
        };
        match release.protocol {
            denkeeper_indexers::DownloadProtocol::Torrent => {
                match release
                    .info_hash
                    .as_deref()
                    .filter(|hash| !hash.trim().is_empty())
                {
                    Some(hash) => self.blocklist.iter().any(|entry| {
                        entry
                            .torrent_info_hash
                            .as_deref()
                            .is_some_and(|blocked| blocked.eq_ignore_ascii_case(hash))
                    }),
                    None => self.blocklist.iter().any(|entry| {
                        entry.protocol == "torrent"
                            && entry.source_title == release.title
                            && same_indexer(entry)
                    }),
                }
            }
            denkeeper_indexers::DownloadProtocol::Usenet => self.blocklist.iter().any(|entry| {
                entry.protocol == "usenet"
                    && entry.source_title == release.title
                    && same_indexer(entry)
                    && entry.published_date == Some(release.publish_date)
            }),
        }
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

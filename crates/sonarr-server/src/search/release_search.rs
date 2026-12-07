//! Interactive release search (upstream's `ReleaseSearchService` with the
//! search side of `DownloadDecisionMaker`): criteria from the library,
//! every enabled indexer at once, each release matched (D21) and judged.
//! Matching and seeders first, then the series' quality profile (D24).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::Datelike;
use sonarr_db::downloads;
use sonarr_db::indexers::{self, IndexerRow};
use sonarr_db::library::{self, EpisodeFilter, EpisodeView, SeriesSearchInfo, SeriesType};
use sonarr_db::profiles;
use sonarr_db::sqlx::PgPool;
use sonarr_indexers::{
    Indexer, ReleaseInfo, SearchCriteria, SearchKind, SeriesIds, clean_scene_title,
};
use sonarr_matching::episode_match::match_episodes;
use sonarr_matching::find_series::{IndexerIds, SeriesMatch, find_series};
use sonarr_matching::library::{SeriesIdentity, SeriesLibrary};
use sonarr_parser::parsed_episode_info::ParsedEpisodeInfo;
use sonarr_parser::title_parser::parse_title;
use sonarr_profiles::{ProperDownloadTypes, QualityProfile};
use tokio::task::JoinSet;

use crate::search::profile_specs::{self, Queued, SeriesFacts, Subject};

/// What to search for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchTarget {
    Episode(i32),
    Season { series_id: i32, season_number: i32 },
}

/// Why a search couldn't run (upstream's `SearchFailedException`, 400).
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Database(#[from] sonarr_db::sqlx::Error),
}

/// Upstream's `DownloadRejection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    /// API v5's `DownloadRejectionReason`.
    pub reason: &'static str,
    pub message: String,
    pub temporary: bool,
}

impl Rejection {
    fn permanent(reason: &'static str, message: String) -> Self {
        Self {
            reason,
            message,
            temporary: false,
        }
    }
}

/// One release with what sonarr-rs made of it (upstream's `DownloadDecision`
/// around a `RemoteEpisode`).
#[derive(Debug, Clone)]
pub struct ReleaseDecision {
    pub release: ReleaseInfo,
    pub indexer_id: i32,
    pub indexer: String,
    pub indexer_priority: i32,
    pub parsed: Option<ParsedEpisodeInfo>,
    pub series_id: Option<i32>,
    /// In release order.
    pub episode_ids: Vec<i32>,
    /// The orderings disagreed and only a default chose (D21); grabbing
    /// may go ahead, importing goes to review.
    pub ambiguous: bool,
    pub episode_requested: bool,
    pub download_allowed: bool,
    pub rejections: Vec<Rejection>,
    /// Upstream's `qualityWeight`: the profile's index ×100, then `REAL`
    /// ×10 and the version.
    pub quality_weight: i32,
    ranking: Ranking,
}

/// What upstream's `DownloadDecisionComparer` reads beyond the release.
#[derive(Debug, Clone, Copy, Default)]
struct Ranking {
    quality_index: usize,
    anime: bool,
    episode_count: usize,
    first_episode_number: i32,
    /// Bytes for the runtime at the quality's preferred size, when known.
    preferred_size: Option<i64>,
}

impl ReleaseDecision {
    #[must_use]
    pub fn approved(&self) -> bool {
        self.rejections.is_empty()
    }

    #[must_use]
    pub fn temporarily_rejected(&self) -> bool {
        !self.rejections.is_empty() && self.rejections.iter().all(|rejection| rejection.temporary)
    }
}

/// The search a criteria describes, with the episodes it asks for.
struct Search {
    criteria: SearchCriteria,
    episode_ids: Vec<i32>,
    /// Set for season searches: the season the release must be in.
    season: Option<i32>,
}

/// Searches every indexer with interactive search on (and a tag in common
/// with the series, or none) and judges what they return, best first.
pub async fn interactive_search(
    pool: &PgPool,
    target: SearchTarget,
) -> Result<Vec<ReleaseDecision>, SearchError> {
    let (series_id, episodes, season_search) = match target {
        SearchTarget::Episode(id) => {
            let filter = EpisodeFilter {
                episode_ids: Some(vec![id]),
                ..EpisodeFilter::default()
            };
            let episodes = library::episode_views(pool, &filter).await?;
            let Some(episode) = episodes.first() else {
                return Err(SearchError::Failed(format!(
                    "Episode with ID {id} does not exist"
                )));
            };
            (episode.series_id, episodes, false)
        }
        SearchTarget::Season {
            series_id,
            season_number,
        } => {
            let filter = EpisodeFilter {
                series_ids: Some(vec![series_id]),
                season_number: Some(season_number),
                ..EpisodeFilter::default()
            };
            (
                series_id,
                library::episode_views(pool, &filter).await?,
                true,
            )
        }
    };
    let Some(series) = library::series_search_info(pool, series_id).await? else {
        return Err(SearchError::Failed(format!(
            "Series with ID {series_id} does not exist"
        )));
    };
    if episodes.is_empty() {
        return Ok(Vec::new());
    }
    let searches = if season_search {
        season_searches(&series, &episodes)
    } else {
        episode_searches(&series, &episodes[0])?
    };

    let indexers: Vec<IndexerRow> = indexers::indexers(pool)
        .await?
        .into_iter()
        .filter(|row| row.definition.enable_interactive_search)
        .filter(|row| {
            row.definition.tags.is_empty()
                || row
                    .definition
                    .tags
                    .iter()
                    .any(|tag| series.tags.contains(tag))
        })
        .collect();
    tracing::info!(series = %series.title, indexers = indexers.len(), "searching indexers");

    let identities = library::series_identities(pool).await?;
    let series_library = library::series_library(pool, series_id).await?;
    let profile = profiles::quality_profile(pool, series.quality_profile_id)
        .await?
        .ok_or_else(|| {
            SearchError::Failed(format!(
                "Quality profile with ID {} does not exist",
                series.quality_profile_id
            ))
        })?;
    let all_episodes: HashMap<i32, EpisodeView> = library::episode_views(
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
    let file_qualities: HashMap<i32, _> = library::episode_file_qualities(pool, series_id)
        .await?
        .into_iter()
        .filter_map(|(id, quality)| Some((id, profile_specs::file_quality(&quality)?)))
        .collect();
    let queued = queued_downloads(pool, series_id).await?;
    let facts = SeriesFacts {
        profile: &profile,
        runtime: series.runtime,
        episodes: &all_episodes,
        file_qualities: &file_qualities,
        queued: &queued,
        propers: ProperDownloadTypes::default(),
    };
    let mut decisions = Vec::new();
    for search in &searches {
        let releases = dispatch(&indexers, &search.criteria).await;
        for (indexer, release) in releases {
            decisions.push(decide(
                &DecisionContext {
                    identities: &identities,
                    target: identities.iter().find(|identity| identity.id == series_id),
                    library: series_library.as_ref(),
                    search,
                    facts: &facts,
                    anime: series.series_type == SeriesType::Anime,
                },
                indexer,
                release,
            ));
        }
    }
    let mut decisions = dedupe(decisions);
    prioritize(&mut decisions);
    Ok(decisions)
}

/// The series' downloads in the queue with the quality their titles show
/// (upstream's queue holds the parsed release).
async fn queued_downloads(pool: &PgPool, series_id: i32) -> Result<Vec<Queued>, SearchError> {
    Ok(downloads::queue_downloads(pool)
        .await?
        .into_iter()
        .filter(|tracked| tracked.series_id == Some(series_id) && !tracked.episode_ids.is_empty())
        .filter_map(|tracked| {
            let title = tracked
                .matched_title
                .as_deref()
                .unwrap_or(&tracked.view.title);
            let parsed = parse_title(title)?;
            Some(Queued {
                episode_ids: tracked.episode_ids,
                quality: parsed.quality,
                failed_pending: tracked.state == "failedPending",
            })
        })
        .collect())
}

/// Upstream's `EpisodeSearch` branching, without scene numbering.
fn episode_searches(
    series: &SeriesSearchInfo,
    episode: &EpisodeView,
) -> Result<Vec<Search>, SearchError> {
    let one = |kind| Search {
        criteria: criteria(series, kind),
        episode_ids: vec![episode.id],
        season: None,
    };
    match series.series_type {
        SeriesType::Daily => {
            let air_date = episode
                .air_date
                .ok_or_else(|| SearchError::Failed("Air date is missing".to_owned()))?;
            Ok(vec![one(SearchKind::DailyEpisode { air_date })])
        }
        SeriesType::Anime if episode.season_number == 0 && episode.absolute_number.is_none() => {
            Ok(special_searches(series, std::slice::from_ref(episode)))
        }
        SeriesType::Anime => Ok(vec![one(SearchKind::AnimeEpisode {
            absolute: episode.absolute_number.unwrap_or(0),
            season: episode.season_number,
            episode: episode.episode_number,
        })]),
        SeriesType::Standard if episode.season_number == 0 => {
            Ok(special_searches(series, std::slice::from_ref(episode)))
        }
        SeriesType::Standard => Ok(vec![one(SearchKind::SingleEpisode {
            season: episode.season_number,
            episode: episode.episode_number,
        })]),
    }
}

/// Upstream's `SeasonSearch` branching: anime by season (and by episode
/// while the season is still airing), daily by year, specials by title,
/// one episode as itself, else the season.
fn season_searches(series: &SeriesSearchInfo, episodes: &[EpisodeView]) -> Vec<Search> {
    let ids: Vec<i32> = episodes.iter().map(|episode| episode.id).collect();
    let season = episodes[0].season_number;
    let whole = |kind| Search {
        criteria: criteria(series, kind),
        episode_ids: ids.clone(),
        season: Some(season),
    };
    match series.series_type {
        SeriesType::Anime => {
            let now = chrono::Utc::now();
            let aired: Vec<&EpisodeView> = episodes
                .iter()
                .filter(|episode| episode.air_date_utc.is_some_and(|aired| aired < now))
                .collect();
            let mut searches = Vec::new();
            if season > 0 {
                searches.push(whole(SearchKind::AnimeSeason { season }));
            }
            let soon = now + chrono::Duration::hours(24);
            let all_aired = episodes
                .iter()
                .all(|episode| episode.air_date_utc.is_some_and(|aired| aired <= soon));
            if !all_aired {
                for episode in aired {
                    searches.push(Search {
                        criteria: criteria(
                            series,
                            SearchKind::AnimeEpisode {
                                absolute: episode.absolute_number.unwrap_or(0),
                                season: episode.season_number,
                                episode: episode.episode_number,
                            },
                        ),
                        episode_ids: ids.clone(),
                        season: Some(season),
                    });
                }
            }
            searches
        }
        SeriesType::Daily => {
            let mut years: Vec<i32> = episodes
                .iter()
                .filter_map(|episode| episode.air_date.map(|date| date.year()))
                .collect();
            years.sort_unstable();
            years.dedup();
            years
                .into_iter()
                .map(|year| whole(SearchKind::DailySeason { year }))
                .collect()
        }
        SeriesType::Standard if season == 0 => special_searches(series, episodes),
        SeriesType::Standard if episodes.len() == 1 => vec![whole(SearchKind::SingleEpisode {
            season,
            episode: episodes[0].episode_number,
        })],
        SeriesType::Standard => vec![whole(SearchKind::Season { season })],
    }
}

/// Upstream's `SearchSpecial`: `<series> <episode title>` queries, then each
/// episode by its numbers.
fn special_searches(series: &SeriesSearchInfo, episodes: &[EpisodeView]) -> Vec<Search> {
    let ids: Vec<i32> = episodes.iter().map(|episode| episode.id).collect();
    let titles = scene_titles(series);
    let mut queries: Vec<String> = Vec::new();
    for episode in episodes {
        let Some(title) = episode
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        else {
            continue;
        };
        for series_title in &titles {
            let query = format!(
                "{} {}",
                clean_scene_title(series_title),
                clean_scene_title(title)
            );
            if !queries
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&query))
            {
                queries.push(query);
            }
        }
    }
    let mut searches = vec![Search {
        criteria: criteria(
            series,
            SearchKind::Special {
                episode_query_titles: queries,
            },
        ),
        episode_ids: ids.clone(),
        season: None,
    }];
    for episode in episodes {
        searches.push(Search {
            criteria: criteria(
                series,
                SearchKind::SingleEpisode {
                    season: episode.season_number,
                    episode: episode.episode_number,
                },
            ),
            episode_ids: ids.clone(),
            season: None,
        });
    }
    searches
}

/// The series' title first, then its alternate titles.
fn scene_titles(series: &SeriesSearchInfo) -> Vec<String> {
    let mut titles = vec![series.title.clone()];
    for title in &series.alternate_titles {
        if !titles.iter().any(|known| known.eq_ignore_ascii_case(title)) {
            titles.push(title.clone());
        }
    }
    titles
}

fn criteria(series: &SeriesSearchInfo, kind: SearchKind) -> SearchCriteria {
    SearchCriteria {
        series: SeriesIds {
            tvdb_id: series.tvdb_id.unwrap_or(0),
            tvrage_id: series.tvrage_id.unwrap_or(0),
            tvmaze_id: series.tvmaze_id.unwrap_or(0),
            imdb_id: series.imdb_id.clone(),
            tmdb_id: series.tmdb_id.unwrap_or(0),
        },
        is_anime: series.series_type == SeriesType::Anime,
        scene_titles: scene_titles(series),
        season_scene_titles: Vec::new(),
        kind,
    }
}

/// Which indexer a release came from.
#[derive(Debug, Clone)]
struct Source {
    id: i32,
    name: String,
    priority: i32,
    minimum_seeders: Option<i32>,
}

/// Every indexer at once; one failing is logged and contributes nothing,
/// as upstream's `DispatchIndexer`.
async fn dispatch(
    indexers: &[IndexerRow],
    criteria: &SearchCriteria,
) -> Vec<(Source, ReleaseInfo)> {
    let mut tasks = JoinSet::new();
    for row in indexers {
        let definition = row.definition.clone();
        let criteria = criteria.clone();
        let source = Source {
            id: row.id,
            name: definition.name.clone(),
            priority: definition.priority,
            minimum_seeders: None,
        };
        tasks.spawn(async move {
            let indexer = match Indexer::new(&definition.implementation, &definition.settings) {
                Ok(indexer) => indexer,
                Err(error) => {
                    tracing::warn!(indexer = %definition.name, %error, "indexer can't be built");
                    return Vec::new();
                }
            };
            let source = Source {
                minimum_seeders: (indexer.flavor() == sonarr_indexers::Flavor::Torznab)
                    .then(|| indexer.settings().minimum_seeders),
                ..source
            };
            match indexer.search(&criteria).await {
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

struct DecisionContext<'a> {
    identities: &'a [SeriesIdentity],
    target: Option<&'a SeriesIdentity>,
    library: Option<&'a SeriesLibrary>,
    search: &'a Search,
    facts: &'a SeriesFacts<'a>,
    anime: bool,
}

/// Upstream's search decision for one release: parse, map to the searched
/// series first, then the specifications that need no quality profile.
fn decide(context: &DecisionContext<'_>, source: Source, release: ReleaseInfo) -> ReleaseDecision {
    let mut decision = ReleaseDecision {
        indexer_id: source.id,
        indexer: source.name.clone(),
        indexer_priority: source.priority,
        parsed: None,
        series_id: None,
        episode_ids: Vec::new(),
        ambiguous: false,
        episode_requested: false,
        download_allowed: false,
        rejections: Vec::new(),
        quality_weight: 0,
        ranking: Ranking::default(),
        release,
    };
    let Some(parsed) = parse_title(&decision.release.title)
        .filter(|parsed| !parsed.series_title.trim().is_empty())
    else {
        decision.rejections.push(Rejection::permanent(
            "unableToParse",
            "Unable to parse release".to_owned(),
        ));
        return decision;
    };
    let ids = IndexerIds {
        tvdb_id: decision.release.tvdb_id,
        tmdb_id: 0,
        tvrage_id: decision.release.tvrage_id,
        imdb_id: decision.release.imdb_id.clone(),
    };
    let found = find_series(context.identities, &parsed, &ids, context.target);
    let target_id = context.target.map(|identity| identity.id);
    match found {
        SeriesMatch::Found { series_id, .. } if Some(series_id) == target_id => {
            decision.series_id = Some(series_id);
            if let Some(library) = context.library {
                let matched = match_episodes(library, &parsed);
                decision.episode_ids = matched.episode_ids();
                decision.ambiguous = matched.is_ambiguous();
            }
        }
        SeriesMatch::Found { series_id, .. } => {
            decision.series_id = Some(series_id);
            decision.rejections.push(Rejection::permanent(
                "wrongSeries",
                "Wrong series".to_owned(),
            ));
        }
        SeriesMatch::Ambiguous { .. } => decision.rejections.push(Rejection::permanent(
            "matchesAnotherSeries",
            "Release matches multiple series".to_owned(),
        )),
        SeriesMatch::NotFound => decision.rejections.push(Rejection::permanent(
            "unknownSeries",
            "Unknown Series".to_owned(),
        )),
    }
    if decision.series_id.is_some() && decision.rejections.is_empty() {
        if decision.episode_ids.is_empty() {
            decision.rejections.push(Rejection::permanent(
                "unknownEpisode",
                "Unable to identify correct episode(s) using release name and scene mappings"
                    .to_owned(),
            ));
        } else {
            decision.download_allowed = true;
            let requested: HashSet<i32> = context.search.episode_ids.iter().copied().collect();
            decision.episode_requested =
                decision.episode_ids.iter().any(|id| requested.contains(id));
            if !decision.episode_requested {
                let (reason, message) = if context.search.season.is_some() {
                    ("wrongSeason", "Wrong season")
                } else {
                    ("wrongEpisode", "Episode wasn't requested")
                };
                decision
                    .rejections
                    .push(Rejection::permanent(reason, message.to_owned()));
            }
        }
    }
    if decision.download_allowed {
        judge_by_profile(context, &mut decision, &parsed);
    }
    if let (Some(minimum), Some(seeders)) = (source.minimum_seeders, decision.release.seeders) {
        if seeders < minimum {
            decision.rejections.push(Rejection::permanent(
                "minimumSeeders",
                format!("Not enough seeders: {seeders}. Minimum seeders: {minimum}"),
            ));
        }
    }
    decision.parsed = Some(parsed);
    decision
}

/// Upstream's `DeDupeDecisions`: one per guid, the one with the fewest
/// rejections, then the higher priority indexer (lower number).
fn dedupe(decisions: Vec<ReleaseDecision>) -> Vec<ReleaseDecision> {
    let mut kept: Vec<ReleaseDecision> = Vec::with_capacity(decisions.len());
    for decision in decisions {
        match kept
            .iter_mut()
            .find(|known| known.release.guid == decision.release.guid)
        {
            Some(known) => {
                let better = (decision.rejections.len(), decision.indexer_priority)
                    < (known.rejections.len(), known.indexer_priority);
                if better {
                    *known = decision;
                }
            }
            None => kept.push(decision),
        }
    }
    kept
}

/// The profile's specifications, `qualityWeight` and what ordering reads.
fn judge_by_profile(
    context: &DecisionContext<'_>,
    decision: &mut ReleaseDecision,
    parsed: &ParsedEpisodeInfo,
) {
    let facts = context.facts;
    let quality = parsed.quality;
    let subject = Subject {
        quality: &quality,
        full_season: parsed.full_season,
        special: parsed.special,
        size: decision.release.size,
        publish_date: decision.release.publish_date,
        episode_ids: &decision.episode_ids,
    };
    for (reason, message) in profile_specs::profile_rejections(facts, &subject) {
        decision
            .rejections
            .push(Rejection::permanent(reason, message));
    }
    let quality_index = facts.profile.index_of(quality.quality.id, false).index;
    decision.quality_weight = i32::try_from(quality_index).unwrap_or(i32::MAX / 100) * 100
        + quality.revision.real * 10
        + quality.revision.version;
    let episodes: Vec<&EpisodeView> = decision
        .episode_ids
        .iter()
        .filter_map(|id| facts.episodes.get(id))
        .collect();
    let runtime: i32 = if episodes.is_empty() {
        facts.runtime
    } else {
        episodes
            .iter()
            .map(|episode| {
                episode
                    .runtime
                    .filter(|minutes| *minutes > 0)
                    .unwrap_or(facts.runtime)
            })
            .sum()
    };
    decision.ranking = Ranking {
        quality_index,
        anime: context.anime,
        episode_count: decision.episode_ids.len(),
        first_episode_number: episodes
            .iter()
            .map(|episode| episode.episode_number)
            .min()
            .unwrap_or(0),
        preferred_size: preferred_size(facts.profile, &quality, runtime),
    };
}

/// Bytes at the quality's preferred size for `runtime` minutes.
fn preferred_size(
    profile: &QualityProfile,
    quality: &sonarr_parser::quality::QualityModel,
    runtime: i32,
) -> Option<i64> {
    let preferred = profile.sizes_for(quality.quality).preferred_size?;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "at most 1000 MB per minute"
    )]
    let per_minute = (preferred * 1024.0 * 1024.0) as i64;
    (runtime > 0).then(|| per_minute * i64::from(runtime))
}

/// Upstream's `PrioritizeDecisions`: per series in order of appearance, best
/// first by `DownloadDecisionComparer`; releases of no series after them in
/// their order.
fn prioritize(decisions: &mut [ReleaseDecision]) {
    let mut series_order: Vec<i32> = Vec::new();
    for decision in decisions.iter() {
        if let Some(id) = decision.series_id {
            if !series_order.contains(&id) {
                series_order.push(id);
            }
        }
    }
    let rank = |decision: &ReleaseDecision| match decision.series_id {
        Some(id) => series_order
            .iter()
            .position(|known| *known == id)
            .unwrap_or(0),
        None => series_order.len(),
    };
    decisions.sort_by(|a, b| {
        rank(a).cmp(&rank(b)).then_with(|| {
            if a.series_id.is_some() {
                compare_decisions(b, a)
            } else {
                Ordering::Equal
            }
        })
    });
}

/// Upstream's `DownloadDecisionComparer` (greater is better): quality and
/// revision, custom format score (always 0), protocol (D24: one), season
/// packs, episode count, first episode number, indexer priority, seeders
/// and peers for torrents, age for usenet, size near the preferred one.
fn compare_decisions(a: &ReleaseDecision, b: &ReleaseDecision) -> Ordering {
    let (x, y) = (&a.ranking, &b.ranking);
    let quality = || {
        x.quality_index.cmp(&y.quality_index).then_with(|| {
            let revision = |decision: &ReleaseDecision| {
                decision
                    .parsed
                    .as_ref()
                    .map(|parsed| parsed.quality.revision)
            };
            revision(a).cmp(&revision(b))
        })
    };
    let full_season = |decision: &ReleaseDecision| {
        decision
            .parsed
            .as_ref()
            .is_some_and(|parsed| parsed.full_season)
    };
    let episode_count = || {
        full_season(a).cmp(&full_season(b)).then_with(|| {
            if x.anime && y.anime {
                x.episode_count.cmp(&y.episode_count)
            } else {
                y.episode_count.cmp(&x.episode_count)
            }
        })
    };
    let torrent = |decision: &ReleaseDecision| {
        decision.release.protocol == sonarr_indexers::DownloadProtocol::Torrent
    };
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
        if torrent(a) || torrent(b) {
            return Ordering::Equal;
        }
        age_score(a).cmp(&age_score(b))
    };
    let size = |decision: &ReleaseDecision| {
        const STEP: i64 = 200 * 1024 * 1024;
        match decision.ranking.preferred_size {
            Some(preferred) => -((decision.release.size - preferred) / STEP * STEP).abs(),
            None => decision.release.size / STEP * STEP,
        }
    };
    quality()
        .then_with(episode_count)
        .then_with(|| y.first_episode_number.cmp(&x.first_episode_number))
        .then_with(|| b.indexer_priority.cmp(&a.indexer_priority))
        .then_with(peers)
        .then_with(age)
        .then_with(|| size(a).cmp(&size(b)))
}

#[expect(clippy::cast_possible_truncation, reason = "log10 of an i32")]
fn log10_rounded(count: i32) -> i32 {
    f64::from(count).log10().round() as i32
}

/// Upstream's `CompareAgeIfUsenet` score: newer is better.
fn age_score(decision: &ReleaseDecision) -> i64 {
    let age = chrono::Utc::now() - decision.release.publish_date;
    if age.num_minutes() < 60 {
        1000
    } else if age.num_hours() <= 24 {
        100
    } else if age.num_days() <= 7 {
        10
    } else {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            reason = "days"
        )]
        let score = -((age.num_days() as f64).log10().round() as i64);
        score
    }
}

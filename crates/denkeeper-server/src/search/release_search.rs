//! Release search and decisions (upstream's `ReleaseSearchService` and
//! `DownloadDecisionMaker`): criteria from the library, every enabled
//! indexer at once, each release matched (D21) and judged: matching and
//! seeders first, then the specifications of the mode (D24, D25).

use crate::search::indexer_dispatch::{self, IndexerQuery};
use crate::search::languages::{original_language, release_languages, unmatched_release_languages};
use crate::search::series_judge::episode_titles;
use denkeeper_parser::language::Language;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::Datelike;
use denkeeper_db::client_settings::{self, IndexerSettings};
use denkeeper_db::downloads;
use denkeeper_db::indexers::IndexerRow;
use denkeeper_db::library::{self, EpisodeFilter, EpisodeView, SeriesSearchInfo, SeriesType};
use denkeeper_db::sqlx::PgPool;
use denkeeper_indexers::{
    Indexer, ReleaseInfo, SearchCriteria, SearchKind, SearchMemo, SeriesIds, clean_scene_title,
};
use denkeeper_matching::episode_match::match_episodes;
use denkeeper_matching::find_series::{IndexerIds, SeriesMatch, find_series};
use denkeeper_matching::library::SeriesIdentity;
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::title_parser::parse_title;
use denkeeper_profiles::{ProperDownloadTypes, QualityProfile};

use crate::search::common_specs;
use crate::search::profile_specs::{self, Subject};
use crate::search::release_specs::{self, Mode, ReleaseFacts};
use crate::search::series_judge::SeriesJudge;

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
    Database(#[from] denkeeper_db::sqlx::Error),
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

/// One release with what Denkeeper made of it (upstream's `DownloadDecision`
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
    /// The custom formats matched (id, name; by name) and their score in
    /// the series' profile (D27).
    pub custom_formats: Vec<(i32, String)>,
    pub custom_format_score: i32,
    /// Upstream's `RemoteEpisode.Languages` (aggregated; empty before the
    /// title is parsed).
    pub languages: Vec<Language>,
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
    /// The release's protocol is the delay profile's preferred one.
    preferred_protocol: bool,
    /// In a season search, the release holds the season's wanted episodes
    /// (D195); always false outside one.
    covers_season: bool,
    /// Propers and repacks are set to "do not prefer": upstream's
    /// `CompareQuality` then ranks by the quality alone, not the revision.
    ignore_revisions: bool,
}

/// How [`prioritize`] orders a run's releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionOrder {
    /// Upstream's `DownloadDecisionComparer` alone: RSS, episode searches,
    /// pushed releases and interactive results.
    Upstream,
    /// A season search (D195): releases covering the season's wanted
    /// episodes first, whatever their quality or custom format score, then
    /// the rest; each part in upstream's order.
    SeasonPacksFirst,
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

    /// Judged in a season search, the release is a season pack or holds
    /// every searched episode still wanted (D195).
    #[must_use]
    pub fn covers_season(&self) -> bool {
        self.ranking.covers_season
    }
}

/// The search a criteria describes, with the episodes it asks for.
pub struct Search {
    pub criteria: SearchCriteria,
    pub episode_ids: Vec<i32>,
    /// Set for season searches: the season the release must be in.
    pub season: Option<i32>,
}

/// One search memo per indexer, shared by every query of a search run
/// (D10: an identical query is sent once).
pub type SearchMemos = Arc<HashMap<i32, SearchMemo>>;

/// The shows' indexers enabled for the mode that share a tag with the
/// series, or have none ([`indexer_dispatch::search_indexers`]).
pub async fn search_indexers(
    pool: &PgPool,
    series_tags: &[i32],
    interactive: bool,
) -> Result<Vec<IndexerRow>, denkeeper_db::sqlx::Error> {
    indexer_dispatch::search_indexers(
        pool,
        denkeeper_profiles::Library::Series,
        series_tags,
        interactive,
    )
    .await
}

/// A fresh memo for each of `indexers`.
#[must_use]
pub fn memos_for(indexers: &[IndexerRow]) -> SearchMemos {
    Arc::new(
        indexers
            .iter()
            .map(|row| (row.id, SearchMemo::default()))
            .collect(),
    )
}

/// Requests a run's memos sent.
#[must_use]
pub fn requests_sent(memos: &SearchMemos) -> usize {
    memos.values().map(SearchMemo::requests).sum()
}

/// Searches every indexer with interactive search on (and a tag in common
/// with the series, or none) and judges what they return, best first.
pub async fn interactive_search(
    pool: &PgPool,
    target: SearchTarget,
) -> Result<Vec<ReleaseDecision>, SearchError> {
    interactive_search_for(pool, target, None).await
}

/// [`interactive_search`] for an extra version of the series (D186),
/// judged by the version's judge; `None` for the main version.
///
/// # Errors
/// As [`interactive_search`]; a version that isn't the series'.
pub async fn interactive_search_for(
    pool: &PgPool,
    target: SearchTarget,
    version: Option<library::SeriesVersionRow>,
) -> Result<Vec<ReleaseDecision>, SearchError> {
    interactive_search_with(pool, target, version, None).await
}

/// [`interactive_search`] by the user's own words (D191; Sonarr forum
/// 41230): one text search on each indexer instead of the series' ids
/// and titles, its releases judged for the episode or season as usual.
///
/// # Errors
/// As [`interactive_search`].
pub async fn interactive_search_text(
    pool: &PgPool,
    target: SearchTarget,
    query: &str,
) -> Result<Vec<ReleaseDecision>, SearchError> {
    interactive_search_with(pool, target, None, Some(query)).await
}

async fn interactive_search_with(
    pool: &PgPool,
    target: SearchTarget,
    version: Option<library::SeriesVersionRow>,
    query: Option<&str>,
) -> Result<Vec<ReleaseDecision>, SearchError> {
    let searched_season = match target {
        SearchTarget::Season { season_number, .. } => Some(season_number),
        SearchTarget::Episode(_) => None,
    };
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
    if version
        .as_ref()
        .is_some_and(|version| version.series_id != series_id)
    {
        return Err(SearchError::Failed(
            "The version isn't the series'".to_owned(),
        ));
    }
    let queue = downloads::queue_downloads(pool).await?;
    let Some(judge) = SeriesJudge::load_for(pool, series_id, &queue, version).await? else {
        return Err(SearchError::Failed(format!(
            "Series with ID {series_id} does not exist"
        )));
    };
    if episodes.is_empty() {
        return Ok(Vec::new());
    }
    let searches = if let Some(query) = query {
        vec![Search {
            criteria: criteria(
                &judge.info,
                SearchKind::Text {
                    query: query.to_owned(),
                },
            ),
            episode_ids: episodes.iter().map(|episode| episode.id).collect(),
            season: searched_season,
        }]
    } else if season_search {
        season_searches(&judge.info, &episodes)
    } else {
        episode_searches(&judge.info, &episodes[0])?
    };
    let indexers = search_indexers(pool, &judge.info.tags, true).await?;
    tracing::info!(series = %judge.info.title, indexers = indexers.len(), "searching indexers");
    let identities = library::series_identities(pool).await?;
    let memos = memos_for(&indexers);
    let mut decisions = Vec::new();
    for search in &searches {
        decisions.extend(
            run_search(
                pool,
                &identities,
                &judge,
                &indexers,
                search,
                Mode::Interactive,
                &memos,
            )
            .await,
        );
    }
    let mut decisions = dedupe(decisions);
    prioritize(&mut decisions, DecisionOrder::Upstream);
    Ok(decisions)
}

/// One search on every indexer, each release judged (not deduplicated or
/// ordered: callers gather several searches first).
pub async fn run_search(
    pool: &PgPool,
    identities: &[SeriesIdentity],
    judge: &SeriesJudge,
    indexers: &[IndexerRow],
    search: &Search,
    mode: Mode,
    memos: &SearchMemos,
) -> Vec<ReleaseDecision> {
    let releases = indexer_dispatch::dispatch(
        pool,
        indexers,
        &IndexerQuery::Series(search.criteria.clone()),
        memos,
        Source::of_indexer,
    )
    .await;
    let judges = HashMap::from([(judge.info.id, judge)]);
    let indexer_settings = match client_settings::indexer_settings(pool).await {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(%error, "indexer settings unreadable; upstream's defaults used");
            IndexerSettings::default()
        }
    };
    let context = DecisionContext {
        indexer_settings,
        identities,
        target: identities
            .iter()
            .find(|identity| identity.id == judge.info.id),
        judges: &judges,
        search: Some(search),
        mode,
        pushed: false,
        now: chrono::Utc::now(),
    };
    releases
        .into_iter()
        .map(|(source, release)| decide(&context, source, release))
        .collect()
}

/// The numbers indexers know an episode by: XEM's scene numbers where
/// there are some, else the display ordering's (upstream's
/// `SceneSeasonNumber ?? SeasonNumber`; D78).
fn search_season(episode: &EpisodeView) -> i32 {
    episode.scene_season_number.unwrap_or(episode.season_number)
}

fn search_episode(episode: &EpisodeView) -> i32 {
    episode
        .scene_episode_number
        .unwrap_or(episode.episode_number)
}

fn search_absolute(episode: &EpisodeView) -> Option<i32> {
    episode.scene_absolute_number.or(episode.absolute_number)
}

/// Upstream's `EpisodeSearch` branching, by scene numbers where XEM has
/// them (D78).
pub fn episode_searches(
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
        SeriesType::Anime if episode.season_number == 0 && search_absolute(episode).is_none() => {
            Ok(special_searches(series, std::slice::from_ref(episode)))
        }
        SeriesType::Anime => Ok(vec![one(SearchKind::AnimeEpisode {
            absolute: search_absolute(episode).unwrap_or(0),
            season: search_season(episode),
            episode: search_episode(episode),
        })]),
        SeriesType::Standard if episode.season_number == 0 => {
            Ok(special_searches(series, std::slice::from_ref(episode)))
        }
        SeriesType::Standard => Ok(vec![one(SearchKind::SingleEpisode {
            season: search_season(episode),
            episode: search_episode(episode),
        })]),
    }
}

/// The episodes grouped by the season indexers know them by (upstream's
/// `GetSceneSeasonMappings`, without scene titles): one group unless XEM
/// splits the season.
fn scene_seasons(episodes: &[EpisodeView]) -> Vec<(i32, Vec<&EpisodeView>)> {
    let mut groups: Vec<(i32, Vec<&EpisodeView>)> = Vec::new();
    for episode in episodes {
        let season = search_season(episode);
        match groups.iter_mut().find(|(known, _)| *known == season) {
            Some((_, group)) => group.push(episode),
            None => groups.push((season, vec![episode])),
        }
    }
    groups
}

/// Upstream's `SeasonSearch` branching: anime by season (and by episode
/// while the season is still airing), daily by year, specials by title,
/// one episode as itself, else the season. Seasons and numbers are the
/// scene's where XEM has them (D78).
pub fn season_searches(series: &SeriesSearchInfo, episodes: &[EpisodeView]) -> Vec<Search> {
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
                .filter(|episode| episode.aired_at().is_some_and(|aired| aired < now))
                .collect();
            let mut searches = Vec::new();
            if season > 0 {
                for (scene_season, _) in scene_seasons(episodes) {
                    if scene_season > 0 {
                        searches.push(whole(SearchKind::AnimeSeason {
                            season: scene_season,
                            packs_first: false,
                        }));
                    }
                }
            }
            let soon = now + chrono::Duration::hours(24);
            let all_aired = episodes
                .iter()
                .all(|episode| episode.aired_at().is_some_and(|aired| aired <= soon));
            if !all_aired {
                for episode in aired {
                    searches.push(Search {
                        criteria: criteria(
                            series,
                            SearchKind::AnimeEpisode {
                                absolute: search_absolute(episode).unwrap_or(0),
                                season: search_season(episode),
                                episode: search_episode(episode),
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
        SeriesType::Standard => {
            let mut searches = Vec::new();
            for (scene_season, group) in scene_seasons(episodes) {
                if scene_season == 0 {
                    // The scene counts them as specials (upstream's
                    // `mapping.SeasonNumber == 0`).
                    let specials: Vec<EpisodeView> = group.into_iter().cloned().collect();
                    searches.extend(special_searches(series, &specials));
                    continue;
                }
                let ids: Vec<i32> = group.iter().map(|episode| episode.id).collect();
                let kind = match group.as_slice() {
                    [one] => SearchKind::SingleEpisode {
                        season: scene_season,
                        episode: search_episode(one),
                    },
                    _ => SearchKind::Season {
                        season: scene_season,
                    },
                };
                searches.push(Search {
                    criteria: criteria(series, kind),
                    episode_ids: ids,
                    season: Some(season),
                });
            }
            searches
        }
    }
}

/// Upstream's `SearchSpecial`: `<series> <episode title>` queries, then each
/// episode by its numbers.
fn special_searches(series: &SeriesSearchInfo, episodes: &[EpisodeView]) -> Vec<Search> {
    let ids: Vec<i32> = episodes.iter().map(|episode| episode.id).collect();
    let titles = scene_titles(series, None);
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

/// The series' title first, then its alternate titles, then the scene's
/// names for `season` (XEM's, D79).
fn scene_titles(series: &SeriesSearchInfo, season: Option<i32>) -> Vec<String> {
    let mut titles = vec![series.title.clone()];
    let for_season = series
        .season_titles
        .iter()
        .filter(|(title_season, _)| Some(*title_season) == season)
        .map(|(_, title)| title);
    for title in series.alternate_titles.iter().chain(for_season) {
        if !titles.iter().any(|known| known.eq_ignore_ascii_case(title)) {
            titles.push(title.clone());
        }
    }
    titles
}

/// Upstream's `SeasonSceneTitles`: the scene's names for `season` that
/// aren't the series' own title (anime season aliases).
fn season_scene_titles(series: &SeriesSearchInfo, season: Option<i32>) -> Vec<String> {
    let own = clean_scene_title(&series.title).to_lowercase();
    let mut titles: Vec<String> = Vec::new();
    for (title_season, title) in &series.season_titles {
        if Some(*title_season) == season
            && clean_scene_title(title).to_lowercase() != own
            && !titles.iter().any(|known| known.eq_ignore_ascii_case(title))
        {
            titles.push(title.clone());
        }
    }
    titles
}

/// The scene season a search asks for, if it asks for one.
fn searched_season(kind: &SearchKind) -> Option<i32> {
    match kind {
        SearchKind::SingleEpisode { season, .. }
        | SearchKind::Season { season }
        | SearchKind::AnimeEpisode { season, .. }
        | SearchKind::AnimeSeason { season, .. } => Some(*season),
        _ => None,
    }
}

pub fn criteria(series: &SeriesSearchInfo, kind: SearchKind) -> SearchCriteria {
    let season = searched_season(&kind);
    SearchCriteria {
        series: SeriesIds {
            tvdb_id: series.tvdb_id.unwrap_or(0),
            tvrage_id: series.tvrage_id.unwrap_or(0),
            tvmaze_id: series.tvmaze_id.unwrap_or(0),
            imdb_id: series.imdb_id.clone(),
            tmdb_id: series.tmdb_id.unwrap_or(0),
        },
        is_anime: series.series_type == SeriesType::Anime,
        scene_titles: scene_titles(series, season),
        season_scene_titles: season_scene_titles(series, season),
        kind,
    }
}

/// Which indexer a release came from.
#[derive(Debug, Clone)]
pub struct Source {
    pub id: i32,
    pub name: String,
    pub priority: i32,
    pub minimum_seeders: Option<i32>,
    pub tags: Vec<i32>,
    /// Days; 0 for no limit.
    pub season_search_maximum_single_episode_age: i32,
    /// Set while the indexer is backed off (upstream's blocked indexer).
    /// Filled for a pushed release only: searches and RSS ask only
    /// indexers that aren't, and leave out pending releases of those that
    /// are.
    pub blocked_till: Option<chrono::DateTime<chrono::Utc>>,
}

impl Source {
    /// The release source of an indexer row; `minimum_seeders` is filled
    /// once the indexer is built (Torznab only).
    #[must_use]
    pub fn of(row: &IndexerRow) -> Self {
        Self {
            id: row.id,
            name: row.definition.name.clone(),
            priority: row.definition.priority,
            minimum_seeders: None,
            tags: row.definition.tags.clone(),
            season_search_maximum_single_episode_age: row
                .definition
                .season_search_maximum_single_episode_age,
            blocked_till: None,
        }
    }

    /// [`Source::of`] once the indexer is built: Torznab's minimum seeders
    /// filled.
    #[must_use]
    pub fn of_indexer(row: &IndexerRow, indexer: &Indexer) -> Self {
        Self {
            minimum_seeders: (indexer.flavor() == denkeeper_indexers::Flavor::Torznab)
                .then(|| indexer.settings().minimum_seeders),
            ..Self::of(row)
        }
    }

    /// A pushed release's source when its indexer isn't one Sonarr has
    /// (upstream's `IndexerId` 0): priority 0, as upstream's push leaves
    /// `IndexerPriority` and as the movie and music pushes do; no tags
    /// (D76).
    #[must_use]
    pub fn pushed(name: &str) -> Self {
        Self {
            id: 0,
            name: name.to_owned(),
            priority: 0,
            minimum_seeders: None,
            tags: Vec::new(),
            season_search_maximum_single_episode_age: 0,
            blocked_till: None,
        }
    }
}

/// What deciding on releases reads.
pub struct DecisionContext<'a> {
    pub identities: &'a [SeriesIdentity],
    /// The searched series; `None` for RSS.
    pub target: Option<&'a SeriesIdentity>,
    /// The judges of the series releases may belong to.
    pub judges: &'a HashMap<i32, &'a SeriesJudge>,
    /// `None` for RSS.
    pub search: Option<&'a Search>,
    pub mode: Mode,
    /// A release pushed through the API (upstream's `ReleasePush` source),
    /// judged in [`Mode::Rss`] but not skipped by what skips RSS.
    pub pushed: bool,
    pub now: chrono::DateTime<chrono::Utc>,
    /// Minimum age, retention and maximum size (D53).
    pub indexer_settings: IndexerSettings,
}

/// The series a release names, before any judge is loaded (RSS loads
/// judges only for the series its releases name).
#[must_use]
pub fn release_series(identities: &[SeriesIdentity], release: &ReleaseInfo) -> Option<i32> {
    let parsed =
        parse_title(&release.title).filter(|parsed| !parsed.series_title.trim().is_empty())?;
    match find_series(identities, &parsed, &indexer_ids(release), None) {
        SeriesMatch::Found { series_id, .. } => Some(series_id),
        _ => None,
    }
}

fn indexer_ids(release: &ReleaseInfo) -> IndexerIds {
    IndexerIds {
        tvdb_id: release.tvdb_id,
        tmdb_id: 0,
        tvrage_id: release.tvrage_id,
        imdb_id: release.imdb_id.clone(),
    }
}

/// Upstream's decision for one release: parse, map to the series (the
/// searched one first), match the episodes, then every specification of
/// the mode.
pub fn decide(
    context: &DecisionContext<'_>,
    source: Source,
    release: ReleaseInfo,
) -> ReleaseDecision {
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
        custom_formats: Vec::new(),
        custom_format_score: 0,
        languages: Vec::new(),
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
    let found = find_series(
        context.identities,
        &parsed,
        &indexer_ids(&decision.release),
        context.target,
    );
    let target_id = context.target.map(|identity| identity.id);
    let mut judge = None;
    match found {
        SeriesMatch::Found { series_id, .. } if target_id.is_none_or(|id| id == series_id) => {
            decision.series_id = Some(series_id);
            judge = context.judges.get(&series_id).copied();
            if let Some(library) = judge.and_then(|judge| judge.library.as_ref()) {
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
    decision.languages = match judge {
        Some(judge) => release_languages(
            &parsed,
            &decision.release.languages,
            original_language(judge.info.original_language.as_deref()),
            &episode_titles(&judge.episodes, &decision.episode_ids),
        ),
        None => unmatched_release_languages(&parsed, &decision.release.languages),
    };
    if decision.series_id.is_some() && decision.rejections.is_empty() {
        if decision.episode_ids.is_empty() {
            decision.rejections.push(Rejection::permanent(
                "unknownEpisode",
                "Unable to identify correct episode(s) using release name and scene mappings"
                    .to_owned(),
            ));
        } else {
            decision.download_allowed = true;
            if let Some(search) = context.search {
                let requested: HashSet<i32> = search.episode_ids.iter().copied().collect();
                decision.episode_requested =
                    decision.episode_ids.iter().any(|id| requested.contains(id));
                if !decision.episode_requested {
                    let (reason, message) = if search.season.is_some() {
                        ("wrongSeason", "Wrong season")
                    } else {
                        ("wrongEpisode", "Episode wasn't requested")
                    };
                    decision
                        .rejections
                        .push(Rejection::permanent(reason, message.to_owned()));
                }
                let mapped_season = decision
                    .episode_ids
                    .first()
                    .and_then(|id| judge?.episodes.get(id))
                    .map(search_season);
                let seasons = judge.map_or(0, |judge| regular_seasons(&judge.episodes));
                decision.rejections.extend(single_episode_match(
                    &search.criteria.kind,
                    search.season,
                    &parsed,
                    mapped_season,
                    seasons,
                ));
            }
        }
    }
    if let Some(judge) = judge.filter(|_| decision.download_allowed) {
        judge_release(context, judge, &source, &mut decision, &parsed);
    }
    if let (Some(minimum), Some(seeders)) = (source.minimum_seeders, decision.release.seeders)
        && seeders < minimum
    {
        decision.rejections.push(Rejection::permanent(
            "minimumSeeders",
            format!("Not enough seeders: {seeders}. Minimum seeders: {minimum}"),
        ));
    }
    if let Some(judge) = judge.filter(|_| decision.download_allowed)
        && disk_checks_run(&decision.rejections)
    {
        let episodes: Vec<&EpisodeView> = decision
            .episode_ids
            .iter()
            .filter_map(|id| judge.episodes.get(id))
            .collect();
        let missing = judge.missing_files.as_ref();
        let deleted = release_specs::deleted_episode_file(context.mode, &episodes, missing);
        if let Some((reason, message)) = deleted {
            decision.rejections.push(Rejection {
                reason,
                message,
                temporary: true,
            });
        }
    }
    decision.parsed = Some(parsed);
    decision
}

/// Upstream runs its disk specifications only when no other rejected the
/// release. Free space, one of them, runs with the others here, so its
/// rejection doesn't count.
fn disk_checks_run(rejections: &[Rejection]) -> bool {
    rejections
        .iter()
        .all(|rejection| rejection.reason == "minimumFreeSpace")
}

/// Upstream's `SingleEpisodeSearchMatchSpecification`, for a search of
/// one episode (`kind`'s numbers are the scene's): the release must be of
/// the searched season and hold the searched episode, and a full season
/// pack is turned down; an anime episode search turns down full season
/// packs alone. A query of a season search (`season_search` is its
/// [`Search::season`]) keeps them all: upstream's `IsSeasonSearch` for
/// anime, and D195's season searches for the rest. `mapped_season` stands
/// for upstream's `MappedSeasonNumber`, read only when the title names no
/// season: the scene season of the first episode the release was matched
/// to. A title with an absolute number alone is judged by it too, where
/// upstream turns it down for its season 0, but only in a series of one
/// regular season (`regular_seasons`, counted in scene seasons) and when
/// the series title names no other season (`Show S2 - 03`): in a series
/// of more, the number's position in aired order can't tell a second
/// season numbered from 1 from the first (D222).
fn single_episode_match(
    kind: &SearchKind,
    season_search: Option<i32>,
    parsed: &ParsedEpisodeInfo,
    mapped_season: Option<i32>,
    regular_seasons: usize,
) -> Option<Rejection> {
    if season_search.is_some() {
        return None;
    }
    match kind {
        SearchKind::SingleEpisode { season, episode } => {
            // A title with an absolute number alone (`Show - 12`): its
            // season 0 is the parser's placeholder and it has no episode
            // number, and in a series of one season the matched episodes
            // say which it is (D222). Otherwise upstream's rule below.
            if parsed.episode_numbers.is_empty()
                && !parsed.absolute_episode_numbers.is_empty()
                && regular_seasons == 1
            {
                let titled = title_season(&parsed.series_title);
                let accepted =
                    mapped_season == Some(*season) && titled.is_none_or(|named| named == *season);
                return (!accepted)
                    .then(|| Rejection::permanent("wrongSeason", "Wrong season".to_owned()));
            }
            let season_matches = if parsed.season_numbers.is_empty() {
                mapped_season == Some(*season)
            } else {
                parsed.season_numbers.contains(season)
            };
            if !season_matches {
                return Some(Rejection::permanent(
                    "wrongSeason",
                    "Wrong season".to_owned(),
                ));
            }
            if parsed.episode_numbers.is_empty() {
                return Some(Rejection::permanent(
                    "fullSeason",
                    "Full season pack".to_owned(),
                ));
            }
            if parsed.episode_numbers.contains(episode) {
                None
            } else {
                Some(Rejection::permanent(
                    "wrongEpisode",
                    "Wrong episode".to_owned(),
                ))
            }
        }
        SearchKind::AnimeEpisode { .. } if parsed.full_season => Some(Rejection::permanent(
            "fullSeason",
            "Full season pack".to_owned(),
        )),
        _ => None,
    }
}

/// The number of the series' regular seasons (not specials), in the
/// scene numbers searches use.
fn regular_seasons(episodes: &HashMap<i32, EpisodeView>) -> usize {
    let seasons: HashSet<i32> = episodes
        .values()
        .filter(|episode| episode.season_number > 0)
        .map(search_season)
        .collect();
    seasons.len()
}

/// The season a series title ends by naming, as fansub groups name a
/// later season numbered from 1: `Show S2`, `Show Season 2`, `Show 2nd
/// Season`. `None` when it names none.
fn title_season(series_title: &str) -> Option<i32> {
    let words: Vec<String> = series_title
        .split(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-'))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let last = words.last()?;
    if let Some(number) = last
        .strip_prefix("season")
        .or_else(|| last.strip_prefix('s'))
        .and_then(season_number)
    {
        return Some(number);
    }
    let before = words
        .len()
        .checked_sub(2)
        .and_then(|index| words.get(index))?;
    if last == "season" {
        return ["st", "nd", "rd", "th"]
            .iter()
            .find_map(|suffix| before.strip_suffix(*suffix))
            .and_then(season_number);
    }
    if before == "season" {
        return season_number(last);
    }
    None
}

/// `text` as a season number: digits alone, one to four of them.
fn season_number(text: &str) -> Option<i32> {
    if text.is_empty() || text.len() > 4 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<i32>().ok()
}

/// Upstream's `DeDupeDecisions` for the shows ([`dedupe_by`]).
pub fn dedupe(decisions: Vec<ReleaseDecision>) -> Vec<ReleaseDecision> {
    dedupe_by(
        decisions,
        |known, decision| known.release.guid == decision.release.guid,
        |decision| (decision.rejections.len(), decision.indexer_priority),
    )
}

/// Upstream's `DeDupeDecisions`, Radarr's and Lidarr's alike: one per guid
/// (`same_guid`), the one with the fewest rejections, then the higher
/// priority indexer (lower number); `rank` gives the two, in that order.
pub(crate) fn dedupe_by<D>(
    decisions: Vec<D>,
    same_guid: impl Fn(&D, &D) -> bool,
    rank: impl Fn(&D) -> (usize, i32),
) -> Vec<D> {
    let mut kept: Vec<D> = Vec::with_capacity(decisions.len());
    for decision in decisions {
        match kept.iter_mut().find(|known| same_guid(known, &decision)) {
            Some(known) => {
                if rank(&decision) < rank(known) {
                    *known = decision;
                }
            }
            None => kept.push(decision),
        }
    }
    kept
}

/// Upstream's `PendingSpecification` message.
const PENDING_MESSAGE: &str =
    "Release containing at least one matching episode is already pending, delaying pushed release";

/// Every specification that reads the series, `qualityWeight` and what
/// ordering reads.
fn judge_release(
    context: &DecisionContext<'_>,
    judge: &SeriesJudge,
    source: &Source,
    decision: &mut ReleaseDecision,
    parsed: &ParsedEpisodeInfo,
) {
    // Upstream's `BlocklistSpecification`, in every mode.
    if judge.blocklisted(&decision.release, &source.name) {
        decision.rejections.push(Rejection::permanent(
            "blocklisted",
            "Release is blocklisted".to_owned(),
        ));
    }
    let facts = judge.facts();
    let quality = parsed.quality;
    let episodes: Vec<&EpisodeView> = decision
        .episode_ids
        .iter()
        .filter_map(|id| judge.episodes.get(id))
        .collect();
    let searched: Vec<&EpisodeView> = context
        .search
        .map(|search| {
            search
                .episode_ids
                .iter()
                .filter_map(|id| judge.episodes.get(id))
                .collect()
        })
        .unwrap_or_default();
    let release_profiles = judge.release_profiles_for(source.id);
    let release_facts = ReleaseFacts {
        mode: context.mode,
        title: &decision.release.title,
        size: decision.release.size,
        full_season: parsed.full_season,
        multi_season: parsed.is_multi_season(),
        series_monitored: judge.info.monitored,
        series_type: judge.info.series_type,
        series_tags: &judge.info.tags,
        indexer_tags: &source.tags,
        season_search_maximum_single_episode_age: source.season_search_maximum_single_episode_age,
        episodes: &episodes,
        searched: &searched,
        now: context.now,
        publish_date: decision.release.publish_date,
        release_profiles: &release_profiles,
        usenet: decision.release.protocol == denkeeper_indexers::DownloadProtocol::Usenet,
        indexer_settings: context.indexer_settings,
        free_space: judge.free_space,
    };
    let mut input =
        denkeeper_profiles::custom_format::FormatInput::from_parsed(parsed, decision.release.size);
    input.languages = &decision.languages;
    input.original_language = Some(original_language(judge.info.original_language.as_deref()));
    input.indexer_flags = decision.release.indexer_flags.0;
    input.indexer = Some(decision.indexer.as_str()).filter(|name| !name.is_empty());
    let (custom_formats, custom_format_score) =
        crate::search::series_judge::formats_of(&judge.profile, &judge.formats, &input);
    let format_names: Vec<String> = custom_formats
        .iter()
        .map(|(_, name)| name.clone())
        .collect();
    let subject = Subject {
        format_names: &format_names,
        format_score: custom_format_score,
        quality: &quality,
        full_season: parsed.full_season,
        special: parsed.special,
        size: decision.release.size,
        publish_date: decision.release.publish_date,
        episode_ids: &decision.episode_ids,
        release_group: parsed.release_group.as_deref(),
        rss: context.mode == Mode::Rss,
        now: context.now,
    };
    // Upstream's `ProtocolSpecification` (D38).
    let protocol = decision.release.protocol.as_str();
    let protocol_rejection = (!judge.delay_profile.allows(protocol)).then(|| {
        let name = if protocol == "torrent" {
            "Torrent"
        } else {
            "Usenet"
        };
        (
            "protocolDisabled",
            format!("{name} is not enabled for this series"),
        )
    });
    for (reason, message) in protocol_rejection
        .into_iter()
        .chain(release_specs::release_rejections(&release_facts))
        .chain(profile_specs::profile_rejections(&facts, &subject))
    {
        decision
            .rejections
            .push(Rejection::permanent(reason, message));
    }
    let quality_index = facts.profile.index_of(quality.quality.id, false).index;
    decision.quality_weight = i32::try_from(quality_index).unwrap_or(i32::MAX / 100) * 100
        + quality.revision.real * 10
        + quality.revision.version;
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
    decision.custom_formats = custom_formats;
    decision.custom_format_score = custom_format_score;
    // Upstream's `BlockedIndexerSpecification`, temporary.
    if let Some((reason, message)) =
        common_specs::blocked_indexer(&source.name, source.blocked_till, context.now)
    {
        decision.rejections.push(Rejection {
            reason,
            message,
            temporary: true,
        });
    }
    // Upstream's `MinimumAgeSpecification` (D53): usenet, temporary.
    if let Some(message) = release_specs::minimum_age(&release_facts) {
        decision.rejections.push(Rejection {
            reason: "minimumAge",
            message,
            temporary: true,
        });
    }
    // Upstream's `DelaySpecification` (D38): not for searches the user
    // started.
    let user_invoked = matches!(
        context.mode,
        Mode::Interactive
            | Mode::Search {
                user_invoked: true,
                ..
            }
    );
    if !user_invoked
        && crate::search::pending::delay_wait(judge, decision, &quality, facts.propers, context.now)
            .is_some()
    {
        decision.rejections.push(Rejection {
            reason: "minimumAgeDelay",
            message: "Waiting for better quality release".to_owned(),
            temporary: true,
        });
    }
    // Upstream's `PendingSpecification`: not for RSS or searches the user
    // started.
    let rss = context.mode == Mode::Rss && !context.pushed;
    if !rss
        && !user_invoked
        && crate::search::pending::overlaps(&judge.pending, &decision.episode_ids)
    {
        decision.rejections.push(Rejection {
            reason: "minimumAgeDelayPushed",
            message: PENDING_MESSAGE.to_owned(),
            temporary: true,
        });
    }
    let covers = context.search.and_then(|search| search.season).is_some()
        && covers_season(
            parsed.full_season,
            &decision.episode_ids,
            &wanted_ids(context, judge, &searched),
        );
    decision.ranking = Ranking {
        quality_index,
        anime: judge.info.series_type == SeriesType::Anime,
        episode_count: decision.episode_ids.len(),
        first_episode_number: episodes
            .iter()
            .map(|episode| episode.episode_number)
            .min()
            .unwrap_or(0),
        preferred_size: preferred_size(facts.profile, &quality, runtime),
        preferred_protocol: protocol == judge.delay_profile.preferred_protocol,
        covers_season: covers,
        ignore_revisions: facts.propers == ProperDownloadTypes::DoNotPrefer,
    };
}

/// The searched episodes still wanted: aired, monitored when the search
/// asks only for those, not in the queue, and without a file that meets
/// the cutoff.
fn wanted_ids(
    context: &DecisionContext<'_>,
    judge: &SeriesJudge,
    searched: &[&EpisodeView],
) -> Vec<i32> {
    let monitored_only = matches!(
        context.mode,
        Mode::Search {
            monitored_only: true,
            ..
        }
    );
    let now = context.now;
    searched
        .iter()
        .filter(|episode| {
            (!monitored_only || episode.monitored)
                && episode.aired_at().is_some_and(|aired| aired <= now)
                && !judge.is_queued(episode.id)
                && judge.wants(episode)
        })
        .map(|episode| episode.id)
        .collect()
}

/// D195: a season pack, or a release of several episodes holding every
/// one of `wanted` (none wanted: only a season pack covers). A release of
/// one episode never covers the season.
fn covers_season(full_season: bool, episode_ids: &[i32], wanted: &[i32]) -> bool {
    full_season
        || (episode_ids.len() > 1
            && !wanted.is_empty()
            && wanted.iter().all(|id| episode_ids.contains(id)))
}

/// Bytes at the quality's preferred size for `runtime` minutes.
fn preferred_size(
    profile: &QualityProfile,
    quality: &denkeeper_parser::quality::QualityModel,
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
/// their order. In a season search, releases covering the season come
/// first within each series (D195).
pub fn prioritize(decisions: &mut [ReleaseDecision], order: DecisionOrder) {
    let mut series_order: Vec<i32> = Vec::new();
    for decision in decisions.iter() {
        if let Some(id) = decision.series_id
            && !series_order.contains(&id)
        {
            series_order.push(id);
        }
    }
    let rank = |decision: &ReleaseDecision| match decision.series_id {
        Some(id) => series_order
            .iter()
            .position(|known| *known == id)
            .unwrap_or(0),
        None => series_order.len(),
    };
    let packs_first = order == DecisionOrder::SeasonPacksFirst;
    decisions.sort_by(|a, b| {
        rank(a).cmp(&rank(b)).then_with(|| {
            if a.series_id.is_some() {
                let covers = if packs_first {
                    b.ranking.covers_season.cmp(&a.ranking.covers_season)
                } else {
                    Ordering::Equal
                };
                covers.then_with(|| compare_decisions(b, a))
            } else {
                Ordering::Equal
            }
        })
    });
}

/// Upstream's `DownloadDecisionComparer` (greater is better): quality and
/// revision (the quality alone under "do not prefer"), custom format
/// score, the delay profile's protocol (D38), season packs, episode count,
/// first episode number, indexer priority, seeders and peers for torrents,
/// age for usenet, size near the preferred one.
fn compare_decisions(a: &ReleaseDecision, b: &ReleaseDecision) -> Ordering {
    let (x, y) = (&a.ranking, &b.ranking);
    let quality = || {
        x.quality_index.cmp(&y.quality_index).then_with(|| {
            let revision = |decision: &ReleaseDecision| {
                decision
                    .parsed
                    .as_ref()
                    .filter(|_| !decision.ranking.ignore_revisions)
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
        decision.release.protocol == denkeeper_indexers::DownloadProtocol::Torrent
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
        age_score(a.release.publish_date, chrono::Utc::now())
            .cmp(&age_score(b.release.publish_date, chrono::Utc::now()))
    };
    let size = |decision: &ReleaseDecision| {
        const STEP: i64 = 200 * 1024 * 1024;
        match decision.ranking.preferred_size {
            Some(preferred) => -((decision.release.size - preferred) / STEP * STEP).abs(),
            None => decision.release.size / STEP * STEP,
        }
    };
    quality()
        .then_with(|| a.custom_format_score.cmp(&b.custom_format_score))
        .then_with(|| x.preferred_protocol.cmp(&y.preferred_protocol))
        .then_with(episode_count)
        .then_with(|| y.first_episode_number.cmp(&x.first_episode_number))
        .then_with(|| b.indexer_priority.cmp(&a.indexer_priority))
        .then_with(peers)
        .then_with(age)
        .then_with(|| size(a).cmp(&size(b)))
}

/// The rounded log10 of a torrent's seeders or peers, as the comparers of
/// the three libraries read them.
#[expect(clippy::cast_possible_truncation, reason = "log10 of an i32")]
pub(crate) fn log10_rounded(count: i32) -> i32 {
    f64::from(count).log10().round() as i32
}

/// Upstream's `CompareAgeIfUsenet` score (Radarr's and Lidarr's alike) of
/// a release published at `publish_date`: newer is better.
pub(crate) fn age_score(
    publish_date: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
) -> i64 {
    let age = now - publish_date;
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

#[cfg(test)]
impl ReleaseDecision {
    /// An approved decision of series 1 for `episode_ids`, its title
    /// parsed, ranked by `quality_index` (the profile's index) and
    /// `custom_format_score`, covering the season as `covers_season` says.
    pub(crate) fn for_test(
        guid: &str,
        title: &str,
        episode_ids: &[i32],
        quality_index: usize,
        custom_format_score: i32,
        covers_season: bool,
    ) -> Self {
        Self {
            release: ReleaseInfo {
                guid: guid.to_owned(),
                title: title.to_owned(),
                size: 0,
                download_url: None,
                info_url: None,
                comment_url: None,
                publish_date: chrono::Utc::now() - chrono::Duration::days(1),
                languages: Vec::new(),
                movie_languages: Vec::new(),
                tvdb_id: 0,
                tvrage_id: 0,
                tmdb_id: 0,
                imdb_id: None,
                indexer_flags: denkeeper_indexers::IndexerFlags::default(),
                protocol: denkeeper_indexers::DownloadProtocol::Torrent,
                info_hash: None,
                magnet_url: None,
                seeders: Some(10),
                peers: Some(10),
            },
            indexer_id: 1,
            indexer: "Indexer".to_owned(),
            indexer_priority: 25,
            parsed: parse_title(title),
            series_id: Some(1),
            episode_ids: episode_ids.to_vec(),
            ambiguous: false,
            episode_requested: true,
            download_allowed: true,
            rejections: Vec::new(),
            quality_weight: i32::try_from(quality_index).unwrap_or(0) * 100,
            custom_formats: Vec::new(),
            custom_format_score,
            languages: Vec::new(),
            ranking: Ranking {
                quality_index,
                anime: true,
                episode_count: episode_ids.len(),
                first_episode_number: 1,
                preferred_size: None,
                preferred_protocol: true,
                covers_season,
                ignore_revisions: false,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guids(decisions: &[ReleaseDecision]) -> Vec<&str> {
        decisions
            .iter()
            .map(|decision| decision.release.guid.as_str())
            .collect()
    }

    fn season() -> Vec<i32> {
        (1..=12).collect()
    }

    /// Episode 1 alone, of a better quality and a higher score.
    fn single() -> ReleaseDecision {
        ReleaseDecision::for_test("single", "[Grp] Show - 01 [1080p]", &[1], 5, 100, false)
    }

    fn pack() -> ReleaseDecision {
        ReleaseDecision::for_test("pack", "[Grp] Show (01-12) [720p]", &season(), 3, 0, true)
    }

    #[test]
    fn a_season_search_ranks_the_pack_above_a_better_lone_episode() {
        let mut searched = vec![single(), pack()];
        prioritize(&mut searched, DecisionOrder::SeasonPacksFirst);
        assert_eq!(
            guids(&searched),
            ["pack", "single"],
            "the pack covers the season, whatever the single's quality and score (D195)"
        );
        let mut upstream = vec![pack(), single()];
        prioritize(&mut upstream, DecisionOrder::Upstream);
        assert_eq!(
            guids(&upstream),
            ["single", "pack"],
            "upstream's comparer: quality before the episode count"
        );
    }

    /// A plain and a proper HDTV-720p release of episode 1, in that order.
    fn plain_and_proper() -> Vec<ReleaseDecision> {
        [
            "Show.S01E01.720p.HDTV.x264-Grp",
            "Show.S01E01.PROPER.720p.HDTV.x264-Grp",
        ]
        .into_iter()
        .zip(["plain", "proper"])
        .map(|(title, guid)| ReleaseDecision::for_test(guid, title, &[1], 3, 0, false))
        .collect()
    }

    /// Sonarr's `DownloadDecisionComparer.CompareQuality`: the revision
    /// ranks a proper first, except under "do not prefer".
    #[test]
    fn do_not_prefer_ranks_by_quality_alone() {
        let mut preferred = plain_and_proper();
        assert_eq!(
            preferred[1]
                .parsed
                .as_ref()
                .map(|parsed| parsed.quality.revision.version),
            Some(2),
            "the proper parses as v2"
        );
        prioritize(&mut preferred, DecisionOrder::Upstream);
        assert_eq!(guids(&preferred), ["proper", "plain"], "the proper first");
        let mut ignored = plain_and_proper();
        for decision in &mut ignored {
            decision.ranking.ignore_revisions = true;
        }
        prioritize(&mut ignored, DecisionOrder::Upstream);
        assert_eq!(
            guids(&ignored),
            ["plain", "proper"],
            "equal under do not prefer: the order they came in"
        );
    }

    /// Upstream's `StandardEpisodeSearch` fixture: S05E01 parsed, mapped
    /// to season 5.
    fn parsed_s05e01() -> ParsedEpisodeInfo {
        let mut parsed = ParsedEpisodeInfo::new("Show.S05E01.720p.HDTV.x264-Grp");
        parsed.season_numbers = vec![5];
        parsed.episode_numbers = vec![1];
        parsed
    }

    fn single_episode(season: i32, episode: i32) -> SearchKind {
        SearchKind::SingleEpisode { season, episode }
    }

    /// [`single_episode_match`] in a search for one standard episode of
    /// a series of one regular season.
    fn standard(
        season: i32,
        episode: i32,
        parsed: &ParsedEpisodeInfo,
        mapped_season: Option<i32>,
    ) -> Option<Rejection> {
        standard_in(1, season, episode, parsed, mapped_season)
    }

    /// [`standard`] in a series of `regular_seasons`.
    fn standard_in(
        regular_seasons: usize,
        season: i32,
        episode: i32,
        parsed: &ParsedEpisodeInfo,
        mapped_season: Option<i32>,
    ) -> Option<Rejection> {
        single_episode_match(
            &single_episode(season, episode),
            None,
            parsed,
            mapped_season,
            regular_seasons,
        )
    }

    fn rejected(reason: &'static str, message: &str) -> Option<Rejection> {
        Some(Rejection::permanent(reason, message.to_owned()))
    }

    /// Sonarr's `SingleEpisodeSearchMatchSpecificationTests.StandardEpisodeSearch`.
    #[test]
    fn a_single_episode_search_needs_its_season_and_episode() {
        assert_eq!(
            standard(5, 1, &parsed_s05e01(), Some(5)),
            None,
            "the searched episode is accepted"
        );
        let mut other_season = parsed_s05e01();
        other_season.season_numbers = vec![10];
        assert_eq!(
            standard(5, 1, &other_season, Some(10)),
            rejected("wrongSeason", "Wrong season"),
            "season 10 isn't the searched season 5"
        );
        assert_eq!(
            standard(10, 1, &other_season, Some(5)),
            None,
            "the title's season is the scene season searched"
        );
        assert_eq!(
            standard(9, 1, &other_season, Some(6)),
            rejected("wrongSeason", "Wrong season"),
            "neither the title's nor the mapped season is the searched one"
        );
        let mut pack = parsed_s05e01();
        pack.episode_numbers = Vec::new();
        assert_eq!(
            standard(5, 1, &pack, Some(5)),
            rejected("fullSeason", "Full season pack"),
            "a season pack in an episode search"
        );
        let mut other_episode = parsed_s05e01();
        other_episode.episode_numbers = vec![2];
        assert_eq!(
            standard(5, 1, &other_episode, Some(5)),
            rejected("wrongEpisode", "Wrong episode"),
            "episode 2 isn't the searched episode 1"
        );
    }

    #[test]
    fn a_multi_season_pack_is_a_pack_or_the_wrong_season() {
        let mut pack = ParsedEpisodeInfo::new("Show.S01-S05.720p.HDTV.x264-Grp");
        pack.season_numbers = vec![1, 2, 3, 4, 5];
        pack.full_season = true;
        assert_eq!(
            standard(3, 1, &pack, Some(1)),
            rejected("fullSeason", "Full season pack"),
            "season 3 is within the pack"
        );
        assert_eq!(
            standard(7, 1, &pack, Some(1)),
            rejected("wrongSeason", "Wrong season"),
            "season 7 is outside it"
        );
    }

    #[test]
    fn a_title_without_a_season_is_judged_by_the_mapped_one() {
        let mut absolute = ParsedEpisodeInfo::new("[Grp] Show - 01 [720p]");
        absolute.episode_numbers = vec![1];
        assert_eq!(
            standard(5, 1, &absolute, Some(5)),
            None,
            "matched to season 5"
        );
        assert_eq!(
            standard(5, 1, &absolute, None),
            rejected("wrongSeason", "Wrong season"),
            "no season at all"
        );
    }

    /// D222: `[Grp] Show - 12` in a standard series, matched by its
    /// absolute number, is judged by the season it was matched to, not
    /// the parser's season 0, and isn't taken for a season pack.
    #[test]
    fn an_absolute_title_is_judged_by_its_matched_season() {
        let mut absolute = ParsedEpisodeInfo::new("[Grp] Show - 12 (1080p) [ABCD1234]");
        absolute.season_numbers = vec![0];
        absolute.absolute_episode_numbers = vec![12];
        assert_eq!(
            standard(1, 12, &absolute, Some(1)),
            None,
            "matched to season 1, the searched one"
        );
        assert_eq!(
            standard(2, 12, &absolute, Some(1)),
            rejected("wrongSeason", "Wrong season"),
            "matched to another season"
        );
        assert_eq!(
            standard(1, 12, &absolute, None),
            rejected("wrongSeason", "Wrong season"),
            "matched to nothing"
        );
    }

    /// `[Grp] Show S2 - 03` parses as series `Show S2`, season 0 and
    /// absolute 3; matched by id to a standard series of two seasons, its
    /// aired position is 1x03. It is turned down for a 1x03 search, as
    /// upstream turns down any title of season 0.
    #[test]
    fn an_absolute_title_in_a_series_of_several_seasons_is_judged_as_upstream() {
        let mut second = ParsedEpisodeInfo::new("[Grp] Show S2 - 03 (1080p)");
        second.series_title = "Show S2".to_owned();
        second.season_numbers = vec![0];
        second.absolute_episode_numbers = vec![3];
        assert_eq!(
            standard_in(2, 1, 3, &second, Some(1)),
            rejected("wrongSeason", "Wrong season"),
            "aired position 1x03 in a series of two seasons"
        );
        let mut plain = ParsedEpisodeInfo::new("[Grp] Show - 03 (1080p)");
        plain.series_title = "Show".to_owned();
        plain.season_numbers = vec![0];
        plain.absolute_episode_numbers = vec![3];
        assert_eq!(
            standard_in(2, 1, 3, &plain, Some(1)),
            rejected("wrongSeason", "Wrong season"),
            "no season named, but two in the series"
        );
        assert_eq!(
            standard_in(1, 1, 3, &plain, Some(1)),
            None,
            "the same title in a series of one season (D222)"
        );
    }

    /// A series title naming a season is never taken for another, even
    /// in a series of one season.
    #[test]
    fn a_season_named_in_the_series_title_is_never_another() {
        let mut second = ParsedEpisodeInfo::new("[Grp] Show S2 - 03 (1080p)");
        second.series_title = "Show S2".to_owned();
        second.season_numbers = vec![0];
        second.absolute_episode_numbers = vec![3];
        assert_eq!(
            standard(1, 3, &second, Some(1)),
            rejected("wrongSeason", "Wrong season"),
            "S2 in the title, season 1 searched"
        );
        second.series_title = "Show S1".to_owned();
        assert_eq!(
            standard(1, 3, &second, Some(1)),
            None,
            "S1 in the title is the searched season"
        );
    }

    fn episode_in(id: i32, season: i32, scene_season: Option<i32>) -> EpisodeView {
        EpisodeView {
            id,
            series_id: 1,
            title: None,
            overview: None,
            air_date: None,
            air_date_utc: None,
            runtime: None,
            finale_type: None,
            monitored: true,
            last_search_time: None,
            season_number: season,
            episode_number: id,
            absolute_number: None,
            tvdb_id: None,
            tmdb_id: None,
            images: serde_json::Value::Array(Vec::new()),
            ratings: None,
            scene_season_number: scene_season,
            scene_episode_number: None,
            scene_absolute_number: None,
            unverified_scene_numbering: false,
            episode_file_id: None,
        }
    }

    fn by_id(episodes: Vec<EpisodeView>) -> HashMap<i32, EpisodeView> {
        episodes
            .into_iter()
            .map(|episode| (episode.id, episode))
            .collect()
    }

    #[test]
    fn regular_seasons_leave_out_specials_and_count_scene_seasons() {
        let one = by_id(vec![episode_in(1, 0, None), episode_in(2, 1, None)]);
        assert_eq!(regular_seasons(&one), 1, "specials aren't a regular season");
        let split = by_id(vec![episode_in(1, 1, None), episode_in(2, 1, Some(2))]);
        assert_eq!(regular_seasons(&split), 2, "XEM splits season 1 in two");
    }

    #[test]
    fn the_season_a_series_title_names() {
        assert_eq!(title_season("Show S2"), Some(2));
        assert_eq!(title_season("Show s02"), Some(2));
        assert_eq!(title_season("Show Season 3"), Some(3));
        assert_eq!(title_season("Show.Season.3"), Some(3));
        assert_eq!(title_season("Show Season3"), Some(3));
        assert_eq!(title_season("Show 2nd Season"), Some(2));
        assert_eq!(title_season("Show 3rd season"), Some(3));
        assert_eq!(title_season("Show"), None);
        assert_eq!(title_season("Shows"), None);
        assert_eq!(title_season("Show 2"), None);
        assert_eq!(title_season("Show Season"), None);
        assert_eq!(title_season("Show Seasons"), None);
        assert_eq!(title_season(""), None);
    }

    /// Sonarr's `SingleEpisodeSearchMatchSpecificationTests.AnimeSearchFixture`.
    #[test]
    fn an_anime_episode_search_turns_down_full_season_packs() {
        let searched = SearchKind::AnimeEpisode {
            absolute: 1,
            season: 1,
            episode: 1,
        };
        let mut release = ParsedEpisodeInfo::new("[Grp] Show - 01 [720p]");
        assert_eq!(
            single_episode_match(&searched, None, &release, None, 1),
            None,
            "not a full season"
        );
        release.full_season = true;
        assert_eq!(
            single_episode_match(&searched, None, &release, None, 1),
            rejected("fullSeason", "Full season pack"),
            "a full season in an episode search"
        );
        assert_eq!(
            single_episode_match(&searched, Some(1), &release, None, 1),
            None,
            "the anime season search's episode queries keep packs (D10)"
        );
    }

    #[test]
    fn season_searches_keep_their_packs() {
        let mut pack = parsed_s05e01();
        pack.episode_numbers = Vec::new();
        pack.full_season = true;
        assert_eq!(
            single_episode_match(&single_episode(5, 1), Some(5), &pack, Some(5), 5),
            None,
            "a one-episode group of a season search (D195)"
        );
        assert_eq!(
            single_episode_match(&SearchKind::Season { season: 5 }, None, &pack, Some(5), 5),
            None,
            "not a single episode search"
        );
    }

    #[test]
    fn disk_checks_run_only_when_nothing_else_rejects() {
        assert!(disk_checks_run(&[]), "nothing rejected");
        let space = Rejection::permanent("minimumFreeSpace", String::new());
        assert!(
            disk_checks_run(std::slice::from_ref(&space)),
            "free space is a disk check too"
        );
        let blocked = Rejection::permanent("blocklisted", String::new());
        assert!(
            !disk_checks_run(&[space, blocked]),
            "another check rejected"
        );
    }

    #[test]
    fn what_covers_a_season() {
        assert!(
            covers_season(true, &[1, 2, 3], &[]),
            "a season pack covers it even with nothing wanted"
        );
        assert!(
            covers_season(false, &season(), &[1, 2, 3]),
            "a batch holding every wanted episode"
        );
        assert!(
            !covers_season(false, &[1, 2], &[1, 2, 3]),
            "episode 3 is wanted and missing from it"
        );
        assert!(
            !covers_season(false, &[1], &[1]),
            "a lone episode never covers the season"
        );
        assert!(
            !covers_season(false, &[1, 2], &[]),
            "nothing wanted: only a season pack covers"
        );
    }
}

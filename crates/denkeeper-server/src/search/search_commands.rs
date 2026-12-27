//! The automatic search commands (upstream's `EpisodeSearchService`,
//! `SeasonSearchService`, `SeriesSearchService`): search, judge, grab.
//! Anime seasons search packs first (D10, D25); a season's releases that
//! cover it are grabbed before its single episodes (D195).

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{Command, CommandError, HandlerResult, Trigger};
use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::library::{
    self, EpisodeFilter, EpisodeView, SeriesType, WantedFilter, WantedOrder, WantedSort,
};
use denkeeper_db::sqlx::PgPool;
use denkeeper_indexers::SearchKind;
use denkeeper_matching::library::SeriesIdentity;
use serde::Deserialize;
use serde_json::Value;

use crate::search::cutoff_unmet::cutoff_qualities;
use crate::search::grab::ReleaseSource;
use crate::search::process::{Processed, process_decisions};
use crate::search::release_search::{
    DecisionOrder, ReleaseDecision, Search, SearchError, criteria, dedupe, episode_searches,
    memos_for, requests_sent, run_search, search_indexers, season_searches,
};
use crate::search::release_specs::Mode;
use crate::search::series_judge::SeriesJudge;
use crate::search::series_version_search;

/// What a search run reads once: every series' identity and the queue.
struct RunContext {
    identities: Vec<SeriesIdentity>,
    queue: Vec<TrackedDownload>,
    source: ReleaseSource,
}

impl RunContext {
    async fn load(pool: &PgPool, command: &Command) -> Result<Self, CommandError> {
        Ok(Self {
            identities: library::series_identities(pool).await.map_err(database)?,
            queue: downloads::queue_downloads(pool).await.map_err(database)?,
            source: if command.trigger == Trigger::Manual {
                ReleaseSource::UserInvokedSearch
            } else {
                ReleaseSource::Search
            },
        })
    }
}

fn database(error: denkeeper_db::sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

fn arguments<T: for<'de> Deserialize<'de>>(body: &Value, name: &str) -> Result<T, CommandError> {
    denkeeper_api::case_insensitive::from_value(body.clone())
        .map_err(|error| CommandError::new(format!("Invalid {name} arguments: {error}")))
}

/// `EpisodeSearchCommand`: each episode on its own, monitored or not.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct EpisodeSearchArguments {
    episode_ids: Vec<i32>,
}

pub async fn episode_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments: EpisodeSearchArguments =
        arguments(&command.body, command_names::EPISODE_SEARCH)?;
    let run = RunContext::load(pool, command).await?;
    let episodes = library::episode_views(
        pool,
        &EpisodeFilter {
            episode_ids: Some(arguments.episode_ids.clone()),
            ..EpisodeFilter::default()
        },
    )
    .await
    .map_err(database)?;
    let mut grabbed = 0;
    for episode in episodes {
        let series_id = episode.series_id;
        grabbed += search_group(pool, &run, series_id, vec![episode], false)
            .await?
            .grabbed;
    }
    Ok(Some(format!("{grabbed} episode(s) grabbed")))
}

/// `SeasonSearchCommand`: the whole season, monitored episodes only.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SeasonSearchArguments {
    series_id: i32,
    season_number: i32,
}

pub async fn season_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments: SeasonSearchArguments = arguments(&command.body, command_names::SEASON_SEARCH)?;
    let run = RunContext::load(pool, command).await?;
    let processed = search_season(
        pool,
        &run,
        arguments.series_id,
        arguments.season_number,
        false,
    )
    .await?;
    Ok(Some(format!("{} release(s) grabbed", processed.grabbed)))
}

/// `SeriesSearchCommand`: each monitored season (only missing episodes
/// when the profile doesn't upgrade); with no monitored season, each
/// monitored aired episode without a file.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SeriesSearchArguments {
    series_id: i32,
}

pub async fn series_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments: SeriesSearchArguments = arguments(&command.body, command_names::SERIES_SEARCH)?;
    let run = RunContext::load(pool, command).await?;
    let series_id = arguments.series_id;
    let Some(judge) = SeriesJudge::load(pool, series_id, &run.queue)
        .await
        .map_err(database)?
    else {
        return Err(CommandError::new(format!(
            "Series with ID {series_id} does not exist"
        )));
    };
    let seasons = library::season_views(pool, Some(&[series_id]))
        .await
        .map_err(database)?;
    let mut grabbed = 0;
    if seasons.iter().any(|season| season.monitored) {
        let missing_only = !judge.profile.upgrade_allowed;
        let mut numbers: Vec<i32> = seasons
            .iter()
            .filter(|season| season.monitored)
            .map(|season| season.season_number)
            .collect();
        numbers.sort_unstable();
        for season in numbers {
            grabbed += search_season(pool, &run, series_id, season, missing_only)
                .await?
                .grabbed;
        }
    } else {
        let now = Utc::now();
        let mut episodes: Vec<EpisodeView> = judge
            .episodes
            .values()
            .filter(|episode| {
                episode.monitored
                    && episode.episode_file_id.is_none()
                    && episode.aired_at().is_some_and(|aired| aired < now)
            })
            .cloned()
            .collect();
        episodes.sort_by_key(|episode| (episode.season_number, episode.episode_number));
        for episode in episodes {
            grabbed += search_group(pool, &run, series_id, vec![episode], false)
                .await?
                .grabbed;
        }
    }
    Ok(Some(format!("{grabbed} release(s) grabbed")))
}

/// `MissingEpisodeSearchCommand`: aired episodes without a file, not in
/// the queue, monitored or not as asked (upstream's default: monitored,
/// which the search after an add relies on).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MissingSearchArguments {
    series_id: Option<i32>,
    series_ids: Vec<i32>,
    monitored: bool,
}

impl Default for MissingSearchArguments {
    fn default() -> Self {
        Self {
            series_id: None,
            series_ids: Vec::new(),
            monitored: true,
        }
    }
}

pub async fn missing_episode_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments: MissingSearchArguments =
        arguments(&command.body, command_names::MISSING_EPISODE_SEARCH)?;
    let run = RunContext::load(pool, command).await?;
    let mut series_ids = arguments.series_ids.clone();
    series_ids.extend(arguments.series_id);
    let all_series = library::series_views(
        pool,
        (!series_ids.is_empty()).then_some(series_ids.as_slice()),
    )
    .await
    .map_err(database)?;
    let queued: HashSet<i32> = run
        .queue
        .iter()
        .flat_map(|tracked| tracked.episode_ids.iter().copied())
        .collect();
    let now = Utc::now();
    let mut groups: Vec<(i32, Vec<EpisodeView>)> = Vec::new();
    for series in &all_series {
        let episodes = library::episode_views(
            pool,
            &EpisodeFilter {
                series_ids: Some(vec![series.id]),
                ..EpisodeFilter::default()
            },
        )
        .await
        .map_err(database)?;
        let mut seasons: BTreeMap<i32, Vec<EpisodeView>> = BTreeMap::new();
        for episode in episodes {
            let monitored = episode.monitored && series.monitored;
            if monitored != arguments.monitored
                || episode.episode_file_id.is_some()
                || episode.aired_at().is_none_or(|aired| aired >= now)
                || queued.contains(&episode.id)
            {
                continue;
            }
            seasons
                .entry(episode.season_number)
                .or_default()
                .push(episode);
        }
        groups.extend(seasons.into_values().map(|episodes| (series.id, episodes)));
    }
    // Upstream's order: the group searched longest ago first.
    groups.sort_by_key(|(_, episodes)| {
        episodes
            .iter()
            .map(|episode| episode.last_search_time.unwrap_or(DateTime::<Utc>::MIN_UTC))
            .min()
    });
    let mut grabbed = 0;
    for (series_id, episodes) in groups {
        match search_group(pool, &run, series_id, episodes, arguments.monitored).await {
            Ok(processed) => grabbed += processed.grabbed,
            Err(error) => {
                tracing::warn!(series_id, error = %error.message, "missing episode search failed")
            }
        }
    }
    Ok(Some(format!("{grabbed} release(s) grabbed")))
}

/// `CutoffUnmetEpisodeSearchCommand`: episodes the Cutoff Unmet list
/// shows for these filters (a file below its profile's quality cutoff, no
/// specials), not in the queue; monitored by default, as upstream.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CutoffSearchArguments {
    series_id: Option<i32>,
    series_ids: Vec<i32>,
    monitored: bool,
    quality_profile_ids: Vec<i32>,
    series_type: Vec<String>,
    quality: Vec<i32>,
}

impl Default for CutoffSearchArguments {
    fn default() -> Self {
        Self {
            series_id: None,
            series_ids: Vec::new(),
            monitored: true,
            quality_profile_ids: Vec::new(),
            series_type: Vec::new(),
            quality: Vec::new(),
        }
    }
}

pub async fn cutoff_unmet_episode_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments: CutoffSearchArguments =
        arguments(&command.body, command_names::CUTOFF_UNMET_EPISODE_SEARCH)?;
    let run = RunContext::load(pool, command).await?;
    let mut series_ids = arguments.series_ids;
    series_ids.extend(arguments.series_id);
    let filter = WantedFilter {
        monitored: arguments.monitored,
        include_specials: false,
        series_ids,
        quality_profile_ids: arguments.quality_profile_ids,
        series_types: arguments
            .series_type
            .iter()
            .map(|kind| kind.trim().to_ascii_lowercase())
            .collect(),
        qualities: arguments.quality,
        series_tags: Vec::new(),
    };
    let profiles = denkeeper_db::profiles::quality_profiles(pool)
        .await
        .map_err(database)?;
    let below = cutoff_qualities(&profiles);
    // Upstream reads one page of 100,000.
    let order = WantedOrder {
        sort: WantedSort::AiredAt,
        descending: false,
        limit: 100_000,
        offset: 0,
    };
    let found = library::cutoff_page(pool, &filter, &below, order)
        .await
        .map_err(database)?;
    let queued: HashSet<i32> = run
        .queue
        .iter()
        .flat_map(|tracked| tracked.episode_ids.iter().copied())
        .collect();
    let wanted: Vec<i32> = found
        .episode_ids
        .into_iter()
        .filter(|id| !queued.contains(id))
        .collect();
    let episodes = if wanted.is_empty() {
        Vec::new()
    } else {
        library::episode_views(
            pool,
            &EpisodeFilter {
                episode_ids: Some(wanted),
                ..EpisodeFilter::default()
            },
        )
        .await
        .map_err(database)?
    };
    let mut seasons: BTreeMap<(i32, i32), Vec<EpisodeView>> = BTreeMap::new();
    for episode in episodes {
        seasons
            .entry((episode.series_id, episode.season_number))
            .or_default()
            .push(episode);
    }
    let mut groups: Vec<(i32, Vec<EpisodeView>)> = seasons
        .into_iter()
        .map(|((series_id, _), episodes)| (series_id, episodes))
        .collect();
    // Upstream's order: the group searched longest ago first.
    groups.sort_by_key(|(_, episodes)| {
        episodes
            .iter()
            .map(|episode| episode.last_search_time.unwrap_or(DateTime::<Utc>::MIN_UTC))
            .min()
    });
    let mut grabbed = 0;
    for (series_id, episodes) in groups {
        match search_group(pool, &run, series_id, episodes, arguments.monitored).await {
            Ok(processed) => grabbed += processed.grabbed,
            Err(error) => {
                tracing::warn!(series_id, error = %error.message, "cutoff unmet search failed")
            }
        }
    }
    Ok(Some(format!("{grabbed} release(s) grabbed")))
}

/// A season: all its episodes, or those without a file.
async fn search_season(
    pool: &PgPool,
    run: &RunContext,
    series_id: i32,
    season: i32,
    missing_only: bool,
) -> Result<Processed, CommandError> {
    let episodes: Vec<EpisodeView> = library::episode_views(
        pool,
        &EpisodeFilter {
            series_ids: Some(vec![series_id]),
            season_number: Some(season),
            ..EpisodeFilter::default()
        },
    )
    .await
    .map_err(database)?
    .into_iter()
    .filter(|episode| !missing_only || episode.episode_file_id.is_none())
    .collect();
    if episodes.is_empty() {
        return Ok(Processed::default());
    }
    search_group(pool, run, series_id, episodes, true).await
}

/// One episode, or several of one season: search, judge, grab. Marks the
/// searched episodes' last search time.
async fn search_group(
    pool: &PgPool,
    run: &RunContext,
    series_id: i32,
    episodes: Vec<EpisodeView>,
    monitored_only: bool,
) -> Result<Processed, CommandError> {
    let Some(judge) = SeriesJudge::load(pool, series_id, &run.queue)
        .await
        .map_err(database)?
    else {
        return Err(CommandError::new(format!(
            "Series with ID {series_id} does not exist"
        )));
    };
    let indexers = search_indexers(pool, &judge.info.tags, false)
        .await
        .map_err(database)?;
    let memos = memos_for(&indexers);
    let mode = Mode::Search {
        monitored_only,
        user_invoked: run.source == ReleaseSource::UserInvokedSearch,
    };
    let judges = HashMap::from([(series_id, &judge)]);
    let searched: Vec<i32> = episodes.iter().map(|episode| episode.id).collect();
    let processed = if episodes.len() == 1 {
        let searches = episode_searches(&judge.info, &episodes[0]).map_err(search_error)?;
        let mut decisions = Vec::new();
        for search in &searches {
            decisions.extend(
                run_search(
                    pool,
                    &run.identities,
                    &judge,
                    &indexers,
                    search,
                    mode,
                    &memos,
                )
                .await,
            );
        }
        process(
            pool,
            decisions,
            &judges,
            run.source,
            DecisionOrder::Upstream,
            &HashSet::new(),
        )
        .await?
    } else if judge.info.series_type == SeriesType::Anime && episodes[0].season_number > 0 {
        anime_season(
            pool,
            run,
            &judge,
            &indexers,
            &memos,
            &episodes,
            monitored_only,
        )
        .await?
    } else {
        let mut decisions = Vec::new();
        for search in &season_searches(&judge.info, &episodes) {
            decisions.extend(
                run_search(
                    pool,
                    &run.identities,
                    &judge,
                    &indexers,
                    search,
                    mode,
                    &memos,
                )
                .await,
            );
        }
        process(
            pool,
            decisions,
            &judges,
            run.source,
            DecisionOrder::SeasonPacksFirst,
            &HashSet::new(),
        )
        .await?
    };
    // The series' monitored versions, judged on the same results (the
    // memos answer their queries; D186). Anime seasons' own searches
    // stay the main version's.
    let mut processed = processed;
    if episodes.len() == 1 || judge.info.series_type != SeriesType::Anime {
        let versions = series_version_search::monitored_versions(pool, series_id)
            .await
            .map_err(database)?;
        if !versions.is_empty() {
            let run = series_version_search::VersionRun {
                identities: &run.identities,
                queue: &run.queue,
                indexers: &indexers,
                memos: &memos,
                mode,
                source: run.source,
            };
            let mut grabbed = std::mem::take(&mut processed.grabbed_guids);
            processed.grabbed += series_version_search::search_versions(
                pool,
                &run,
                versions,
                &episodes,
                &mut grabbed,
            )
            .await
            .map_err(database)?;
            processed.grabbed_guids = grabbed;
        }
    }
    library::set_last_search_time(pool, &searched)
        .await
        .map_err(database)?;
    tracing::info!(
        series = %judge.info.title,
        episodes = searched.len(),
        requests = requests_sent(&memos),
        grabbed = processed.grabbed,
        "automatic search finished"
    );
    Ok(processed)
}

fn search_error(error: SearchError) -> CommandError {
    match error {
        SearchError::Failed(message) => CommandError::new(message),
        SearchError::Database(error) => database(error),
    }
}

async fn process(
    pool: &PgPool,
    decisions: Vec<ReleaseDecision>,
    judges: &HashMap<i32, &SeriesJudge>,
    source: ReleaseSource,
    order: DecisionOrder,
    already_grabbed: &HashSet<i32>,
) -> Result<Processed, CommandError> {
    process_decisions(
        pool,
        dedupe(decisions),
        judges,
        source,
        order,
        already_grabbed,
        None,
    )
    .await
    .map_err(database)
}

/// D10: pack queries first unless the season is still airing; then one
/// query per wanted aired episode that neither a grab, a pack held for
/// the delay (D195) nor the queue covers. Both steps rank the releases
/// covering the season first (D195).
async fn anime_season(
    pool: &PgPool,
    run: &RunContext,
    judge: &SeriesJudge,
    indexers: &[denkeeper_db::indexers::IndexerRow],
    memos: &crate::search::release_search::SearchMemos,
    episodes: &[EpisodeView],
    monitored_only: bool,
) -> Result<Processed, CommandError> {
    let now = Utc::now();
    let season = episodes[0].season_number;
    let season_episodes: Vec<&EpisodeView> = judge
        .episodes
        .values()
        .filter(|episode| episode.season_number == season)
        .collect();
    let aired = |episode: &EpisodeView| counts_as_aired(episode, &season_episodes, now);
    let airing = season_episodes.iter().any(|episode| !aired(episode));
    let mode = Mode::Search {
        monitored_only,
        user_invoked: run.source == ReleaseSource::UserInvokedSearch,
    };
    let judges = HashMap::from([(judge.info.id, judge)]);
    let ids: Vec<i32> = episodes.iter().map(|episode| episode.id).collect();
    let mut processed = Processed::default();
    if !airing {
        let packs = Search {
            criteria: criteria(
                &judge.info,
                SearchKind::AnimeSeason {
                    season,
                    packs_first: true,
                },
            ),
            episode_ids: ids.clone(),
            season: Some(season),
        };
        let decisions =
            run_search(pool, &run.identities, judge, indexers, &packs, mode, memos).await;
        processed = process(
            pool,
            decisions,
            &judges,
            run.source,
            DecisionOrder::SeasonPacksFirst,
            &HashSet::new(),
        )
        .await?;
    }
    let uncovered: Vec<&EpisodeView> = episodes
        .iter()
        .filter(|episode| {
            aired(episode)
                && (!monitored_only || episode.monitored)
                && judge.wants(episode)
                && !judge.is_queued(episode.id)
                && !processed.grabbed_episodes.contains(&episode.id)
                && !processed.held_pack_episodes.contains(&episode.id)
        })
        .collect();
    if uncovered.is_empty() {
        return Ok(processed);
    }
    let mut decisions = Vec::new();
    for episode in uncovered {
        let search = Search {
            criteria: criteria(
                &judge.info,
                SearchKind::AnimeEpisode {
                    absolute: episode.absolute_number.unwrap_or(0),
                    season: episode.season_number,
                    episode: episode.episode_number,
                },
            ),
            episode_ids: ids.clone(),
            season: Some(season),
        };
        decisions
            .extend(run_search(pool, &run.identities, judge, indexers, &search, mode, memos).await);
    }
    let covered: HashSet<i32> = processed
        .grabbed_episodes
        .union(&processed.held_pack_episodes)
        .copied()
        .collect();
    let more = process(
        pool,
        decisions,
        &judges,
        run.source,
        DecisionOrder::SeasonPacksFirst,
        &covered,
    )
    .await?;
    processed.grabbed += more.grabbed;
    processed.failed += more.failed;
    processed.grabbed_episodes.extend(more.grabbed_episodes);
    processed.held_pack_episodes.extend(more.held_pack_episodes);
    Ok(processed)
}

/// D10's aired rule: aired or airing within 24 hours; an episode with no
/// air date counts as aired once a later episode of its season has.
fn counts_as_aired(episode: &EpisodeView, season: &[&EpisodeView], now: DateTime<Utc>) -> bool {
    let soon = now + Duration::hours(24);
    match episode.aired_at() {
        Some(aired) => aired <= soon,
        None => season.iter().any(|other| {
            other.episode_number > episode.episode_number
                && other.aired_at().is_some_and(|aired| aired <= soon)
        }),
    }
}

#[cfg(test)]
mod tests {
    use denkeeper_db::library::SeriesSearchInfo;

    use super::*;

    #[test]
    fn a_missing_search_is_of_monitored_episodes_unless_asked() {
        let plain: MissingSearchArguments =
            arguments(&serde_json::json!({"seriesId": 3}), "MissingEpisodeSearch").unwrap();
        assert!(
            plain.monitored,
            "upstream's default, as the add's search sends it"
        );
        let not: MissingSearchArguments = arguments(
            &serde_json::json!({"monitored": false}),
            "MissingEpisodeSearch",
        )
        .unwrap();
        assert!(
            !not.monitored,
            "monitored false searches unmonitored episodes too"
        );
    }

    fn episode(number: i32, aired_days_ago: Option<i64>) -> EpisodeView {
        EpisodeView {
            id: number,
            series_id: 1,
            title: None,
            overview: None,
            air_date: None,
            air_date_utc: aired_days_ago.map(|days| Utc::now() - Duration::days(days)),
            runtime: None,
            finale_type: None,
            monitored: true,
            last_search_time: None,
            season_number: 1,
            episode_number: number,
            absolute_number: None,
            tvdb_id: None,
            tmdb_id: None,
            images: serde_json::Value::Array(Vec::new()),
            ratings: None,
            scene_season_number: None,
            scene_episode_number: None,
            scene_absolute_number: None,
            unverified_scene_numbering: false,
            episode_file_id: None,
        }
    }

    fn series(series_type: SeriesType) -> SeriesSearchInfo {
        SeriesSearchInfo {
            id: 1,
            title: "Show".to_owned(),
            series_type,
            tags: Vec::new(),
            alternate_titles: Vec::new(),
            season_titles: vec![(2, "Show Part Two".to_owned())],
            tvdb_id: Some(70001),
            tmdb_id: None,
            tvrage_id: None,
            tvmaze_id: None,
            imdb_id: None,
            quality_profile_id: 1,
            runtime: 0,
            monitored: true,
            original_language: None,
            year: None,
        }
    }

    /// Episode `number` of season 1, which XEM puts at `scene`.
    fn scene(number: i32, scene: Option<(i32, i32, i32)>) -> EpisodeView {
        let mut episode = episode(number, Some(10));
        if let Some((season, number, absolute)) = scene {
            episode.scene_season_number = Some(season);
            episode.scene_episode_number = Some(number);
            episode.scene_absolute_number = Some(absolute);
        }
        episode.absolute_number = Some(number);
        episode
    }

    #[test]
    fn searches_use_scene_numbers_where_xem_has_them() {
        let standard = series(SeriesType::Standard);
        let mapped = scene(3, Some((2, 1, 3)));
        let searches = episode_searches(&standard, &mapped).unwrap();
        assert_eq!(
            searches[0].criteria.kind,
            SearchKind::SingleEpisode {
                season: 2,
                episode: 1
            }
        );
        let plain = scene(2, None);
        assert_eq!(
            episode_searches(&standard, &plain).unwrap()[0]
                .criteria
                .kind,
            SearchKind::SingleEpisode {
                season: 1,
                episode: 2
            }
        );
        let anime = series(SeriesType::Anime);
        assert_eq!(
            episode_searches(&anime, &scene(4, Some((2, 2, 14)))).unwrap()[0]
                .criteria
                .kind,
            SearchKind::AnimeEpisode {
                absolute: 14,
                season: 2,
                episode: 2
            }
        );

        // XEM splits season 1: one search per scene season, each for its
        // own episodes; a lone episode is searched as itself.
        let season = [
            scene(1, Some((1, 1, 1))),
            scene(2, Some((1, 2, 2))),
            scene(3, Some((2, 1, 3))),
        ];
        let searches = season_searches(&standard, &season);
        let kinds: Vec<(&SearchKind, &[i32])> = searches
            .iter()
            .map(|search| (&search.criteria.kind, search.episode_ids.as_slice()))
            .collect();
        assert_eq!(
            kinds,
            [
                (&SearchKind::Season { season: 1 }, &[1, 2][..]),
                (
                    &SearchKind::SingleEpisode {
                        season: 2,
                        episode: 1
                    },
                    &[3][..]
                ),
            ]
        );
        // XEM's name for scene season 2 goes with season 2's searches only.
        let titles: Vec<(Vec<String>, Vec<String>)> = season_searches(&anime, &season)
            .into_iter()
            .map(|search| {
                (
                    search.criteria.scene_titles,
                    search.criteria.season_scene_titles,
                )
            })
            .collect();
        assert_eq!(titles[0], (vec!["Show".to_owned()], Vec::new()));
        assert_eq!(
            titles[1],
            (
                vec!["Show".to_owned(), "Show Part Two".to_owned()],
                vec!["Show Part Two".to_owned()]
            )
        );
        let anime_seasons: Vec<SearchKind> = season_searches(&anime, &season)
            .into_iter()
            .map(|search| search.criteria.kind)
            .collect();
        assert_eq!(
            anime_seasons,
            [
                SearchKind::AnimeSeason {
                    season: 1,
                    packs_first: false
                },
                SearchKind::AnimeSeason {
                    season: 2,
                    packs_first: false
                },
            ]
        );
    }

    #[test]
    fn undated_episodes_count_once_a_later_one_aired() {
        let first = episode(1, None);
        let second = episode(2, Some(3));
        let third = episode(3, None);
        let season = [&first, &second, &third];
        let now = Utc::now();
        assert!(
            counts_as_aired(&first, &season, now),
            "episode 2 aired after it"
        );
        assert!(
            counts_as_aired(&second, &season, now),
            "an episode with a past air date has aired"
        );
        assert!(
            !counts_as_aired(&third, &season, now),
            "nothing aired after it"
        );
        let tomorrow = episode(4, Some(-2));
        assert!(!counts_as_aired(&tomorrow, &season, now), "two days ahead");
    }
}

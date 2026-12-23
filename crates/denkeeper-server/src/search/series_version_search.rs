//! Automatic searches for a series' extra versions (D186, 20e5): the
//! releases a series search or the RSS feed found are judged again by
//! each monitored version's judge and the best approved ones grabbed for
//! the version, so one indexer search serves the series and its versions
//! (the search memos answer the version's queries from memory). A
//! release grabbed in the same run isn't grabbed again. Releases a delay
//! holds back aren't held for a version: the next search or sync judges
//! them again.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{Duration, Utc};
use denkeeper_db::commands::{Command, CommandError, HandlerResult, Trigger};
use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::library::{self, EpisodeFilter, EpisodeView, SeriesVersionRow};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::ReleaseInfo;
use denkeeper_matching::library::SeriesIdentity;
use serde::Deserialize;

use crate::search::grab::{GrabError, GrabRequest, ReleaseSource, grab};
use crate::search::release_search::{
    DecisionContext, ReleaseDecision, Search, SearchMemos, Source, decide, dedupe,
    episode_searches, memos_for, prioritize, run_search, search_indexers, season_searches,
};
use crate::search::release_specs::Mode;
use crate::search::series_judge::SeriesJudge;

/// Grabs the best approved of `decisions` (judged by a version's judge)
/// for the version, one release per episode; `grabbed` holds the guids
/// grabbed in this run and takes the new ones. Returns the grabs.
///
/// # Errors
/// The database's.
pub async fn grab_for_version(
    pool: &PgPool,
    judge: &SeriesJudge,
    decisions: Vec<ReleaseDecision>,
    grabbed: &mut HashSet<String>,
    source: ReleaseSource,
) -> Result<usize, sqlx::Error> {
    let Some(version) = &judge.version else {
        return Ok(0);
    };
    let mut decisions: Vec<ReleaseDecision> = dedupe(decisions)
        .into_iter()
        .filter(|decision| {
            decision.approved()
                && decision.series_id == Some(judge.info.id)
                && !decision.episode_ids.is_empty()
                && !grabbed.contains(&decision.release.guid)
        })
        .collect();
    prioritize(&mut decisions);
    let mut taken: HashSet<i32> = HashSet::new();
    let mut grabs = 0;
    let two_weeks_ago = Utc::now() - Duration::days(14);
    for decision in decisions {
        if decision.episode_ids.iter().any(|id| taken.contains(id)) {
            continue;
        }
        let recent = decision.episode_ids.iter().any(|id| {
            judge
                .episodes
                .get(id)
                .and_then(EpisodeView::aired_at)
                .is_some_and(|aired| aired >= two_weeks_ago)
        });
        let guid = decision.release.guid.clone();
        let title = decision.release.title.clone();
        let episode_ids = decision.episode_ids.clone();
        let request = GrabRequest {
            decision,
            series_id: judge.info.id,
            episode_ids: episode_ids.clone(),
            declared: false,
            download_client_id: None,
            series_tags: judge.info.tags.clone(),
            recent,
            source,
            version_id: Some(version.id),
        };
        match grab(pool, &request).await {
            Ok(_) => {
                grabbed.insert(guid);
                taken.extend(episode_ids);
                grabs += 1;
            }
            Err(GrabError::Planned) => taken.extend(episode_ids),
            Err(GrabError::Database(error)) => return Err(error),
            Err(error) => {
                tracing::warn!(%title, %error, version = %version.name, "version's release not grabbed");
            }
        }
    }
    Ok(grabs)
}

/// What a search run shares with its versions' searches.
pub struct VersionRun<'a> {
    pub identities: &'a [SeriesIdentity],
    pub queue: &'a [TrackedDownload],
    pub indexers: &'a [denkeeper_db::indexers::IndexerRow],
    pub memos: &'a SearchMemos,
    pub mode: Mode,
    pub source: ReleaseSource,
}

/// The searches of a group of episodes: one episode's, or a season's.
fn searches_for(judge: &SeriesJudge, episodes: &[EpisodeView]) -> Vec<Search> {
    match episodes {
        [] => Vec::new(),
        [one] => episode_searches(&judge.info, one).unwrap_or_default(),
        several => season_searches(&judge.info, several),
    }
}

/// Searches `episodes` (one, or several of one season) for each of
/// `versions` and grabs for them. Returns the grabs.
///
/// # Errors
/// The database's.
pub async fn search_versions(
    pool: &PgPool,
    run: &VersionRun<'_>,
    versions: Vec<SeriesVersionRow>,
    episodes: &[EpisodeView],
    grabbed: &mut HashSet<String>,
) -> Result<usize, sqlx::Error> {
    let mut grabs = 0;
    for version in versions {
        let series_id = version.series_id;
        let Some(judge) = SeriesJudge::load_for(pool, series_id, run.queue, Some(version)).await?
        else {
            continue;
        };
        let mut decisions = Vec::new();
        for search in &searches_for(&judge, episodes) {
            decisions.extend(
                run_search(
                    pool,
                    run.identities,
                    &judge,
                    run.indexers,
                    search,
                    run.mode,
                    run.memos,
                )
                .await,
            );
        }
        grabs += grab_for_version(pool, &judge, decisions, grabbed, run.source).await?;
    }
    Ok(grabs)
}

/// The monitored versions of a series.
///
/// # Errors
/// The database's.
pub async fn monitored_versions(
    pool: &PgPool,
    series_id: i32,
) -> Result<Vec<SeriesVersionRow>, sqlx::Error> {
    Ok(library::series_versions(pool, Some(&[series_id]))
        .await?
        .into_iter()
        .filter(|version| version.monitored)
        .collect())
}

/// RSS for the series' monitored versions: `releases` (the feeds' and
/// held ones) judged by each version's judge, the best grabbed for it.
///
/// # Errors
/// The database's.
pub async fn rss_versions(
    pool: &PgPool,
    releases: &[(Source, ReleaseInfo)],
    series_ids: &HashSet<i32>,
    identities: &[SeriesIdentity],
    queue: &[TrackedDownload],
    grabbed: &mut HashSet<String>,
) -> Result<usize, sqlx::Error> {
    let ids: Vec<i32> = series_ids.iter().copied().collect();
    let versions: Vec<SeriesVersionRow> = library::series_versions(pool, Some(&ids))
        .await?
        .into_iter()
        .filter(|version| version.monitored)
        .collect();
    if versions.is_empty() {
        return Ok(0);
    }
    let indexer_settings = denkeeper_db::client_settings::indexer_settings(pool).await?;
    let mut grabs = 0;
    for version in versions {
        let series_id = version.series_id;
        let Some(judge) = SeriesJudge::load_for(pool, series_id, queue, Some(version)).await?
        else {
            continue;
        };
        let judges = HashMap::from([(series_id, &judge)]);
        let context = DecisionContext {
            identities,
            target: None,
            judges: &judges,
            search: None,
            mode: Mode::Rss,
            now: Utc::now(),
            indexer_settings,
        };
        let decisions: Vec<ReleaseDecision> = releases
            .iter()
            .filter(|(_, release)| {
                crate::search::release_search::release_series(identities, release)
                    == Some(series_id)
            })
            .map(|(source, release)| decide(&context, source.clone(), release.clone()))
            .collect();
        grabs += grab_for_version(pool, &judge, decisions, grabbed, ReleaseSource::Rss).await?;
    }
    Ok(grabs)
}

/// `SeriesVersionsSearch`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct VersionsSearchArguments {
    version_ids: Vec<i32>,
    /// Only these episodes (a failed version download's redownload).
    episode_ids: Vec<i32>,
    /// Only this season (the version's Search on the series page).
    season_number: Option<i32>,
}

/// `SeriesVersionsSearch` (Denkeeper's): each version asked for searched
/// on its own, by season (each episode alone when one is asked for), its
/// best releases grabbed. Without episodes or a season, the monitored
/// seasons. Monitored versions only unless a user started it.
///
/// # Errors
/// Invalid arguments or a database error.
pub async fn series_versions_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let arguments: VersionsSearchArguments =
        denkeeper_api::case_insensitive::from_value(command.body.clone()).map_err(|error| {
            CommandError::new(format!("Invalid SeriesVersionsSearch arguments: {error}"))
        })?;
    let user_invoked = command.trigger == Trigger::Manual;
    let versions: Vec<SeriesVersionRow> = library::series_versions(pool, None)
        .await
        .map_err(database)?
        .into_iter()
        .filter(|version| arguments.version_ids.contains(&version.id))
        .filter(|version| user_invoked || version.monitored)
        .collect();
    let identities = library::series_identities(pool).await.map_err(database)?;
    let queue = downloads::queue_downloads(pool).await.map_err(database)?;
    let source = if user_invoked {
        ReleaseSource::UserInvokedSearch
    } else {
        ReleaseSource::Search
    };
    let mut grabbed = HashSet::new();
    let mut grabs = 0;
    for version in &versions {
        let series_id = version.series_id;
        let episodes = library::episode_views(
            pool,
            &EpisodeFilter {
                series_ids: Some(vec![series_id]),
                ..EpisodeFilter::default()
            },
        )
        .await
        .map_err(database)?;
        let seasons = library::season_views(pool, Some(&[series_id]))
            .await
            .map_err(database)?;
        let mut groups: BTreeMap<i32, Vec<EpisodeView>> = BTreeMap::new();
        for episode in episodes {
            let wanted = if arguments.episode_ids.is_empty() {
                match arguments.season_number {
                    Some(season) => episode.season_number == season,
                    None => seasons.iter().any(|season| {
                        season.monitored && season.season_number == episode.season_number
                    }),
                }
            } else {
                arguments.episode_ids.contains(&episode.id)
            };
            if wanted {
                groups
                    .entry(episode.season_number)
                    .or_default()
                    .push(episode);
            }
        }
        let Some(info) = library::series_search_info(pool, series_id)
            .await
            .map_err(database)?
        else {
            continue;
        };
        let indexers = search_indexers(pool, &info.tags, false)
            .await
            .map_err(database)?;
        let memos = memos_for(&indexers);
        let run = VersionRun {
            identities: &identities,
            queue: &queue,
            indexers: &indexers,
            memos: &memos,
            mode: Mode::Search {
                monitored_only: !user_invoked,
                user_invoked,
            },
            source,
        };
        for (_, group) in groups {
            // Asked-for episodes are searched one by one, as upstream's
            // redownload does for a few.
            let singles = !arguments.episode_ids.is_empty() && group.len() < 3;
            let chunks: Vec<Vec<EpisodeView>> = if singles {
                group.into_iter().map(|episode| vec![episode]).collect()
            } else {
                vec![group]
            };
            for chunk in chunks {
                grabs += search_versions(pool, &run, vec![version.clone()], &chunk, &mut grabbed)
                    .await
                    .map_err(database)?;
            }
        }
    }
    Ok(Some(format!(
        "Completed search for {} versions. {grabs} reports downloaded.",
        versions.len()
    )))
}

//! RSS sync for movies (Radarr's `RssSyncService` and
//! `FetchAndParseRssService`; D140): every RSS-enabled movie indexer's
//! feed and the movies' pending releases, judged and grabbed or held;
//! the pending releases alone for `ProcessPendingReleases` (D192).

use std::collections::HashMap;

use chrono::Utc;
use denkeeper_db::indexers::{self, IndexerRow};
use denkeeper_db::movies;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::ReleaseInfo;
use denkeeper_profiles::Library;
use tokio::task::JoinSet;

use crate::client_cache;
use crate::movie_search::movie_decision::{MovieContext, MovieDecision, MovieSource};
use crate::movie_search::movie_process::{MovieProcessed, process_movie_decisions};
use crate::movie_search::movie_release_search::{
    decide_movie_releases, movie_decision_settings, movie_source,
};
use crate::search::grab::ReleaseSource;
use crate::search::pending::release_from_json;
use crate::search::release_specs::Mode;
use crate::search::rss_sync::{Feeds, RssFeed, fetch_rss_feed, keep_marks};

/// The RSS-enabled movie indexers not backing off.
async fn rss_indexers(pool: &PgPool) -> Result<Vec<IndexerRow>, sqlx::Error> {
    let enabled = indexers::indexers(pool, Library::Movies)
        .await?
        .into_iter()
        .filter(|row| row.definition.enable_rss)
        .collect();
    Ok(crate::search::indexer_health::available(pool, enabled).await)
}

/// Radarr's `FetchAndParseRssService.Fetch`: every RSS-enabled movie
/// indexer's recent releases at once, each feed paged back to its last
/// sync's mark (D192); one failing is logged and skipped. The marks are
/// the caller's to keep.
///
/// # Errors
/// The database's.
pub async fn fetch_movie_feeds(pool: &PgPool) -> Result<Feeds<MovieSource>, sqlx::Error> {
    let mut tasks = JoinSet::new();
    for row in rss_indexers(pool).await? {
        let pool = pool.clone();
        tasks.spawn(async move {
            let definition = &row.definition;
            let source = movie_source(&row);
            let indexer = match client_cache::movie_indexer(
                row.id,
                &definition.implementation,
                &definition.settings,
            ) {
                Ok(indexer) => indexer,
                Err(error) => {
                    tracing::warn!(indexer = %definition.name, %error, "indexer can't be built");
                    return (source, RssFeed::default());
                }
            };
            match fetch_rss_feed(&pool, &indexer, Library::Movies, row.id, &definition.name).await {
                Ok(feed) => (source, feed),
                Err(error) => {
                    tracing::warn!(indexer = %definition.name, %error, "RSS feed failed");
                    (source, RssFeed::default())
                }
            }
        });
    }
    let mut feeds = Feeds {
        releases: Vec::new(),
        marks: Vec::new(),
    };
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok((source, feed)) => feeds.add(&source, feed),
            Err(error) => tracing::error!(%error, "RSS task failed"),
        }
    }
    Ok(feeds)
}

/// Radarr's `GetPending`: the movies' held releases with their indexer as
/// a source; those of indexers gone or backing off are left out
/// (`FilterBlockedIndexers`), a pushed one of no indexer is kept.
async fn pending_sources(pool: &PgPool) -> Result<Vec<(MovieSource, ReleaseInfo)>, sqlx::Error> {
    let available = crate::search::indexer_health::available(
        pool,
        indexers::indexers(pool, Library::Movies).await?,
    )
    .await;
    let mut found = Vec::new();
    for pending in movies::movie_pending_releases(pool).await? {
        let Some(release) = release_from_json(&pending.release) else {
            continue;
        };
        let source = match pending.indexer_id {
            None => MovieSource {
                name: pending.release["indexer"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                ..MovieSource::default()
            },
            Some(id) => match available.iter().find(|row| row.id == id) {
                Some(row) => movie_source(row),
                None => continue,
            },
        };
        found.push((source, release));
    }
    Ok(found)
}

/// Judges releases as RSS (Radarr's `GetRssDecision`).
async fn rss_decisions(
    pool: &PgPool,
    releases: Vec<(MovieSource, ReleaseInfo)>,
) -> Result<
    (
        Vec<MovieDecision>,
        HashMap<i32, crate::movie_search::movie_decision::MovieJudge>,
    ),
    sqlx::Error,
> {
    let context = MovieContext {
        mode: Mode::Rss,
        searched_movie: None,
        pushed: false,
        settings: movie_decision_settings(pool).await?,
        now: Utc::now(),
    };
    decide_movie_releases(pool, releases, &context, HashMap::new()).await
}

/// What a movie RSS sync did.
#[derive(Debug, Default)]
pub struct MovieRssSynced {
    /// Feed and pending releases judged.
    pub found: usize,
    pub processed: MovieProcessed,
}

/// Radarr's `RssSyncService.Sync`: the feeds and the held releases judged
/// as RSS and processed (grabbed, held, or held ones now rejected
/// dropped).
///
/// # Errors
/// The database's.
pub async fn movie_rss_sync(pool: &PgPool) -> Result<MovieRssSynced, sqlx::Error> {
    let feeds = fetch_movie_feeds(pool).await?;
    let mut releases = feeds.releases;
    releases.extend(pending_sources(pool).await?);
    let synced = judge_and_process(pool, releases).await?;
    keep_marks(pool, &feeds.marks).await;
    tracing::info!(
        found = synced.found,
        grabbed = synced.processed.grabbed,
        pending = synced.processed.pending,
        "movie RSS sync finished"
    );
    Ok(synced)
}

/// The movies' part of `ProcessPendingReleases` (D192): their held
/// releases judged as RSS and processed, no feed fetched.
///
/// # Errors
/// The database's.
pub async fn process_movie_pending(pool: &PgPool) -> Result<MovieRssSynced, sqlx::Error> {
    let releases = pending_sources(pool).await?;
    if releases.is_empty() {
        return Ok(MovieRssSynced::default());
    }
    judge_and_process(pool, releases).await
}

/// Judges `releases` as RSS and processes the decisions, the movies'
/// monitored versions too (D186).
async fn judge_and_process(
    pool: &PgPool,
    releases: Vec<(MovieSource, ReleaseInfo)>,
) -> Result<MovieRssSynced, sqlx::Error> {
    let found = releases.len();
    let (decisions, judges) = rss_decisions(pool, releases).await?;
    let for_versions = decisions.clone();
    let mut processed =
        process_movie_decisions(pool, decisions, &judges, ReleaseSource::Rss, None).await?;
    // The same releases for the movies' monitored versions (D186).
    let context = MovieContext {
        mode: Mode::Rss,
        searched_movie: None,
        pushed: false,
        settings: movie_decision_settings(pool).await?,
        now: Utc::now(),
    };
    let shared = crate::movie_search::movie_release_search::MovieShared::load(pool).await?;
    let mut grabbed_guids = std::mem::take(&mut processed.grabbed_guids);
    processed.grabbed += crate::movie_search::movie_version_search::process_versions(
        pool,
        &for_versions,
        &context,
        &shared,
        &mut grabbed_guids,
        ReleaseSource::Rss,
        None,
    )
    .await?;
    processed.grabbed_guids = grabbed_guids;
    Ok(MovieRssSynced { found, processed })
}

/// Radarr's `GetRss` for `GET /api/v3/release` without a movie: the feeds
/// judged as RSS, nothing grabbed or held, no mark moved (D192).
///
/// # Errors
/// The database's.
pub async fn movie_rss_releases(pool: &PgPool) -> Result<Vec<MovieDecision>, sqlx::Error> {
    let releases = fetch_movie_first_pages(pool).await?;
    let (decisions, _) = rss_decisions(pool, releases).await?;
    Ok(decisions)
}

/// The first page of every RSS-enabled movie indexer's feed, at once, for
/// a look at the feeds: no paging back to a mark (D192), as music's
/// `fetch_music_feeds`. One failing is logged and skipped.
async fn fetch_movie_first_pages(
    pool: &PgPool,
) -> Result<Vec<(MovieSource, ReleaseInfo)>, sqlx::Error> {
    let mut tasks = JoinSet::new();
    for row in rss_indexers(pool).await? {
        let pool = pool.clone();
        tasks.spawn(async move {
            let definition = &row.definition;
            let source = movie_source(&row);
            let indexer = match client_cache::movie_indexer(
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
            let outcome = indexer.fetch_recent_movies().await;
            crate::search::indexer_health::record(&pool, row.id, &definition.name, &outcome).await;
            match outcome {
                Ok(releases) => releases
                    .into_iter()
                    .map(|release| (source.clone(), release))
                    .collect(),
                Err(error) => {
                    tracing::warn!(indexer = %definition.name, %error, "RSS feed failed");
                    Vec::new()
                }
            }
        });
    }
    let mut releases = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(found) => releases.extend(found),
            Err(error) => tracing::error!(%error, "RSS task failed"),
        }
    }
    Ok(releases)
}

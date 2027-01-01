//! RSS sync for movies (Radarr's `RssSyncService` and
//! `FetchAndParseRssService`; D140): every RSS-enabled movie indexer's
//! feed and the movies' pending releases, judged and grabbed or held;
//! the pending releases alone for `ProcessPendingReleases` (D192).

use std::collections::HashMap;

use chrono::Utc;
use denkeeper_db::indexers;
use denkeeper_db::movies;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::ReleaseInfo;
use denkeeper_profiles::Library;

use crate::movie_search::movie_decision::{MovieContext, MovieDecision, MovieSource};
use crate::movie_search::movie_process::{MovieProcessed, process_movie_decisions};
use crate::movie_search::movie_release_search::{
    decide_movie_releases, movie_decision_settings, movie_source, movie_source_of,
};
use crate::search::grab::ReleaseSource;
use crate::search::pending::held_sources;
use crate::search::release_specs::Mode;
use crate::search::rss_sync::{FeedWording, fetch_first_pages, fetch_library_feeds, keep_marks};

/// Radarr's `GetPending`: the movies' held releases with their indexer as
/// a source; those of indexers gone or backing off are left out
/// (`FilterBlockedIndexers`), a pushed one of no indexer is kept.
async fn pending_sources(pool: &PgPool) -> Result<Vec<(MovieSource, ReleaseInfo)>, sqlx::Error> {
    let available = crate::search::indexer_health::available(
        pool,
        indexers::indexers(pool, Library::Movies).await?,
    )
    .await;
    let held = movies::movie_pending_releases(pool).await?;
    Ok(held_sources(
        held.iter()
            .map(|pending| (pending.indexer_id, &pending.release)),
        &available,
        |name| MovieSource {
            name: name.to_owned(),
            ..MovieSource::default()
        },
        movie_source,
    ))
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
    // Radarr's `FetchAndParseRssService.Fetch`.
    let feeds =
        fetch_library_feeds(pool, Library::Movies, movie_source_of, FeedWording::Rss).await?;
    // The held releases locked once the feeds are in (D264).
    let judging = crate::search::rss_sync::pending_lock().lock().await;
    let mut releases = feeds.releases;
    releases.extend(pending_sources(pool).await?);
    let synced = judge_and_process(pool, releases).await?;
    drop(judging);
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
    let releases =
        fetch_first_pages(pool, Library::Movies, movie_source_of, FeedWording::Rss).await?;
    let (decisions, _) = rss_decisions(pool, releases).await?;
    Ok(decisions)
}

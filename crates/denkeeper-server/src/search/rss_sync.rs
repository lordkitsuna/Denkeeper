//! `RssSync` (upstream's `RssSyncService` and `FetchAndParseRssService`):
//! every RSS-enabled indexer's feed and the pending releases, judged and
//! grabbed or held (D25, D38); the shows', the movies' (D140), then the
//! music's (D177).

use std::collections::{HashMap, HashSet};

use denkeeper_db::commands::{CommandError, HandlerResult};
use denkeeper_db::downloads;
use denkeeper_db::indexers;
use denkeeper_db::library;
use denkeeper_db::sqlx::PgPool;
use denkeeper_indexers::ReleaseInfo;
use tokio::task::JoinSet;

use crate::client_cache;
use crate::search::grab::ReleaseSource;
use crate::search::process::process_decisions;
use crate::search::release_search::{DecisionContext, Source, decide, release_series};
use crate::search::release_specs::Mode;
use crate::search::series_judge::SeriesJudge;

/// Fetches every feed, judges each release against its series and grabs
/// the approved ones, best first.
pub async fn rss_sync(pool: &PgPool) -> HandlerResult {
    let database =
        |error: denkeeper_db::sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let mut releases = fetch_feeds(pool).await.map_err(database)?;
    // Upstream: the held releases are judged again with the feeds (D38).
    let available = crate::search::indexer_health::available(
        pool,
        indexers::indexers(pool, denkeeper_profiles::Library::Series)
            .await
            .map_err(database)?,
    )
    .await;
    releases.extend(
        crate::search::pending::pending_sources(pool, &available)
            .await
            .map_err(database)?,
    );
    let identities = library::series_identities(pool).await.map_err(database)?;
    let queue = downloads::queue_downloads(pool).await.map_err(database)?;
    let series_ids: HashSet<i32> = releases
        .iter()
        .filter_map(|(_, release)| release_series(&identities, release))
        .collect();
    let mut loaded = Vec::new();
    for &series_id in &series_ids {
        if let Some(judge) = SeriesJudge::load(pool, series_id, &queue)
            .await
            .map_err(database)?
        {
            loaded.push(judge);
        }
    }
    let judges: HashMap<i32, &SeriesJudge> =
        loaded.iter().map(|judge| (judge.info.id, judge)).collect();
    let context = DecisionContext {
        identities: &identities,
        target: None,
        judges: &judges,
        search: None,
        mode: Mode::Rss,
        now: chrono::Utc::now(),
        indexer_settings: denkeeper_db::client_settings::indexer_settings(pool)
            .await
            .map_err(database)?,
    };
    let mut found = releases.len();
    let decisions = releases
        .iter()
        .map(|(source, release)| decide(&context, source.clone(), release.clone()))
        .collect();
    let mut processed = process_decisions(
        pool,
        decisions,
        &judges,
        ReleaseSource::Rss,
        &HashSet::new(),
        None,
    )
    .await
    .map_err(database)?;
    // The same releases for the series' monitored versions (D186).
    let mut grabbed_guids = std::mem::take(&mut processed.grabbed_guids);
    processed.grabbed += crate::search::series_version_search::rss_versions(
        pool,
        &releases,
        &series_ids,
        &identities,
        &queue,
        &mut grabbed_guids,
    )
    .await
    .map_err(database)?;
    tracing::info!(
        found,
        grabbed = processed.grabbed,
        pending = processed.pending,
        "RSS sync finished"
    );
    // One task syncs every library; the message counts them together.
    let movies = crate::movie_search::movie_rss_sync::movie_rss_sync(pool)
        .await
        .map_err(database)?;
    let music = crate::music_search::music_rss_sync::music_rss_sync(pool)
        .await
        .map_err(database)?;
    found += movies.found + music.found;
    let grabbed = processed.grabbed + movies.processed.grabbed + music.processed.grabbed;
    let pending = processed.pending + movies.processed.pending + music.processed.pending;
    Ok(Some(if pending > 0 {
        format!(
            "RSS Sync Completed. Reports found: {found}, Reports grabbed: {grabbed}, Reports pending: {pending}"
        )
    } else {
        format!("RSS Sync Completed. Reports found: {found}, Reports grabbed: {grabbed}")
    }))
}

/// Every RSS-enabled indexer at once; one failing is logged and skipped.
async fn fetch_feeds(
    pool: &PgPool,
) -> Result<Vec<(Source, ReleaseInfo)>, denkeeper_db::sqlx::Error> {
    let mut tasks = JoinSet::new();
    let enabled = indexers::indexers(pool, denkeeper_profiles::Library::Series)
        .await?
        .into_iter()
        .filter(|row| row.definition.enable_rss)
        .collect();
    for row in crate::search::indexer_health::available(pool, enabled).await {
        let pool = pool.clone();
        let source = Source::of(&row);
        tasks.spawn(async move {
            let definition = row.definition;
            let indexer = match client_cache::indexer(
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
            let source = Source {
                minimum_seeders: (indexer.flavor() == denkeeper_indexers::Flavor::Torznab)
                    .then(|| indexer.settings().minimum_seeders),
                ..source
            };
            let outcome = indexer.fetch_recent().await;
            crate::search::indexer_health::record(&pool, source.id, &definition.name, &outcome)
                .await;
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

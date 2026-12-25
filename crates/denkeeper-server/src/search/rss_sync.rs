//! `RssSync` (upstream's `RssSyncService` and `FetchAndParseRssService`):
//! every RSS-enabled indexer's feed and the pending releases, judged and
//! grabbed or held (D25, D38); the shows', the movies' (D140), then the
//! music's (D177). Each feed is paged back to the last sync's newest
//! release (D192). `ProcessPendingReleases` judges the held releases
//! alone, on its own schedule, whatever the RSS interval (D192).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use denkeeper_db::commands::{CommandError, HandlerResult};
use denkeeper_db::downloads;
use denkeeper_db::indexers::{self, RssSyncRelease};
use denkeeper_db::library;
use denkeeper_db::sqlx::PgPool;
use denkeeper_indexers::{Indexer, IndexerError, ReleaseInfo, RssMark};
use denkeeper_profiles::Library;
use tokio::sync::Mutex;
use tokio::task::JoinSet;

use crate::client_cache;
use crate::search::grab::ReleaseSource;
use crate::search::process::{Processed, process_decisions};
use crate::search::release_search::{
    DecisionContext, DecisionOrder, Source, decide, release_series,
};
use crate::search::release_specs::Mode;
use crate::search::series_judge::SeriesJudge;

/// Held by an RSS sync and by `ProcessPendingReleases`, so the held
/// releases aren't judged (and grabbed) by both at once.
fn pending_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// An indexer copy's next mark (D192), kept once the releases it was
/// taken from are processed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RssMarkUpdate {
    indexer_id: i32,
    release: RssSyncRelease,
}

/// Every RSS-enabled indexer's feed of one library: the releases with
/// their source, and the marks to keep after them.
#[derive(Debug)]
pub struct Feeds<S> {
    pub releases: Vec<(S, ReleaseInfo)>,
    pub marks: Vec<RssMarkUpdate>,
}

impl<S: Clone> Feeds<S> {
    /// Adds one indexer's feed: its releases from `source`.
    pub fn add(&mut self, source: &S, feed: RssFeed) {
        self.releases.extend(
            feed.releases
                .into_iter()
                .map(|release| (source.clone(), release)),
        );
        self.marks.extend(feed.mark);
    }
}

/// One indexer copy's RSS feed.
#[derive(Debug, Default)]
pub struct RssFeed {
    pub releases: Vec<ReleaseInfo>,
    /// The newest release, when there was one.
    pub mark: Option<RssMarkUpdate>,
}

/// Upstream's `FetchReleases(isRecent)` for one indexer copy (D192): its
/// `library` feed paged back to the last sync's newest release (one page
/// before the first sync), the outcome recorded for back-off, and a gap
/// logged when the feed ended before the mark. The caller keeps the new
/// mark with [`keep_marks`] once the releases are processed, so releases
/// a failed run never judged are fetched again.
///
/// # Errors
/// The indexer's, after it is recorded.
pub async fn fetch_rss_feed(
    pool: &PgPool,
    indexer: &Indexer,
    library: Library,
    indexer_id: i32,
    name: &str,
) -> Result<RssFeed, IndexerError> {
    let mark = match indexers::last_rss_release(pool, indexer_id).await {
        Ok(mark) => mark.map(|mark| RssMark {
            publish_date: mark.publish_date,
            guid: mark.guid,
        }),
        Err(error) => {
            tracing::warn!(indexer = %name, %error, "RSS mark unreadable; one page fetched");
            None
        }
    };
    let outcome = indexer.fetch_rss(library, mark.as_ref()).await;
    crate::search::indexer_health::record(pool, indexer_id, name, &outcome).await;
    let found = outcome?;
    if !found.covered
        && let Some(mark) = &mark
        && let Some(oldest) = found
            .releases
            .iter()
            .map(|release| release.publish_date)
            .min()
    {
        tracing::warn!(
            indexer = %name,
            from = %mark.publish_date,
            to = %oldest,
            "RSS sync didn't cover the period between the last sync and the oldest release; a search may be required"
        );
    }
    Ok(RssFeed {
        releases: found.releases,
        mark: found.newest.map(|newest| RssMarkUpdate {
            indexer_id,
            release: RssSyncRelease {
                publish_date: newest.publish_date,
                guid: newest.guid,
            },
        }),
    })
}

/// Keeps the feeds' new marks; a mark not kept is logged (the next sync
/// then pages further back).
pub async fn keep_marks(pool: &PgPool, marks: &[RssMarkUpdate]) {
    for mark in marks {
        if let Err(error) = indexers::record_rss_release(pool, mark.indexer_id, &mark.release).await
        {
            tracing::warn!(indexer_id = mark.indexer_id, %error, "RSS mark not kept");
        }
    }
}

fn database(error: denkeeper_db::sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

/// Fetches every feed, judges each release against its series and grabs
/// the approved ones, best first.
pub async fn rss_sync(pool: &PgPool) -> HandlerResult {
    let _judging = pending_lock().lock().await;
    let feeds = fetch_feeds(pool).await.map_err(database)?;
    let mut releases = feeds.releases;
    // Upstream: the held releases are judged again with the feeds (D38).
    releases.extend(series_pending(pool).await.map_err(database)?);
    let (mut found, processed) = judge_and_process(pool, releases).await.map_err(database)?;
    keep_marks(pool, &feeds.marks).await;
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

/// `ProcessPendingReleases` (D192): every library's held releases judged
/// again as at an RSS sync, without fetching any feed, so a delay ends
/// when it is due rather than at the next RSS sync (which may be a day
/// away). Waits for an RSS sync judging them; what that sync grabbed or
/// dropped is then gone.
pub async fn process_pending_releases(pool: &PgPool) -> HandlerResult {
    let _judging = pending_lock().lock().await;
    let releases = series_pending(pool).await.map_err(database)?;
    let (mut found, processed) = judge_and_process(pool, releases).await.map_err(database)?;
    let movies = crate::movie_search::movie_rss_sync::process_movie_pending(pool)
        .await
        .map_err(database)?;
    let music = crate::music_search::music_rss_sync::process_music_pending(pool)
        .await
        .map_err(database)?;
    found += movies.found + music.found;
    let grabbed = processed.grabbed + movies.processed.grabbed + music.processed.grabbed;
    let pending = processed.pending + movies.processed.pending + music.processed.pending;
    if found > 0 {
        tracing::info!(found, grabbed, pending, "pending releases processed");
    }
    Ok(Some(format!(
        "Pending releases: {found}, grabbed: {grabbed}, still pending: {pending}"
    )))
}

/// The shows' held releases from indexers not backing off.
async fn series_pending(
    pool: &PgPool,
) -> Result<Vec<(Source, ReleaseInfo)>, denkeeper_db::sqlx::Error> {
    let available = crate::search::indexer_health::available(
        pool,
        indexers::indexers(pool, Library::Series).await?,
    )
    .await;
    crate::search::pending::pending_sources(pool, &available).await
}

/// Judges `releases` as RSS against their series and processes the
/// decisions (grabbed, held, or held ones now rejected dropped), the
/// series' monitored versions too (D186). Returns how many were judged.
async fn judge_and_process(
    pool: &PgPool,
    releases: Vec<(Source, ReleaseInfo)>,
) -> Result<(usize, Processed), denkeeper_db::sqlx::Error> {
    let found = releases.len();
    if releases.is_empty() {
        return Ok((0, Processed::default()));
    }
    let identities = library::series_identities(pool).await?;
    let queue = downloads::queue_downloads(pool).await?;
    let series_ids: HashSet<i32> = releases
        .iter()
        .filter_map(|(_, release)| release_series(&identities, release))
        .collect();
    let mut loaded = Vec::new();
    for &series_id in &series_ids {
        if let Some(judge) = SeriesJudge::load(pool, series_id, &queue).await? {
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
        indexer_settings: denkeeper_db::client_settings::indexer_settings(pool).await?,
    };
    let decisions = releases
        .iter()
        .map(|(source, release)| decide(&context, source.clone(), release.clone()))
        .collect();
    let mut processed = process_decisions(
        pool,
        decisions,
        &judges,
        ReleaseSource::Rss,
        DecisionOrder::Upstream,
        &HashSet::new(),
        None,
    )
    .await?;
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
    .await?;
    Ok((found, processed))
}

/// Every RSS-enabled indexer at once; one failing is logged and skipped.
async fn fetch_feeds(pool: &PgPool) -> Result<Feeds<Source>, denkeeper_db::sqlx::Error> {
    let mut tasks = JoinSet::new();
    let enabled = indexers::indexers(pool, Library::Series)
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
                    return (source, RssFeed::default());
                }
            };
            let source = Source {
                minimum_seeders: (indexer.flavor() == denkeeper_indexers::Flavor::Torznab)
                    .then(|| indexer.settings().minimum_seeders),
                ..source
            };
            match fetch_rss_feed(
                &pool,
                &indexer,
                Library::Series,
                source.id,
                &definition.name,
            )
            .await
            {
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

//! `RssSync` (upstream's `RssSyncService` and `FetchAndParseRssService`):
//! every RSS-enabled indexer's feed and the pending releases, judged and
//! grabbed or held (D25, D38); the shows', the movies' (D140), then the
//! music's (D177). Each feed is paged back to the last sync's newest
//! release (D192). `ProcessPendingReleases` judges the held releases
//! alone, on its own schedule, whatever the RSS interval (D192).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use denkeeper_db::commands::{CommandError, HandlerResult};
use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::indexers::{self, IndexerRow, RssSyncRelease};
use denkeeper_db::library;
use denkeeper_db::sqlx::PgPool;
use denkeeper_indexers::{Indexer, IndexerError, ReleaseInfo, RssMark};
use denkeeper_matching::library::SeriesIdentity;
use denkeeper_profiles::Library;
use tokio::sync::Mutex;
use tokio::task::JoinSet;

use crate::search::grab::ReleaseSource;
use crate::search::indexer_dispatch::library_indexer;
use crate::search::process::{Processed, process_decisions};
use crate::search::release_search::{
    DecisionContext, DecisionOrder, ReleaseDecision, Source, decide, prioritize, release_series,
};
use crate::search::release_specs::Mode;
use crate::search::series_judge::SeriesJudge;

/// Held by an RSS sync, by `ProcessPendingReleases` and by a queue's grab
/// of a held release, so the held releases aren't judged (and grabbed) by
/// two at once.
pub(crate) fn pending_lock() -> &'static Mutex<()> {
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
    let feeds = fetch_library_feeds(pool, Library::Series, Source::of_indexer, FeedWording::Rss)
        .await
        .map_err(database)?;
    // The held releases locked only once the feeds are in (D264): the
    // fetch may take minutes, and a grab from the queue waits on it.
    let judging = pending_lock().lock().await;
    let mut releases = feeds.releases;
    // Upstream: the held releases are judged again with the feeds (D38).
    releases.extend(series_pending(pool).await.map_err(database)?);
    let (mut found, processed) = judge_and_process(pool, releases).await.map_err(database)?;
    drop(judging);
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
    let judging = Arc::new(RssJudging::load(pool, &releases).await?);
    let decisions = judging.decide(pool, &releases).await?;
    let judges = judging.judges();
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
        &judging.series_ids,
        &judging.identities,
        &judging.queue,
        &mut grabbed_guids,
    )
    .await?;
    Ok((found, processed))
}

/// Upstream's `GetRss` for `GET /api/v5/release` without an episode or a
/// season: the first page of each feed judged as RSS, best first,
/// nothing grabbed or held, no mark moved (D192).
///
/// # Errors
/// The database's.
pub async fn rss_releases(
    pool: &PgPool,
) -> Result<Vec<ReleaseDecision>, denkeeper_db::sqlx::Error> {
    let releases =
        fetch_first_pages(pool, Library::Series, Source::of_indexer, FeedWording::Rss).await?;
    if releases.is_empty() {
        return Ok(Vec::new());
    }
    let judging = Arc::new(RssJudging::load(pool, &releases).await?);
    let mut decisions = judging.decide(pool, &releases).await?;
    prioritize(&mut decisions, DecisionOrder::Upstream);
    Ok(decisions)
}

/// What judging releases as RSS reads: the library's series, the queue,
/// and a judge for each series the releases name.
struct RssJudging {
    identities: Vec<SeriesIdentity>,
    queue: Vec<TrackedDownload>,
    series_ids: HashSet<i32>,
    loaded: Vec<SeriesJudge>,
}

impl RssJudging {
    async fn load(
        pool: &PgPool,
        releases: &[(Source, ReleaseInfo)],
    ) -> Result<Self, denkeeper_db::sqlx::Error> {
        let identities = library::series_identities(pool).await?;
        let queue = downloads::queue_downloads(pool).await?;
        // Parsing and matching every release is the costly part: off the
        // runtime (D267).
        let (identities, series_ids) = {
            let feed: Vec<ReleaseInfo> = releases
                .iter()
                .map(|(_, release)| release.clone())
                .collect();
            crate::blocking::run("RSS releases matched to series", move || {
                let series_ids: HashSet<i32> = feed
                    .iter()
                    .filter_map(|release| release_series(&identities, release))
                    .collect();
                (identities, series_ids)
            })
            .await
            .ok_or_else(|| {
                denkeeper_db::sqlx::Error::Protocol("RSS releases not matched".to_owned())
            })?
        };
        let shared = crate::search::series_judge::SharedSettings::load(pool).await?;
        let mut loaded = Vec::new();
        for &series_id in &series_ids {
            if let Some(judge) =
                SeriesJudge::load_shared(pool, series_id, &queue, None, &shared).await?
            {
                loaded.push(judge);
            }
        }
        Ok(Self {
            identities,
            queue,
            series_ids,
            loaded,
        })
    }

    fn judges(&self) -> HashMap<i32, &SeriesJudge> {
        self.loaded
            .iter()
            .map(|judge| (judge.info.id, judge))
            .collect()
    }

    /// Upstream's `GetRssDecision`: each release decided in [`Mode::Rss`],
    /// in their order, on the blocking pool (parsing, matching and the
    /// custom formats of thousands of releases; D267).
    async fn decide(
        self: &Arc<Self>,
        pool: &PgPool,
        releases: &[(Source, ReleaseInfo)],
    ) -> Result<Vec<ReleaseDecision>, denkeeper_db::sqlx::Error> {
        let indexer_settings = denkeeper_db::client_settings::indexer_settings(pool).await?;
        let judging = Arc::clone(self);
        let releases = releases.to_vec();
        crate::blocking::run("RSS releases decided", move || {
            let judges = judging.judges();
            let context = DecisionContext {
                identities: &judging.identities,
                target: None,
                judges: &judges,
                search: None,
                mode: Mode::Rss,
                pushed: false,
                now: chrono::Utc::now(),
                indexer_settings,
            };
            releases
                .into_iter()
                .map(|(source, release)| decide(&context, source, release))
                .collect()
        })
        .await
        .ok_or_else(|| denkeeper_db::sqlx::Error::Protocol("RSS releases not decided".to_owned()))
    }
}

/// How a library's feed fetches word their failures in the log: the
/// shows' and the movies' as RSS feeds, the music's as indexer feeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedWording {
    Rss,
    IndexerFeed,
}

impl FeedWording {
    fn failed(self) -> &'static str {
        match self {
            Self::Rss => "RSS feed failed",
            Self::IndexerFeed => "indexer feed failed",
        }
    }

    fn task_failed(self) -> &'static str {
        match self {
            Self::Rss => "RSS task failed",
            Self::IndexerFeed => "indexer feed task failed",
        }
    }
}

/// `library`'s RSS-enabled indexers not backing off.
async fn rss_indexers(
    pool: &PgPool,
    library: Library,
) -> Result<Vec<IndexerRow>, denkeeper_db::sqlx::Error> {
    let enabled = indexers::indexers(pool, library)
        .await?
        .into_iter()
        .filter(|row| row.definition.enable_rss)
        .collect();
    Ok(crate::search::indexer_health::available(pool, enabled).await)
}

/// Upstream's `FetchAndParseRssService.Fetch` for a sync: every
/// RSS-enabled indexer of `library` at once, each feed paged back to its
/// last sync's mark with [`fetch_rss_feed`] (D192); one that can't be
/// built or fails is logged and skipped. `source_of` makes the releases'
/// source from the row and its built indexer. The marks are the caller's
/// to keep, with [`keep_marks`].
///
/// # Errors
/// The database's.
pub async fn fetch_library_feeds<S>(
    pool: &PgPool,
    library: Library,
    source_of: fn(&IndexerRow, &Indexer) -> S,
    wording: FeedWording,
) -> Result<Feeds<S>, denkeeper_db::sqlx::Error>
where
    S: Clone + Send + 'static,
{
    let mut tasks = JoinSet::new();
    for row in rss_indexers(pool, library).await? {
        let pool = pool.clone();
        tasks.spawn(async move {
            let name = &row.definition.name;
            let indexer = match library_indexer(library, &row) {
                Ok(indexer) => indexer,
                Err(error) => {
                    tracing::warn!(indexer = %name, %error, "indexer can't be built");
                    return None;
                }
            };
            let source = source_of(&row, &indexer);
            match fetch_rss_feed(&pool, &indexer, library, row.id, name).await {
                Ok(feed) => Some((source, feed)),
                Err(error) => {
                    tracing::warn!(indexer = %name, %error, "{}", wording.failed());
                    None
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
            Ok(Some((source, feed))) => feeds.add(&source, feed),
            Ok(None) => {}
            Err(error) => tracing::error!(%error, "{}", wording.task_failed()),
        }
    }
    Ok(feeds)
}

/// The first page of every RSS-enabled indexer of `library`'s feed, at
/// once, for a look at the feeds: no paging back to a mark, no mark to
/// keep (D192). One that can't be built or fails is logged and skipped;
/// `source_of` makes the releases' source from the row and its built
/// indexer.
///
/// # Errors
/// The database's.
pub async fn fetch_first_pages<S>(
    pool: &PgPool,
    library: Library,
    source_of: fn(&IndexerRow, &Indexer) -> S,
    wording: FeedWording,
) -> Result<Vec<(S, ReleaseInfo)>, denkeeper_db::sqlx::Error>
where
    S: Clone + Send + 'static,
{
    let mut tasks = JoinSet::new();
    for row in rss_indexers(pool, library).await? {
        let pool = pool.clone();
        tasks.spawn(async move {
            let name = &row.definition.name;
            let indexer = match library_indexer(library, &row) {
                Ok(indexer) => indexer,
                Err(error) => {
                    tracing::warn!(indexer = %name, %error, "indexer can't be built");
                    return Vec::new();
                }
            };
            let source = source_of(&row, &indexer);
            let outcome = indexer
                .fetch_rss(library, None)
                .await
                .map(|recent| recent.releases);
            crate::search::indexer_health::record(&pool, row.id, name, &outcome).await;
            match outcome {
                Ok(releases) => releases
                    .into_iter()
                    .map(|release| (source.clone(), release))
                    .collect(),
                Err(error) => {
                    tracing::warn!(indexer = %name, %error, "{}", wording.failed());
                    Vec::new()
                }
            }
        });
    }
    let mut releases = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(found) => releases.extend(found),
            Err(error) => tracing::error!(%error, "{}", wording.task_failed()),
        }
    }
    Ok(releases)
}

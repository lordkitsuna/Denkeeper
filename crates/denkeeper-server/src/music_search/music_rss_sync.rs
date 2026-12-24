//! RSS sync for music (Lidarr's `RssSyncService`, `FetchAndParseRssService`
//! and `PendingReleaseService.GetPending`; D177): every RSS-enabled music
//! indexer's feed (paged back to its last sync's mark, D192) and the held
//! releases, judged as RSS and grabbed or held; the held releases alone
//! for `ProcessPendingReleases` (D192). Ported from Lidarr (GPLv3,
//! Copyright Team Lidarr).

use chrono::Utc;
use denkeeper_db::indexers::{self, IndexerRow};
use denkeeper_db::music;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::ReleaseInfo;
use denkeeper_profiles::Library;
use tokio::task::JoinSet;

use crate::client_cache;
use crate::music_search::music_decision::{MusicContext, MusicDecision, MusicSource};
use crate::music_search::music_process::{MusicProcessed, process_music_decisions};
use crate::music_search::music_release_search::{
    decide_music_releases, music_decision_settings, music_source,
};
use crate::search::grab::ReleaseSource;
use crate::search::pending::release_from_json;
use crate::search::release_specs::Mode;
use crate::search::rss_sync::{Feeds, RssFeed, fetch_rss_feed, keep_marks};

/// Lidarr's `FetchAndParseRssService.Fetch` for the sync: every
/// RSS-enabled music indexer not backing off, at once, each feed paged
/// back to its mark (D192); one failing is logged and skipped. The marks
/// are the caller's to keep.
async fn fetch_music_rss(pool: &PgPool) -> Result<Feeds<MusicSource>, sqlx::Error> {
    let rows: Vec<IndexerRow> = indexers::indexers(pool, Library::Music)
        .await?
        .into_iter()
        .filter(|row| row.definition.enable_rss)
        .collect();
    let rows = crate::search::indexer_health::available(pool, rows).await;
    let mut tasks = JoinSet::new();
    for row in rows {
        let pool = pool.clone();
        tasks.spawn(async move {
            let definition = &row.definition;
            let source = music_source(&row);
            let indexer = match client_cache::music_indexer(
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
            match fetch_rss_feed(&pool, &indexer, Library::Music, row.id, &definition.name).await {
                Ok(feed) => (source, feed),
                Err(error) => {
                    tracing::warn!(indexer = %definition.name, %error, "indexer feed failed");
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
            Err(error) => tracing::error!(%error, "indexer feed task failed"),
        }
    }
    Ok(feeds)
}

/// Lidarr's `GetPending`: the held releases with their indexer as a
/// source; those of indexers gone or backing off are left out
/// (`FilterBlockedIndexers`), a pushed one of no indexer is kept.
async fn pending_sources(pool: &PgPool) -> Result<Vec<(MusicSource, ReleaseInfo)>, sqlx::Error> {
    let available = crate::search::indexer_health::available(
        pool,
        indexers::indexers(pool, Library::Music).await?,
    )
    .await;
    let mut found = Vec::new();
    for pending in music::music_pending_releases(pool).await? {
        let Some(release) = release_from_json(&pending.release) else {
            continue;
        };
        let source = match pending.indexer_id {
            None => MusicSource {
                name: pending.release["indexer"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                ..MusicSource::default()
            },
            Some(id) => match available.iter().find(|row| row.id == id) {
                Some(row) => music_source(row),
                None => continue,
            },
        };
        found.push((source, release));
    }
    Ok(found)
}

/// Judges releases as RSS (Lidarr's `GetRssDecision`).
async fn rss_decisions(
    pool: &PgPool,
    releases: Vec<(MusicSource, ReleaseInfo)>,
) -> Result<Vec<MusicDecision>, sqlx::Error> {
    let context = MusicContext {
        mode: Mode::Rss,
        searched: None,
        settings: music_decision_settings(pool).await?,
        now: Utc::now(),
    };
    decide_music_releases(pool, releases, &context, None).await
}

/// What a music RSS sync did.
#[derive(Debug, Default)]
pub struct MusicRssSynced {
    /// Feed and pending releases judged.
    pub found: usize,
    pub processed: MusicProcessed,
}

/// Lidarr's `RssSyncService.Sync`: the feeds and the held releases judged
/// as RSS and processed (grabbed, held, or held ones now rejected
/// dropped).
///
/// # Errors
/// The database's.
pub async fn music_rss_sync(pool: &PgPool) -> Result<MusicRssSynced, sqlx::Error> {
    let feeds = fetch_music_rss(pool).await?;
    let mut releases = feeds.releases;
    releases.extend(pending_sources(pool).await?);
    let found = releases.len();
    let decisions = rss_decisions(pool, releases).await?;
    let processed = process_music_decisions(pool, decisions, ReleaseSource::Rss, None).await?;
    keep_marks(pool, &feeds.marks).await;
    tracing::info!(
        found,
        grabbed = processed.grabbed,
        pending = processed.pending,
        "music RSS sync finished"
    );
    Ok(MusicRssSynced { found, processed })
}

/// The music's part of `ProcessPendingReleases` (D192): the held releases
/// judged as RSS and processed, no feed fetched.
///
/// # Errors
/// The database's.
pub async fn process_music_pending(pool: &PgPool) -> Result<MusicRssSynced, sqlx::Error> {
    let releases = pending_sources(pool).await?;
    let found = releases.len();
    if found == 0 {
        return Ok(MusicRssSynced::default());
    }
    let decisions = rss_decisions(pool, releases).await?;
    let processed = process_music_decisions(pool, decisions, ReleaseSource::Rss, None).await?;
    Ok(MusicRssSynced { found, processed })
}

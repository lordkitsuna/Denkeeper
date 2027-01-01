//! RSS sync for music (Lidarr's `RssSyncService`, `FetchAndParseRssService`
//! and `PendingReleaseService.GetPending`; D177): every RSS-enabled music
//! indexer's feed (paged back to its last sync's mark, D192) and the held
//! releases, judged as RSS and grabbed or held; the held releases alone
//! for `ProcessPendingReleases` (D192). Ported from Lidarr (GPLv3,
//! Copyright Team Lidarr).

use chrono::Utc;
use denkeeper_db::indexers;
use denkeeper_db::music;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::ReleaseInfo;
use denkeeper_profiles::Library;

use crate::music_search::music_decision::{MusicContext, MusicDecision, MusicSource};
use crate::music_search::music_process::{MusicProcessed, process_music_decisions};
use crate::music_search::music_release_search::{
    decide_music_releases, music_decision_settings, music_source, music_source_of,
};
use crate::search::grab::ReleaseSource;
use crate::search::pending::held_sources;
use crate::search::release_specs::Mode;
use crate::search::rss_sync::{FeedWording, fetch_library_feeds, keep_marks};

/// Lidarr's `GetPending`: the held releases with their indexer as a
/// source; those of indexers gone or backing off are left out
/// (`FilterBlockedIndexers`), a pushed one of no indexer is kept.
async fn pending_sources(pool: &PgPool) -> Result<Vec<(MusicSource, ReleaseInfo)>, sqlx::Error> {
    let available = crate::search::indexer_health::available(
        pool,
        indexers::indexers(pool, Library::Music).await?,
    )
    .await;
    let held = music::music_pending_releases(pool).await?;
    Ok(held_sources(
        held.iter()
            .map(|pending| (pending.indexer_id, &pending.release)),
        &available,
        |name| MusicSource {
            name: name.to_owned(),
            ..MusicSource::default()
        },
        music_source,
    ))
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
    // Lidarr's `FetchAndParseRssService.Fetch` for the sync.
    let feeds = fetch_library_feeds(
        pool,
        Library::Music,
        music_source_of,
        FeedWording::IndexerFeed,
    )
    .await?;
    // The held releases locked once the feeds are in (D264).
    let judging = crate::search::rss_sync::pending_lock().lock().await;
    let mut releases = feeds.releases;
    releases.extend(pending_sources(pool).await?);
    let found = releases.len();
    let decisions = rss_decisions(pool, releases).await?;
    let processed = process_music_decisions(pool, decisions, ReleaseSource::Rss, None).await?;
    drop(judging);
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

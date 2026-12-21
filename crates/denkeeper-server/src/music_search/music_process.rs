//! Lidarr's `ProcessDownloadDecisions` for music (D177): grab the
//! approved releases, best first, none for an album already grabbed in
//! the run. The music has no pending releases yet: the ones a delay
//! holds back and those no client took are counted and logged, not kept.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use chrono::{NaiveDate, Utc};
use denkeeper_db::music;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::DownloadProtocol;

use crate::music_search::music_decision::{MusicDecision, prioritize_music};
use crate::music_search::music_grab::{MusicGrabRequest, grab_music, is_recent_album};
use crate::search::grab::{GrabError, ReleaseSource};

/// What a run did.
#[derive(Debug, Default)]
pub struct MusicProcessed {
    /// Albums grabbed.
    pub grabbed_albums: HashSet<i32>,
    pub grabbed: usize,
    /// Approved but not grabbed: a client failed or the release was gone.
    pub failed: usize,
    /// Held back by a delay, or no client took them (Lidarr's pending
    /// releases; not kept yet).
    pub pending: usize,
}

/// An artist's tags and its albums' release dates, for a grab.
struct GrabArtist {
    tags: Vec<i32>,
    release_dates: HashMap<i32, Option<NaiveDate>>,
}

/// Lidarr's `ProcessDecisions`: the approved and temporarily rejected
/// decisions with albums, in Lidarr's order; a release whose albums
/// were grabbed (or held) in this run is skipped. Once a protocol's
/// client failed, the rest of that protocol's are held.
///
/// # Errors
/// A database error while recording a grab.
pub async fn process_music_decisions(
    pool: &PgPool,
    decisions: Vec<MusicDecision>,
    source: ReleaseSource,
) -> Result<MusicProcessed, sqlx::Error> {
    let today = Utc::now();
    let mut qualified: Vec<MusicDecision> = decisions
        .into_iter()
        .filter(|decision| {
            (decision.approved() || decision.temporarily_rejected())
                && decision.artist_id.is_some()
                && !decision.album_ids.is_empty()
        })
        .collect();
    prioritize_music(&mut qualified, today);
    let mut processed = MusicProcessed::default();
    let mut held_albums: HashSet<i32> = HashSet::new();
    let mut failed_protocols: Vec<DownloadProtocol> = Vec::new();
    let mut artists: HashMap<i32, Option<GrabArtist>> = HashMap::new();
    for decision in qualified {
        let Some(artist_id) = decision.artist_id else {
            continue;
        };
        // Lidarr's `IsAlbumProcessed`.
        if decision
            .album_ids
            .iter()
            .any(|id| processed.grabbed_albums.contains(id))
        {
            continue;
        }
        if decision.temporarily_rejected() || failed_protocols.contains(&decision.release.protocol)
        {
            hold(&decision, &mut held_albums, &mut processed);
            continue;
        }
        if let Entry::Vacant(entry) = artists.entry(artist_id) {
            entry.insert(grab_artist(pool, artist_id).await?);
        }
        let Some(Some(artist)) = artists.get(&artist_id) else {
            continue;
        };
        let release_dates: Vec<Option<NaiveDate>> = decision
            .album_ids
            .iter()
            .filter_map(|id| artist.release_dates.get(id).copied())
            .collect();
        let title = decision.release.title.clone();
        let protocol = decision.release.protocol;
        let album_ids = decision.album_ids.clone();
        let request = MusicGrabRequest {
            album_ids: album_ids.clone(),
            decision: decision.clone(),
            artist_id,
            download_client_id: None,
            artist_tags: artist.tags.clone(),
            recent: is_recent_album(&release_dates, today.date_naive()),
            source,
        };
        match grab_music(pool, &request).await {
            Ok(_) => {
                processed.grabbed += 1;
                processed.grabbed_albums.extend(album_ids);
            }
            Err(GrabError::Release(message)) => {
                tracing::warn!(%title, %message, "failed to download release from indexer, no longer available");
                processed.failed += 1;
            }
            Err(GrabError::Client(message)) => {
                tracing::debug!(%title, %message, "no download client took the release");
                failed_protocols.push(protocol);
                processed.failed += 1;
                hold(&decision, &mut held_albums, &mut processed);
            }
            Err(GrabError::Database(error)) => return Err(error),
        }
    }
    Ok(processed)
}

/// Lidarr's `PreparePending`, without the pending store: counted, the
/// first for its albums logged.
fn hold(decision: &MusicDecision, held: &mut HashSet<i32>, processed: &mut MusicProcessed) {
    let fallback = decision.album_ids.iter().any(|id| held.contains(id));
    if !fallback {
        tracing::debug!(title = %decision.release.title, "release held back; pending releases aren't kept for music yet");
    }
    held.extend(decision.album_ids.iter().copied());
    processed.pending += 1;
}

async fn grab_artist(pool: &PgPool, artist_id: i32) -> Result<Option<GrabArtist>, sqlx::Error> {
    let Some(row) = music::artist_judge_row(pool, artist_id).await? else {
        return Ok(None);
    };
    let release_dates = music::artist_album_matches(pool, artist_id)
        .await?
        .into_iter()
        .map(|album| (album.identity.id, album.identity.release_date))
        .collect();
    Ok(Some(GrabArtist {
        tags: row.tags,
        release_dates,
    }))
}

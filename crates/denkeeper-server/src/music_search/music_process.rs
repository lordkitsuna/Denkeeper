//! Lidarr's `ProcessDownloadDecisions` and `PendingReleaseService` for
//! music (D177): grab the approved releases, best first, none for an
//! album already grabbed in the run; hold the ones a delay keeps back,
//! and those no client took, as the artist's pending releases.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use chrono::{NaiveDate, Utc};
use denkeeper_db::music::{self, MusicPendingRelease, NewMusicPendingRelease};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::DownloadProtocol;
use denkeeper_parser::music_quality_parser::MusicQualityModel;
use denkeeper_parser::music_title_parser::parse_album_title;
use denkeeper_profiles::Library;
use denkeeper_profiles::music_profiles::music_quality_model;
use denkeeper_profiles::quality_profile::QualityProfile;
use serde_json::Value;

use crate::music_search::music_decision::{
    MusicContext, MusicDecision, MusicSource, prioritize_music,
};
use crate::music_search::music_grab::{MusicGrabRequest, grab_music, is_recent_album};
use crate::music_search::music_release_search::{
    decide_music_releases, load_artist, music_decision_settings, music_profile, music_source,
};
use crate::search::grab::{GrabError, ReleaseSource};
use crate::search::pending::{GrabNowError, release_from_json, release_json};
use crate::search::release_specs::Mode;

/// What a run did.
#[derive(Debug, Default)]
pub struct MusicProcessed {
    /// Albums grabbed.
    pub grabbed_albums: HashSet<i32>,
    pub grabbed: usize,
    /// Approved but not grabbed: a client failed, or the release was gone
    /// or couldn't be fetched.
    pub failed: usize,
    /// Held as pending releases (delayed, or no client took them).
    pub pending: usize,
}

/// An artist's tags, profile and albums' release dates, for a grab.
struct GrabArtist {
    tags: Vec<i32>,
    profile: QualityProfile,
    release_dates: HashMap<i32, Option<NaiveDate>>,
}

/// Lidarr's `ProcessDecisions`: the approved and temporarily rejected
/// decisions with albums, in Lidarr's order; a release whose albums
/// were grabbed in this run is skipped. Temporarily rejected releases
/// are held, the first for its albums as `delay`, later ones as
/// `fallback`; once a protocol's client failed, the rest of it are held
/// as `downloadClientUnavailable`. After an RSS sync, held releases now
/// rejected go, as do those the indexer no longer has (404 or 410); one
/// that couldn't be fetched otherwise stays held. `download_client_id`
/// sends grabs to that client (a push's choice).
///
/// # Errors
/// A database error while recording a grab or holding a release.
pub async fn process_music_decisions(
    pool: &PgPool,
    decisions: Vec<MusicDecision>,
    source: ReleaseSource,
    download_client_id: Option<i32>,
) -> Result<MusicProcessed, sqlx::Error> {
    let today = Utc::now();
    let mut rejected: Vec<MusicDecision> = Vec::new();
    let mut qualified: Vec<MusicDecision> = Vec::new();
    for decision in decisions {
        if !decision.approved() && !decision.temporarily_rejected() {
            rejected.push(decision);
        } else if decision.artist_id.is_some() && !decision.album_ids.is_empty() {
            qualified.push(decision);
        }
    }
    prioritize_music(&mut qualified, today);
    let mut processed = MusicProcessed::default();
    let mut held: Vec<(MusicDecision, &'static str)> = Vec::new();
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
        if decision.temporarily_rejected() {
            let reason = hold_as("delay", &decision, &held, &processed);
            held.push((decision, reason));
            continue;
        }
        let protocol = decision.release.protocol;
        if failed_protocols.contains(&protocol) {
            let reason = hold_as("downloadClientUnavailable", &decision, &held, &processed);
            held.push((decision, reason));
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
        let album_ids = decision.album_ids.clone();
        let quality = decision.quality;
        let request = MusicGrabRequest {
            album_ids: album_ids.clone(),
            decision: decision.clone(),
            artist_id,
            download_client_id,
            artist_tags: artist.tags.clone(),
            recent: is_recent_album(&release_dates, today.date_naive()),
            source,
        };
        match grab_music(pool, &request).await {
            Ok(_) => {
                processed.grabbed += 1;
                processed.grabbed_albums.extend(album_ids.iter().copied());
                drop_grabbed(pool, artist_id, &artist.profile, &album_ids, &quality).await?;
            }
            Err(GrabError::Gone(message)) => {
                tracing::warn!(%title, %message, "failed to download release from indexer, no longer available");
                processed.failed += 1;
                rejected.push(decision);
            }
            Err(GrabError::Release(message)) => {
                // Lidarr's `Skipped`: neither held nor rejected, so a held
                // release stays for the next pass.
                tracing::warn!(%title, %message, "couldn't get the release from the indexer");
                processed.failed += 1;
            }
            Err(GrabError::Client(message)) => {
                tracing::debug!(%title, %message, "no download client took the release");
                failed_protocols.push(protocol);
                processed.failed += 1;
                let reason = hold_as("downloadClientUnavailable", &decision, &held, &processed);
                held.push((decision, reason));
            }
            Err(GrabError::Planned) => {
                // Dry run (D178): taken for this pass; held releases stay.
                processed.grabbed_albums.extend(album_ids.iter().copied());
            }
            Err(GrabError::Database(error)) => return Err(error),
        }
    }
    for (decision, reason) in &held {
        hold(pool, decision, reason, source).await?;
    }
    processed.pending = held.len();
    if source == ReleaseSource::Rss {
        drop_rejected(pool, &rejected).await?;
    }
    Ok(processed)
}

/// Lidarr's `MatchingReleasePredicate`: title, publish date and indexer.
fn same_release(pending: &MusicPendingRelease, decision: &MusicDecision) -> bool {
    pending.title == decision.release.title
        && crate::search::pending::same_publish_date(
            pending.publish_date,
            decision.release.publish_date,
        )
        && pending.indexer_id.unwrap_or(0) == decision.source.id
}

/// Lidarr's `RemoveRejected` (after an RSS sync): held releases now
/// rejected for good go.
async fn drop_rejected(pool: &PgPool, rejected: &[MusicDecision]) -> Result<(), sqlx::Error> {
    if rejected.is_empty() {
        return Ok(());
    }
    let ids: Vec<i32> = music::music_pending_releases(pool)
        .await?
        .iter()
        .filter(|pending| {
            rejected
                .iter()
                .any(|decision| same_release(pending, decision))
        })
        .map(|pending| pending.id)
        .collect();
    if !ids.is_empty() {
        tracing::debug!(count = ids.len(), "pending releases now rejected; removed");
        music::delete_music_pending_releases(pool, &ids).await?;
    }
    Ok(())
}

/// Lidarr's `PreparePending`: a release whose albums were grabbed or held
/// in this run is kept as a fallback.
fn hold_as(
    reason: &'static str,
    decision: &MusicDecision,
    held: &[(MusicDecision, &str)],
    processed: &MusicProcessed,
) -> &'static str {
    let shared = |ids: &[i32]| decision.album_ids.iter().any(|id| ids.contains(id));
    if decision
        .album_ids
        .iter()
        .any(|id| processed.grabbed_albums.contains(id))
        || held.iter().any(|(other, _)| shared(&other.album_ids))
    {
        "fallback"
    } else {
        reason
    }
}

/// Holds a release for its artist (Lidarr's `PendingReleaseService.Add`).
async fn hold(
    pool: &PgPool,
    decision: &MusicDecision,
    reason: &str,
    source: ReleaseSource,
) -> Result<(), sqlx::Error> {
    let Some(artist_id) = decision.artist_id else {
        return Ok(());
    };
    let mut release = release_json(&decision.release);
    // Kept for a pushed release of no known indexer.
    release["indexer"] = Value::from(decision.source.name.as_str());
    let mut connection = pool.acquire().await?;
    music::hold_music_release(
        &mut connection,
        &NewMusicPendingRelease {
            artist_id,
            album_ids: &decision.album_ids,
            indexer_id: (decision.source.id > 0).then_some(decision.source.id),
            title: &decision.release.title,
            publish_date: decision.release.publish_date,
            reason,
            release_source: source.as_str(),
            release: &release,
        },
    )
    .await
}

/// Lidarr's `RemoveGrabbed`: after a grab, the artist's held releases of
/// any of its albums at the same quality or lower go; better ones stay
/// to be judged again.
pub(crate) async fn drop_grabbed(
    pool: &PgPool,
    artist_id: i32,
    profile: &QualityProfile,
    album_ids: &[i32],
    grabbed: &MusicQualityModel,
) -> Result<(), sqlx::Error> {
    let grabbed = music_quality_model(grabbed);
    let ids: Vec<i32> = music::music_pending_of(pool, artist_id)
        .await?
        .iter()
        .filter(|pending| pending.album_ids.iter().any(|id| album_ids.contains(id)))
        .filter(|pending| {
            let held = parse_album_title(&pending.title)
                .map_or_else(MusicQualityModel::default, |parsed| parsed.quality);
            profile.compare_models(&grabbed, &music_quality_model(&held))
                != std::cmp::Ordering::Less
        })
        .map(|pending| pending.id)
        .collect();
    if !ids.is_empty() {
        tracing::debug!(
            count = ids.len(),
            "pending releases removed, as one was grabbed"
        );
        music::delete_music_pending_releases(pool, &ids).await?;
    }
    Ok(())
}

async fn grab_artist(pool: &PgPool, artist_id: i32) -> Result<Option<GrabArtist>, sqlx::Error> {
    let Some(row) = music::artist_judge_row(pool, artist_id).await? else {
        return Ok(None);
    };
    let Some(profile_row) = music::music_quality_profiles(pool)
        .await?
        .into_iter()
        .find(|profile| profile.id == row.quality_profile_id)
    else {
        return Ok(None);
    };
    let definitions = music::music_quality_definitions(pool).await?;
    let release_dates = music::artist_album_matches(pool, artist_id)
        .await?
        .into_iter()
        .map(|album| (album.identity.id, album.identity.release_date))
        .collect();
    Ok(Some(GrabArtist {
        tags: row.tags,
        profile: music_profile(&profile_row, &definitions),
        release_dates,
    }))
}

/// Lidarr's `ReleaseSourceType` by name; any other is RSS.
fn release_source(name: &str) -> ReleaseSource {
    match name {
        "Search" => ReleaseSource::Search,
        "UserInvokedSearch" => ReleaseSource::UserInvokedSearch,
        "InteractiveSearch" => ReleaseSource::InteractiveSearch,
        "ReleasePush" => ReleaseSource::ReleasePush,
        _ => ReleaseSource::Rss,
    }
}

/// Lidarr's queue grab (`DownloadReport` for a pending queue item): the
/// held release goes to a client now, judged again only to read it, as
/// the artist and albums it was held for; then it, and the artist's held
/// releases of its albums at its quality or lower, go (Lidarr's
/// `RemoveGrabbed`).
///
/// # Errors
/// [`GrabNowError`].
pub async fn grab_pending_music(
    pool: &PgPool,
    pending: &MusicPendingRelease,
) -> Result<(), GrabNowError> {
    // As the shows' (`grab_now`): one judge of the held releases at a time.
    let _judging = crate::search::rss_sync::pending_lock().lock().await;
    if !music::music_pending_of(pool, pending.artist_id)
        .await?
        .iter()
        .any(|held| held.id == pending.id)
    {
        return Err(GrabNowError::NotHeld);
    }
    let source = match pending.indexer_id {
        Some(indexer_id) => music_source(
            &denkeeper_db::indexers::indexer(pool, Library::Music, indexer_id)
                .await?
                .ok_or_else(|| {
                    GrabNowError::Unavailable("the release's indexer no longer exists".to_owned())
                })?,
        ),
        None => MusicSource {
            name: pending.release["indexer"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            ..MusicSource::default()
        },
    };
    let release = release_from_json(&pending.release)
        .ok_or_else(|| GrabNowError::Unavailable("the held release can't be read".to_owned()))?;
    let artist = load_artist(pool, pending.artist_id)
        .await?
        .ok_or_else(|| GrabNowError::Unavailable("the artist no longer exists".to_owned()))?;
    let tags = artist.row.tags.clone();
    let release_dates: Vec<Option<NaiveDate>> = artist
        .albums
        .iter()
        .filter(|album| pending.album_ids.contains(&album.identity.id))
        .map(|album| album.identity.release_date)
        .collect();
    let profile = artist.judge.profile.clone();
    let context = MusicContext {
        mode: Mode::Rss,
        searched: None,
        settings: music_decision_settings(pool).await?,
        now: Utc::now(),
    };
    let mut decision = decide_music_releases(pool, vec![(source, release)], &context, Some(artist))
        .await?
        .into_iter()
        .find(|decision| decision.artist_id == Some(pending.artist_id))
        .ok_or_else(|| {
            GrabNowError::Unavailable("the held release no longer matches its artist".to_owned())
        })?;
    decision.album_ids.clone_from(&pending.album_ids);
    let quality = decision.quality;
    let request = MusicGrabRequest {
        album_ids: pending.album_ids.clone(),
        decision,
        artist_id: pending.artist_id,
        download_client_id: None,
        artist_tags: tags,
        recent: is_recent_album(&release_dates, context.now.date_naive()),
        source: release_source(&pending.release_source),
    };
    grab_music(pool, &request)
        .await
        .map_err(GrabNowError::Grab)?;
    music::delete_music_pending_releases(pool, &[pending.id]).await?;
    drop_grabbed(
        pool,
        pending.artist_id,
        &profile,
        &pending.album_ids,
        &quality,
    )
    .await?;
    Ok(())
}

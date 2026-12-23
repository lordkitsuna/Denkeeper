//! Upstream's `ProcessDownloadDecisions`: grab the approved releases, best
//! first, one per episode; hold the ones a delay profile keeps back, and
//! those no client took, as pending releases (D38).

use std::collections::{HashMap, HashSet};

use chrono::{Duration, Utc};
use denkeeper_db::sqlx::PgPool;
use denkeeper_indexers::DownloadProtocol;

use crate::search::grab::{GrabError, GrabRequest, ReleaseSource, grab};
use crate::search::pending;
use crate::search::release_search::{ReleaseDecision, prioritize};
use crate::search::series_judge::SeriesJudge;

/// What a run grabbed.
#[derive(Debug, Default)]
pub struct Processed {
    /// Episode ids grabbed, all releases together.
    pub grabbed_episodes: HashSet<i32>,
    pub grabbed: usize,
    /// Approved but not grabbed: a client failed or the release was gone.
    pub failed: usize,
    /// Held as pending releases (delayed, or no client took them).
    pub pending: usize,
    /// The releases grabbed (guids), which the series' versions then
    /// leave alone (D186).
    pub grabbed_guids: HashSet<String>,
}

fn overlaps(taken: &[&ReleaseDecision], decision: &ReleaseDecision) -> bool {
    taken.iter().any(|other| {
        other
            .episode_ids
            .iter()
            .any(|id| decision.episode_ids.contains(id))
    })
}

/// Grabs the approved decisions in upstream's order, skipping a release
/// whose episodes an earlier one in this run (or `already_grabbed`, from
/// an earlier step of the same search) took, and holding the rest of a
/// protocol once a client of it failed. Temporarily rejected releases
/// (the delay) are held; the first for its episodes as `delay`, later ones
/// as `fallback`. After an RSS sync, held releases now rejected go.
/// `download_client_id` sends grabs to that client (a pushed release's
/// choice); `None` picks one as usual.
///
/// # Errors
/// A database error while recording a grab or holding a release.
pub async fn process_decisions(
    pool: &PgPool,
    decisions: Vec<ReleaseDecision>,
    judges: &HashMap<i32, &SeriesJudge>,
    source: ReleaseSource,
    already_grabbed: &HashSet<i32>,
    download_client_id: Option<i32>,
) -> Result<Processed, denkeeper_db::sqlx::Error> {
    let mut rejected: Vec<ReleaseDecision> = Vec::new();
    let mut qualified: Vec<ReleaseDecision> = Vec::new();
    for decision in decisions {
        if (decision.approved() || decision.temporarily_rejected())
            && !decision.episode_ids.is_empty()
        {
            qualified.push(decision);
        } else if !decision.approved() && !decision.temporarily_rejected() {
            rejected.push(decision);
        }
    }
    prioritize(&mut qualified);
    let mut processed = Processed::default();
    let mut failed_protocols: Vec<DownloadProtocol> = Vec::new();
    let mut grabbed: Vec<ReleaseDecision> = Vec::new();
    let mut held: Vec<(ReleaseDecision, &'static str)> = Vec::new();
    for decision in qualified {
        let (Some(series_id), Some(judge)) = (
            decision.series_id,
            decision.series_id.and_then(|id| judges.get(&id)),
        ) else {
            continue;
        };
        if decision
            .episode_ids
            .iter()
            .any(|id| processed.grabbed_episodes.contains(id) || already_grabbed.contains(id))
        {
            continue;
        }
        // Upstream's `PreparePending`: a release whose episodes something
        // in this run already took or holds is kept as a fallback.
        let hold_as = |reason: &'static str,
                       grabbed: &[ReleaseDecision],
                       held: &[(ReleaseDecision, &str)]| {
            let earlier: Vec<&ReleaseDecision> =
                grabbed.iter().chain(held.iter().map(|(d, _)| d)).collect();
            if overlaps(&earlier, &decision) {
                "fallback"
            } else {
                reason
            }
        };
        if decision.temporarily_rejected() {
            let reason = hold_as("delay", &grabbed, &held);
            held.push((decision, reason));
            continue;
        }
        let protocol = decision.release.protocol;
        if failed_protocols.contains(&protocol) {
            processed.failed += 1;
            let reason = hold_as("downloadClientUnavailable", &grabbed, &held);
            held.push((decision, reason));
            continue;
        }
        let two_weeks_ago = Utc::now() - Duration::days(14);
        let recent = decision.episode_ids.iter().any(|id| {
            judge
                .episodes
                .get(id)
                .and_then(denkeeper_db::library::EpisodeView::aired_at)
                .is_some_and(|aired| aired >= two_weeks_ago)
        });
        let episode_ids = decision.episode_ids.clone();
        let title = decision.release.title.clone();
        let quality = decision.parsed.as_ref().map(|parsed| parsed.quality);
        let request = GrabRequest {
            decision: decision.clone(),
            series_id,
            episode_ids: episode_ids.clone(),
            declared: false,
            download_client_id,
            series_tags: judge.info.tags.clone(),
            recent,
            source,
            version_id: None,
        };
        match grab(pool, &request).await {
            Ok(_) => {
                processed.grabbed += 1;
                processed
                    .grabbed_episodes
                    .extend(episode_ids.iter().copied());
                processed
                    .grabbed_guids
                    .insert(decision.release.guid.clone());
                if let Some(quality) = quality {
                    pending::drop_grabbed(pool, judge, &episode_ids, &quality).await?;
                }
                grabbed.push(decision);
            }
            Err(GrabError::Release(message)) => {
                tracing::warn!(%title, %message, "release not available");
                processed.failed += 1;
                rejected.push(decision);
            }
            Err(GrabError::Client(message)) => {
                tracing::warn!(%title, %message, "no download client took the release");
                failed_protocols.push(protocol);
                processed.failed += 1;
                let reason = hold_as("downloadClientUnavailable", &grabbed, &held);
                held.push((decision, reason));
            }
            Err(GrabError::Planned) => {
                // Dry run (D178): taken for this pass; held releases stay.
                processed
                    .grabbed_episodes
                    .extend(episode_ids.iter().copied());
                grabbed.push(decision);
            }
            Err(GrabError::Database(error)) => return Err(error),
        }
    }
    for (decision, reason) in &held {
        pending::hold(pool, decision, reason).await?;
    }
    processed.pending = held.len();
    if source == ReleaseSource::Rss {
        let rejected: Vec<&ReleaseDecision> = rejected.iter().collect();
        pending::drop_rejected(pool, &rejected).await?;
    }
    Ok(processed)
}

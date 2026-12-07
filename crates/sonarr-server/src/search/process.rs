//! Upstream's `ProcessDownloadDecisions`: grab the approved releases, best
//! first, one per episode. No pending releases (D25): a release no client
//! took is found again next run.

use std::collections::{HashMap, HashSet};

use chrono::{Duration, Utc};
use sonarr_db::sqlx::PgPool;
use sonarr_indexers::DownloadProtocol;

use crate::search::grab::{GrabError, GrabRequest, ReleaseSource, grab};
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
}

/// Grabs the approved decisions in upstream's order, skipping a release
/// whose episodes an earlier one in this run (or `already_grabbed`, from
/// an earlier step of the same search) took, and the rest of a protocol
/// once a client of it failed.
///
/// # Errors
/// A database error while recording a grab.
pub async fn process_decisions(
    pool: &PgPool,
    decisions: Vec<ReleaseDecision>,
    judges: &HashMap<i32, &SeriesJudge>,
    source: ReleaseSource,
    already_grabbed: &HashSet<i32>,
) -> Result<Processed, sonarr_db::sqlx::Error> {
    let mut qualified: Vec<ReleaseDecision> = decisions
        .into_iter()
        .filter(|decision| decision.approved() && !decision.episode_ids.is_empty())
        .collect();
    prioritize(&mut qualified);
    let mut processed = Processed::default();
    let mut failed_protocols: Vec<DownloadProtocol> = Vec::new();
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
        let protocol = decision.release.protocol;
        if failed_protocols.contains(&protocol) {
            processed.failed += 1;
            continue;
        }
        let two_weeks_ago = Utc::now() - Duration::days(14);
        let recent = decision.episode_ids.iter().any(|id| {
            judge
                .episodes
                .get(id)
                .and_then(sonarr_db::library::EpisodeView::aired_at)
                .is_some_and(|aired| aired >= two_weeks_ago)
        });
        let episode_ids = decision.episode_ids.clone();
        let title = decision.release.title.clone();
        let request = GrabRequest {
            decision,
            series_id,
            episode_ids: episode_ids.clone(),
            declared: false,
            download_client_id: None,
            series_tags: judge.info.tags.clone(),
            recent,
            source,
        };
        match grab(pool, &request).await {
            Ok(_) => {
                processed.grabbed += 1;
                processed.grabbed_episodes.extend(episode_ids);
            }
            Err(GrabError::Release(message)) => {
                tracing::warn!(%title, %message, "release not available");
                processed.failed += 1;
            }
            Err(GrabError::Client(message)) => {
                tracing::warn!(%title, %message, "no download client took the release");
                failed_protocols.push(protocol);
                processed.failed += 1;
            }
            Err(GrabError::Database(error)) => return Err(error),
        }
    }
    Ok(processed)
}

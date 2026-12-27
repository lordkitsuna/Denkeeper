//! Radarr's `ProcessDownloadDecisions` and `PendingReleaseService` for
//! movies (D137): grab the approved releases, best first, one per movie;
//! hold the ones a delay keeps back, and those no client took, as the
//! movie's pending releases.

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use denkeeper_db::movies::{self, MoviePendingRelease, NewMoviePendingRelease};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::DownloadProtocol;
use denkeeper_parser::movie_quality_parser::{MovieQualityModel, parse_movie_quality};
use denkeeper_profiles::Library;
use denkeeper_profiles::movie_profiles::as_quality_model;
use serde_json::Value;

use crate::movie_search::movie_decision::{
    MovieContext, MovieDecision, MovieJudge, MovieSource, prioritize_movies,
};
use crate::movie_search::movie_grab::{MovieGrabRequest, grab_movie, is_recent_movie};
use crate::movie_search::movie_release_search::{
    decide_movie_releases, load_movie, movie_decision_settings, movie_source,
};
use crate::search::grab::{GrabError, ReleaseSource};
use crate::search::pending::{GrabNowError, release_from_json, release_json};
use crate::search::release_specs::Mode;

/// What a run did.
#[derive(Debug, Default)]
pub struct MovieProcessed {
    /// Movies grabbed.
    pub grabbed_movies: HashSet<i32>,
    /// The releases grabbed (guids), which a movie's versions then leave
    /// alone (D186).
    pub grabbed_guids: HashSet<String>,
    pub grabbed: usize,
    /// Approved but not grabbed: a client failed, or the release was gone
    /// or couldn't be fetched.
    pub failed: usize,
    /// Held as pending releases (delayed, or no client took them).
    pub pending: usize,
}

/// Radarr's `ProcessDecisions`: the approved and temporarily rejected
/// decisions in Radarr's order; a movie grabbed in this run takes no more.
/// Temporarily rejected releases are held, the first for a movie as
/// `delay`, later ones as `fallback`; once a protocol's client failed, the
/// rest of it are held as `downloadClientUnavailable`. After an RSS sync,
/// held releases now rejected go, as do those the indexer no longer has
/// (404 or 410); one that couldn't be fetched otherwise stays held.
/// `download_client_id` sends grabs to that client (a push's choice).
///
/// # Errors
/// A database error while recording a grab or holding a release.
pub async fn process_movie_decisions(
    pool: &PgPool,
    decisions: Vec<MovieDecision>,
    judges: &HashMap<i32, MovieJudge>,
    source: ReleaseSource,
    download_client_id: Option<i32>,
) -> Result<MovieProcessed, sqlx::Error> {
    let now = Utc::now();
    let mut rejected: Vec<MovieDecision> = Vec::new();
    let mut qualified: Vec<MovieDecision> = Vec::new();
    for decision in decisions {
        if (decision.approved() || decision.temporarily_rejected()) && decision.movie_id.is_some() {
            qualified.push(decision);
        } else if !decision.approved() && !decision.temporarily_rejected() {
            rejected.push(decision);
        }
    }
    prioritize_movies(&mut qualified, now);
    let mut processed = MovieProcessed::default();
    let mut failed_protocols: Vec<DownloadProtocol> = Vec::new();
    let mut held: Vec<(MovieDecision, &'static str)> = Vec::new();
    for decision in qualified {
        let Some((movie_id, judge)) = decision
            .movie_id
            .and_then(|id| judges.get(&id).map(|judge| (id, judge)))
        else {
            continue;
        };
        if processed.grabbed_movies.contains(&movie_id) {
            continue;
        }
        // Radarr's `PreparePending`: a movie already grabbed or held in this
        // run keeps the release as a fallback.
        let hold_as =
            |reason: &'static str, held: &[(MovieDecision, &str)], grabbed: &HashSet<i32>| {
                if grabbed.contains(&movie_id)
                    || held
                        .iter()
                        .any(|(other, _)| other.movie_id == Some(movie_id))
                {
                    "fallback"
                } else {
                    reason
                }
            };
        if decision.temporarily_rejected() {
            let reason = hold_as("delay", &held, &processed.grabbed_movies);
            held.push((decision, reason));
            continue;
        }
        let protocol = decision.release.protocol;
        if failed_protocols.contains(&protocol) {
            let reason = hold_as(
                "downloadClientUnavailable",
                &held,
                &processed.grabbed_movies,
            );
            held.push((decision, reason));
            continue;
        }
        let movie = &judge.movie;
        let quality = decision.parsed.as_ref().map(|parsed| parsed.quality);
        let title = decision.release.title.clone();
        let request = MovieGrabRequest {
            decision: decision.clone(),
            version_id: None,
            movie_id,
            download_client_id,
            movie_tags: movie.tags.clone(),
            recent: is_recent_movie(
                movie.in_cinemas,
                movie.physical_release,
                movie.digital_release,
                now,
            ),
            source,
        };
        match grab_movie(pool, &request).await {
            Ok(_) => {
                processed.grabbed += 1;
                processed.grabbed_movies.insert(movie_id);
                processed
                    .grabbed_guids
                    .insert(request.decision.release.guid.clone());
                if let Some(quality) = quality {
                    drop_grabbed(pool, judge, &quality).await?;
                }
            }
            Err(GrabError::Gone(message)) => {
                tracing::warn!(%title, %message, "release not available");
                processed.failed += 1;
                rejected.push(decision);
            }
            Err(GrabError::Release(message)) => {
                // Radarr's `Skipped`: neither held nor rejected, so a held
                // release stays for the next pass.
                tracing::warn!(%title, %message, "couldn't get the release from the indexer");
                processed.failed += 1;
            }
            Err(GrabError::Client(message)) => {
                tracing::warn!(%title, %message, "no download client took the release");
                failed_protocols.push(protocol);
                processed.failed += 1;
                let reason = hold_as(
                    "downloadClientUnavailable",
                    &held,
                    &processed.grabbed_movies,
                );
                held.push((decision, reason));
            }
            Err(GrabError::Planned) => {
                // Dry run (D178): taken for this pass; held releases stay.
                processed.grabbed_movies.insert(movie_id);
            }
            Err(GrabError::Database(error)) => return Err(error),
        }
    }
    for (decision, reason) in &held {
        hold(pool, decision, reason).await?;
    }
    processed.pending = held.len();
    if source == ReleaseSource::Rss {
        drop_rejected(pool, &rejected).await?;
    }
    Ok(processed)
}

/// Holds a release for its movie (Radarr's `PendingReleaseService.Add`).
async fn hold(pool: &PgPool, decision: &MovieDecision, reason: &str) -> Result<(), sqlx::Error> {
    let Some(movie_id) = decision.movie_id else {
        return Ok(());
    };
    let mut release = release_json(&decision.release);
    // Kept for a pushed release of no known indexer.
    release["indexer"] = Value::from(decision.source.name.as_str());
    let mut connection = pool.acquire().await?;
    movies::hold_movie_release(
        &mut connection,
        &NewMoviePendingRelease {
            movie_id,
            indexer_id: (decision.source.id > 0).then_some(decision.source.id),
            title: &decision.release.title,
            publish_date: decision.release.publish_date,
            reason,
            release: &release,
        },
    )
    .await
}

/// Radarr's `MatchingReleasePredicate`: title, publish date and indexer.
fn same_release(pending: &MoviePendingRelease, decision: &MovieDecision) -> bool {
    pending.title == decision.release.title
        && crate::search::pending::same_publish_date(
            pending.publish_date,
            decision.release.publish_date,
        )
        && pending.indexer_id.unwrap_or(0) == decision.source.id
}

/// Radarr's `RemoveRejected`: held releases now rejected for good go.
async fn drop_rejected(pool: &PgPool, rejected: &[MovieDecision]) -> Result<(), sqlx::Error> {
    if rejected.is_empty() {
        return Ok(());
    }
    let ids: Vec<i32> = movies::movie_pending_releases(pool)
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
        movies::delete_movie_pending_releases(pool, &ids).await?;
    }
    Ok(())
}

/// Radarr's `RemoveGrabbed`: after a grab, the movie's held releases at
/// the same quality or lower go; better ones stay to be judged again.
async fn drop_grabbed(
    pool: &PgPool,
    judge: &MovieJudge,
    grabbed: &MovieQualityModel,
) -> Result<(), sqlx::Error> {
    let grabbed = as_quality_model(grabbed);
    let ids: Vec<i32> = movies::movie_pending_of(pool, judge.movie.id)
        .await?
        .iter()
        .filter(|pending| {
            let held = as_quality_model(&parse_movie_quality(&pending.title));
            judge.profile.compare_models(&grabbed, &held) != std::cmp::Ordering::Less
        })
        .map(|pending| pending.id)
        .collect();
    if !ids.is_empty() {
        movies::delete_movie_pending_releases(pool, &ids).await?;
    }
    Ok(())
}

/// Radarr's queue grab (`DownloadReport` for a pending queue item): the
/// held release goes to a client now, judged again only to read it, as
/// the movie it was held for; then it, and the movie's held releases at
/// its quality or lower, go (Radarr's `RemoveGrabbed`).
///
/// # Errors
/// [`GrabNowError`].
pub async fn grab_pending_movie(
    pool: &PgPool,
    pending: &MoviePendingRelease,
) -> Result<(), GrabNowError> {
    // As the shows' (`grab_now`): one judge of the held releases at a time.
    let _judging = crate::search::rss_sync::pending_lock().lock().await;
    if !movies::movie_pending_of(pool, pending.movie_id)
        .await?
        .iter()
        .any(|held| held.id == pending.id)
    {
        return Err(GrabNowError::NotHeld);
    }
    let source = match pending.indexer_id {
        Some(indexer_id) => movie_source(
            &denkeeper_db::indexers::indexer(pool, Library::Movies, indexer_id)
                .await?
                .ok_or_else(|| {
                    GrabNowError::Unavailable("the release's indexer no longer exists".to_owned())
                })?,
        ),
        None => MovieSource {
            name: pending.release["indexer"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            ..MovieSource::default()
        },
    };
    let release = release_from_json(&pending.release)
        .ok_or_else(|| GrabNowError::Unavailable("the held release can't be read".to_owned()))?;
    let movie = load_movie(pool, pending.movie_id)
        .await?
        .ok_or_else(|| GrabNowError::Unavailable("the movie no longer exists".to_owned()))?;
    let context = MovieContext {
        mode: Mode::Rss,
        searched_movie: Some(pending.movie_id),
        pushed: false,
        settings: movie_decision_settings(pool).await?,
        now: Utc::now(),
    };
    let judges = HashMap::from([(pending.movie_id, movie.judge)]);
    let (decisions, judges) =
        decide_movie_releases(pool, vec![(source, release)], &context, judges).await?;
    let decision = decisions
        .into_iter()
        .find(|decision| decision.movie_id == Some(pending.movie_id))
        .ok_or_else(|| {
            GrabNowError::Unavailable("the held release no longer matches its movie".to_owned())
        })?;
    let judge = judges
        .get(&pending.movie_id)
        .ok_or_else(|| GrabNowError::Unavailable("the movie no longer exists".to_owned()))?;
    let quality = decision.parsed.as_ref().map(|parsed| parsed.quality);
    let movie = &judge.movie;
    let request = MovieGrabRequest {
        decision,
        version_id: None,
        movie_id: pending.movie_id,
        download_client_id: None,
        movie_tags: movie.tags.clone(),
        recent: is_recent_movie(
            movie.in_cinemas,
            movie.physical_release,
            movie.digital_release,
            context.now,
        ),
        source: ReleaseSource::Rss,
    };
    grab_movie(pool, &request)
        .await
        .map_err(GrabNowError::Grab)?;
    movies::delete_movie_pending_releases(pool, &[pending.id]).await?;
    if let Some(quality) = quality {
        drop_grabbed(pool, judge, &quality).await?;
    }
    Ok(())
}

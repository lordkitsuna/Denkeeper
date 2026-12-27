//! Radarr's `ProcessDownloadDecisions` and `PendingReleaseService` for
//! movies (D137): grab the approved releases, best first, one per movie;
//! hold the ones a delay keeps back, and those no client took, as the
//! movie's pending releases.

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use denkeeper_db::movies::{self, MoviePendingRelease, NewMoviePendingRelease};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_parser::movie_quality_parser::{MovieQualityModel, parse_movie_quality};
use denkeeper_profiles::Library;
use denkeeper_profiles::movie_profiles::as_quality_model;

use crate::movie_search::movie_decision::{
    MovieContext, MovieDecision, MovieJudge, MovieSource, prioritize_movies,
};
use crate::movie_search::movie_grab::{MovieGrabRequest, grab_movie, is_recent_movie};
use crate::movie_search::movie_release_search::{
    decide_movie_releases, load_movie, movie_decision_settings, movie_source,
};
use crate::search::grab::ReleaseSource;
use crate::search::held_common::{self, GrabOutcome, HeldKey, Holds, Split};
use crate::search::pending::{GrabNowError, release_from_json};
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
    let Split {
        mut qualified,
        mut rejected,
    } = held_common::split_decisions(
        decisions,
        |decision| decision.approved() || decision.temporarily_rejected(),
        |decision| decision.movie_id.is_some(),
    );
    prioritize_movies(&mut qualified, now);
    let mut processed = MovieProcessed::default();
    // Radarr's `PreparePending`: a movie already grabbed or held in this
    // run keeps the release as a fallback.
    let mut holds: Holds<MovieDecision> = Holds::new(movie_of);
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
        let protocol = decision.release.protocol;
        if let Some(reason) = holds.hold_reason(decision.temporarily_rejected(), protocol) {
            holds.hold(decision, reason, &processed.grabbed_movies);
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
        let result = grab_movie(pool, &request).await;
        match held_common::grab_outcome(result, &title, held_common::RELEASE_GONE)? {
            GrabOutcome::Grabbed => {
                processed.grabbed += 1;
                processed.grabbed_movies.insert(movie_id);
                processed
                    .grabbed_guids
                    .insert(request.decision.release.guid.clone());
                if let Some(quality) = quality {
                    drop_grabbed(pool, judge, &quality).await?;
                }
            }
            GrabOutcome::Planned => {
                processed.grabbed_movies.insert(movie_id);
            }
            GrabOutcome::Gone => {
                processed.failed += 1;
                rejected.push(decision);
            }
            GrabOutcome::Skipped => processed.failed += 1,
            GrabOutcome::ClientFailed => {
                holds.protocol_failed(protocol);
                processed.failed += 1;
                holds.hold(
                    decision,
                    held_common::CLIENT_UNAVAILABLE,
                    &processed.grabbed_movies,
                );
            }
        }
    }
    let held = holds.into_held();
    for (decision, reason) in &held {
        hold(pool, decision, reason).await?;
    }
    processed.pending = held.len();
    if source == ReleaseSource::Rss {
        drop_rejected(pool, &rejected).await?;
    }
    Ok(processed)
}

/// A decision's targets for the `fallback` rule: its movie.
fn movie_of(decision: &MovieDecision) -> &[i32] {
    decision.movie_id.as_slice()
}

/// Holds a release for its movie (Radarr's `PendingReleaseService.Add`).
async fn hold(pool: &PgPool, decision: &MovieDecision, reason: &str) -> Result<(), sqlx::Error> {
    let Some(movie_id) = decision.movie_id else {
        return Ok(());
    };
    // The indexer's name is kept for a pushed release of no known indexer.
    let release = held_common::stored_release(&decision.release, &decision.source.name);
    let mut connection = pool.acquire().await?;
    movies::hold_movie_release(
        &mut connection,
        &NewMoviePendingRelease {
            movie_id,
            indexer_id: held_common::held_indexer_id(decision.source.id),
            title: &decision.release.title,
            publish_date: decision.release.publish_date,
            reason,
            release: &release,
        },
    )
    .await
}

/// Radarr's `RemoveRejected`: held releases now rejected for good go, by
/// its `MatchingReleasePredicate` (title, publish date and indexer).
async fn drop_rejected(pool: &PgPool, rejected: &[MovieDecision]) -> Result<(), sqlx::Error> {
    if rejected.is_empty() {
        return Ok(());
    }
    let rejected: Vec<HeldKey<'_>> = rejected
        .iter()
        .map(|decision| HeldKey::from_release(&decision.release, decision.source.id))
        .collect();
    let held = movies::movie_pending_releases(pool).await?;
    let ids = held_common::rejected_ids(
        &held,
        &rejected,
        |pending| pending.id,
        |pending| HeldKey::from_held(&pending.title, pending.publish_date, pending.indexer_id),
    );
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

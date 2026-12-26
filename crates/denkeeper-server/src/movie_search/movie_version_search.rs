//! Automatic searches for a movie's extra versions (D186, 20d): releases
//! a movie's search or the RSS feed found are judged again by each
//! monitored version's judge, and the best approved one is grabbed for
//! the version, so one indexer search serves the movie and all its
//! versions. A release grabbed in the same run (for the movie or another
//! version) isn't grabbed again. A release a delay holds back isn't held
//! for a version, as the movie's pending releases are: the next search
//! or sync judges it again.

use std::collections::{BTreeMap, HashSet};

use chrono::Utc;
use denkeeper_db::commands::{Command, CommandError, HandlerResult, Trigger};
use denkeeper_db::movies::{self, MovieVersionRow};
use denkeeper_db::sqlx::{self, PgPool};
use serde::Deserialize;

use crate::movie_search::movie_decision::{
    MovieContext, MovieDecision, decide_movie, prioritize_movies,
};
use crate::movie_search::movie_grab::{MovieGrabRequest, grab_movie, is_recent_movie};
use crate::movie_search::movie_release_search::{
    LoadedMovie, MovieBulk, MovieShared, load_version_in, load_versions_in, search_movie_in,
};
use crate::search::grab::{GrabError, ReleaseSource};
use crate::search::release_specs::Mode;

/// Grabs the best of `decisions` (already judged as the version) for the
/// version; `grabbed` holds the guids grabbed in this run and takes the
/// new one. True when one was grabbed.
async fn grab_best(
    pool: &PgPool,
    loaded: &LoadedMovie,
    mut decisions: Vec<MovieDecision>,
    grabbed: &mut HashSet<String>,
    source: ReleaseSource,
) -> Result<bool, sqlx::Error> {
    let Some(version) = &loaded.version else {
        return Ok(false);
    };
    decisions.retain(|decision| decision.approved() && !grabbed.contains(&decision.release.guid));
    prioritize_movies(&mut decisions, Utc::now());
    let movie = &loaded.judge.movie;
    for decision in decisions {
        let guid = decision.release.guid.clone();
        let title = decision.release.title.clone();
        let request = MovieGrabRequest {
            decision,
            movie_id: loaded.row.id,
            version_id: Some(version.id),
            download_client_id: None,
            movie_tags: movie.tags.clone(),
            recent: is_recent_movie(
                movie.in_cinemas,
                movie.physical_release,
                movie.digital_release,
                Utc::now(),
            ),
            source,
        };
        match grab_movie(pool, &request).await {
            Ok(_) => {
                grabbed.insert(guid);
                return Ok(true);
            }
            Err(GrabError::Release(message)) => {
                tracing::warn!(%title, %message, "release not available");
            }
            Err(GrabError::Database(error)) => return Err(error),
            // Dry run (D178): planned, not sent; taken for this pass, as
            // the series versions' search takes it.
            Err(GrabError::Planned) => return Ok(false),
            Err(error) => {
                tracing::warn!(%title, %error, version = %version.name, "version's release not grabbed");
                return Ok(false);
            }
        }
    }
    Ok(false)
}

/// The monitored versions of the movies `decisions` matched, each judging
/// those releases again and grabbing its best. `only` limits it to some
/// versions. Returns how many were grabbed.
///
/// # Errors
/// The database's.
pub async fn process_versions(
    pool: &PgPool,
    decisions: &[MovieDecision],
    context: &MovieContext,
    shared: &MovieShared,
    grabbed: &mut HashSet<String>,
    source: ReleaseSource,
    only: Option<&[i32]>,
) -> Result<usize, sqlx::Error> {
    let mut movie_ids: Vec<i32> = decisions
        .iter()
        .filter_map(|decision| decision.movie_id)
        .collect();
    movie_ids.sort_unstable();
    movie_ids.dedup();
    if movie_ids.is_empty() {
        return Ok(0);
    }
    // By movie, each movie's versions judged from one read of it (D192).
    let mut by_movie: BTreeMap<i32, Vec<MovieVersionRow>> = BTreeMap::new();
    for version in movies::movie_versions(pool, Some(&movie_ids)).await? {
        if version.monitored && only.is_none_or(|ids| ids.contains(&version.id)) {
            by_movie.entry(version.movie_id).or_default().push(version);
        }
    }
    let mut grabs = 0;
    for (movie_id, versions) in by_movie {
        for loaded in load_versions_in(pool, movie_id, versions, shared).await? {
            let judged: Vec<MovieDecision> = decisions
                .iter()
                .filter(|decision| decision.movie_id == Some(movie_id))
                .filter_map(|decision| {
                    decide_movie(
                        decision.release.clone(),
                        decision.source.clone(),
                        decision.parsed.clone(),
                        Some(&loaded.judge),
                        context,
                    )
                    .map(|mut judged| {
                        judged.match_type = decision.match_type;
                        judged
                    })
                })
                .collect();
            if grab_best(pool, &loaded, judged, grabbed, source).await? {
                grabs += 1;
            }
        }
    }
    Ok(grabs)
}

/// The search context of a movie's automatic search.
pub(crate) fn search_context(movie_id: i32, mode: Mode, bulk: &MovieBulk) -> MovieContext {
    MovieContext {
        mode,
        searched_movie: Some(movie_id),
        pushed: false,
        settings: bulk.settings.clone(),
        now: Utc::now(),
    }
}

/// `MovieVersionsSearch`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct VersionsSearchArguments {
    version_ids: Vec<i32>,
}

/// `MovieVersionsSearch` (Denkeeper's): each version asked for searched on
/// its own, monitored ones only unless a user started it, and its best
/// release grabbed (a version's page's Search, a failed version
/// download's redownload).
///
/// # Errors
/// Invalid arguments or a database error.
pub async fn movie_versions_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let arguments: VersionsSearchArguments =
        denkeeper_api::case_insensitive::from_value(command.body.clone()).map_err(|error| {
            CommandError::new(format!("Invalid MovieVersionsSearch arguments: {error}"))
        })?;
    let user_invoked = command.trigger == Trigger::Manual;
    let mode = Mode::Search {
        monitored_only: !user_invoked,
        user_invoked,
    };
    let source = if user_invoked {
        ReleaseSource::UserInvokedSearch
    } else {
        ReleaseSource::Search
    };
    let versions: Vec<MovieVersionRow> = movies::movie_versions(pool, None)
        .await
        .map_err(database)?
        .into_iter()
        .filter(|version| arguments.version_ids.contains(&version.id))
        .collect();
    let bulk = MovieBulk::load(pool).await.map_err(database)?;
    let mut grabbed = HashSet::new();
    let (mut searched, mut grabs) = (0, 0);
    for version in versions {
        let name = version.name.clone();
        let Some(loaded) = load_version_in(pool, version, &bulk.shared)
            .await
            .map_err(database)?
        else {
            continue;
        };
        searched += 1;
        let (decisions, _) = match search_movie_in(pool, loaded.clone(), mode, &bulk).await {
            Ok(found) => found,
            Err(error) => {
                tracing::error!(version = %name, %error, "unable to search for the version");
                continue;
            }
        };
        let judged: Vec<MovieDecision> = decisions
            .into_iter()
            .filter(|decision| decision.movie_id == Some(loaded.row.id))
            .collect();
        if grab_best(pool, &loaded, judged, &mut grabbed, source)
            .await
            .map_err(database)?
        {
            grabs += 1;
        }
    }
    Ok(Some(format!(
        "Completed search for {searched} versions. {grabs} reports downloaded."
    )))
}

/// The movies with a monitored version (of a monitored movie of a known
/// year) that has no file, or with `cutoff`, whose file is below its
/// profile's cutoff: Wanted's searches take them for their versions.
///
/// # Errors
/// The database's.
pub(crate) async fn movies_with_wanted_versions(
    pool: &PgPool,
    cutoff: bool,
) -> Result<Vec<i32>, sqlx::Error> {
    let versions = movies::movie_versions(pool, None).await?;
    if versions.is_empty() {
        return Ok(Vec::new());
    }
    let mut movie_ids: Vec<i32> = versions.iter().map(|version| version.movie_id).collect();
    movie_ids.sort_unstable();
    movie_ids.dedup();
    let rows = movies::movies_by_ids(pool, &movie_ids).await?;
    let files = movies::movie_version_files(pool, &movie_ids).await?;
    let definitions = movies::movie_quality_definitions(pool).await?;
    let profiles = movies::movie_quality_profiles(pool).await?;
    let mut wanted: Vec<i32> = versions
        .iter()
        .filter(|version| version.monitored)
        .filter(|version| {
            rows.iter()
                .any(|row| row.id == version.movie_id && row.monitored && row.year > 0)
        })
        .filter(|version| {
            let file = files.iter().find(|found| found.version_id == version.id);
            match (file, cutoff) {
                (None, false) => true,
                (Some(found), true) => profiles
                    .iter()
                    .find(|profile| profile.id == version.quality_profile_id)
                    .is_some_and(|profile| {
                        let profile = crate::movie_search::movie_release_search::movie_profile(
                            profile,
                            &definitions,
                        );
                        let quality = crate::movie_search::movie_decision::stored_quality(
                            found.file.quality_id,
                            1,
                            0,
                            false,
                        );
                        profile.quality_cutoff_not_met(
                            &denkeeper_profiles::movie_profiles::as_quality_model(&quality),
                            None,
                        )
                    }),
                _ => false,
            }
        })
        .map(|version| version.movie_id)
        .collect();
    wanted.sort_unstable();
    wanted.dedup();
    Ok(wanted)
}

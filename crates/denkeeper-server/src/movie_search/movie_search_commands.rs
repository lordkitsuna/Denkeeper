//! Radarr's automatic movie search commands (`MoviesSearchService`; D139,
//! the missing movies' D140, the cutoff unmet ones' D141):
//! search each movie's indexers, judge, and process the decisions.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use denkeeper_db::commands::{Command, CommandError, HandlerResult, Trigger};
use denkeeper_db::movies::{self, MovieRow};
use denkeeper_db::sqlx::PgPool;
use denkeeper_profiles::movie_profiles::as_quality_model;
use denkeeper_profiles::quality_profile::QualityProfile;
use serde::Deserialize;

use crate::movie_search::movie_decision::stored_quality;
use crate::movie_search::movie_process::process_movie_decisions;
use crate::movie_search::movie_release_search::{
    MovieBulk, MovieQueue, load_movie_in, movie_facts, movie_profile, search_movie_in,
};
use crate::movie_search::movie_version_search::{
    movies_with_wanted_versions, process_versions, search_context,
};
use crate::search::grab::ReleaseSource;
use crate::search::release_specs::Mode;

fn database(error: denkeeper_db::sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

/// `MoviesSearchCommand`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MoviesSearchArguments {
    movie_ids: Vec<i32>,
}

/// `MoviesSearchCommand`: the movies asked for, monitored and available
/// ones only unless a user started it, least recently searched first.
///
/// # Errors
/// Invalid arguments or a database error.
pub async fn movies_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments: MoviesSearchArguments =
        denkeeper_api::case_insensitive::from_value(command.body.clone()).map_err(|error| {
            CommandError::new(format!("Invalid MoviesSearch arguments: {error}"))
        })?;
    let user_invoked = command.trigger == Trigger::Manual;
    let now = Utc::now();
    let movies: Vec<MovieRow> = movies::movies(pool)
        .await
        .map_err(database)?
        .into_iter()
        .filter(|row| arguments.movie_ids.contains(&row.id))
        .filter(|row| user_invoked || (row.monitored && movie_facts(row).is_available(0, now)))
        .collect();
    let searched = movies.len();
    let grabbed = search_movies(pool, movies, user_invoked, &HashSet::new()).await?;
    Ok(Some(format!(
        "Completed search for {searched} movies. {grabbed} reports downloaded."
    )))
}

/// The movies with a download of their main version in the queue: one
/// for an extra version doesn't stop the main version's search (D192).
async fn queued_movies(pool: &PgPool) -> Result<Vec<i32>, CommandError> {
    Ok(MovieQueue::load(pool)
        .await
        .map_err(database)?
        .main_movies())
}

/// `MissingMoviesSearchCommand`: monitored movies of a known year without
/// a file and not in the queue. Its `filterKey` and `filterValue` are
/// unused, as in Radarr.
///
/// # Errors
/// A database error.
pub async fn missing_movies_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let queued = queued_movies(pool).await?;
    let mut movies: Vec<MovieRow> = movies_without_files(pool, true)
        .await
        .map_err(database)?
        .into_iter()
        .filter(|row| !queued.contains(&row.id))
        .collect();
    let versions_only = with_wanted_versions(pool, &mut movies, false).await?;
    movies.sort_by_key(|row| row.id);
    let searched = movies.len();
    let grabbed = search_movies(
        pool,
        movies,
        command.trigger == Trigger::Manual,
        &versions_only,
    )
    .await?;
    Ok(Some(format!(
        "Completed search for {searched} movies. {grabbed} reports downloaded."
    )))
}

/// `CutoffUnmetMoviesSearchCommand` (Radarr's `MovieCutoffService`):
/// monitored movies whose file's quality is below their profile's cutoff
/// (the first allowed quality when upgrades are off), not in the queue.
///
/// # Errors
/// A database error.
pub async fn cutoff_unmet_movies_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let queued = queued_movies(pool).await?;
    let mut movies: Vec<MovieRow> = movies_below_cutoff(pool, true)
        .await
        .map_err(database)?
        .into_iter()
        .filter(|row| !queued.contains(&row.id))
        .collect();
    let versions_only = with_wanted_versions(pool, &mut movies, true).await?;
    movies.sort_by_key(|row| row.id);
    let searched = movies.len();
    let grabbed = search_movies(
        pool,
        movies,
        command.trigger == Trigger::Manual,
        &versions_only,
    )
    .await?;
    Ok(Some(format!(
        "Completed search for {searched} movies. {grabbed} reports downloaded."
    )))
}

/// Radarr's `MoviesWithoutFiles`: the movies of a known year without a
/// file, monitored or not as asked (Wanted > Missing and its search).
///
/// # Errors
/// A database error.
pub(crate) async fn movies_without_files(
    pool: &PgPool,
    monitored: bool,
) -> Result<Vec<MovieRow>, denkeeper_db::sqlx::Error> {
    Ok(movies::movies_by_file(pool, monitored, false)
        .await?
        .into_iter()
        .filter(|row| row.year > 0)
        .collect())
}

/// Radarr's `MovieCutoffService.MoviesWhereCutoffUnmet`: the movies,
/// monitored or not as asked, whose file's quality is below their
/// profile's cutoff (the first allowed quality when upgrades are off).
///
/// # Errors
/// A database error.
pub(crate) async fn movies_below_cutoff(
    pool: &PgPool,
    monitored: bool,
) -> Result<Vec<MovieRow>, denkeeper_db::sqlx::Error> {
    let definitions = movies::movie_quality_definitions(pool).await?;
    let profiles: Vec<QualityProfile> = movies::movie_quality_profiles(pool)
        .await?
        .iter()
        .map(|profile| movie_profile(profile, &definitions))
        .collect();
    let mut files = std::collections::HashMap::new();
    for file in movies::movie_files(pool, None, None).await? {
        // The first of a movie's, as `find` took.
        files.entry(file.movie_id).or_insert(file);
    }
    Ok(movies::movies_by_file(pool, monitored, true)
        .await?
        .into_iter()
        .filter(|row| {
            let Some(file) = files.get(&row.id) else {
                return false;
            };
            let Some(profile) = profiles
                .iter()
                .find(|profile| profile.id == row.quality_profile_id)
            else {
                return false;
            };
            // The quality alone, as Radarr's query reads it.
            let quality = stored_quality(file.quality_id, 1, 0, false);
            profile.quality_cutoff_not_met(&as_quality_model(&quality), None)
        })
        .collect())
}

/// Adds to `movies` those wanted only for their extra versions (D186):
/// missing ones, or with `cutoff` below their cutoff. Returns their ids,
/// whose main version the search then leaves alone.
async fn with_wanted_versions(
    pool: &PgPool,
    movies: &mut Vec<MovieRow>,
    cutoff: bool,
) -> Result<HashSet<i32>, CommandError> {
    let wanted = movies_with_wanted_versions(pool, cutoff)
        .await
        .map_err(database)?;
    let extra: Vec<i32> = wanted
        .into_iter()
        .filter(|id| !movies.iter().any(|row| row.id == *id))
        .collect();
    if extra.is_empty() {
        return Ok(HashSet::new());
    }
    movies.extend(
        movies::movies_by_ids(pool, &extra)
            .await
            .map_err(database)?,
    );
    Ok(extra.into_iter().collect())
}

/// Radarr's `SearchForBulkMovies`: each movie in turn, least recently
/// searched first (a stable sort: ties keep the caller's order); a failed
/// search is logged and skipped. The same releases are then judged for
/// each monitored extra version (D186); `versions_only` names movies
/// searched for their versions alone. The grabs.
async fn search_movies(
    pool: &PgPool,
    mut movies: Vec<MovieRow>,
    user_invoked: bool,
    versions_only: &HashSet<i32>,
) -> Result<usize, CommandError> {
    movies.sort_by_key(|row| row.last_search_time.unwrap_or(DateTime::<Utc>::MIN_UTC));
    let source = if user_invoked {
        ReleaseSource::UserInvokedSearch
    } else {
        ReleaseSource::Search
    };
    let mode = Mode::Search {
        monitored_only: !user_invoked,
        user_invoked,
    };
    let mut grabbed = 0;
    // Profiles, formats, settings and the library's identities once for
    // all the movies, not per movie.
    let mut bulk = MovieBulk::load(pool).await.map_err(database)?;
    let mut first = true;
    for row in movies {
        // The queue as it is now, once per movie for its judge and its
        // versions' (D192): this search, and others, grab meanwhile.
        if !first {
            bulk.shared.reload_queue(pool).await.map_err(database)?;
        }
        first = false;
        let (movie_id, title) = (row.id, row.title);
        let Some(movie) = load_movie_in(pool, row.id, &bulk.shared)
            .await
            .map_err(database)?
        else {
            continue;
        };
        let (decisions, judges) = match search_movie_in(pool, movie, mode, &bulk).await {
            Ok(found) => found,
            Err(error) => {
                tracing::error!(movie = %title, %error, "unable to search for movie");
                continue;
            }
        };
        // The searched movie's releases, for its versions.
        let for_versions: Vec<_> = decisions
            .iter()
            .filter(|decision| decision.movie_id == Some(movie_id))
            .cloned()
            .collect();
        let mut grabbed_guids = HashSet::new();
        if !versions_only.contains(&movie_id) {
            let processed = process_movie_decisions(pool, decisions, &judges, source, None)
                .await
                .map_err(database)?;
            grabbed += processed.grabbed;
            grabbed_guids = processed.grabbed_guids;
        }
        let context = search_context(movie_id, mode, &bulk);
        grabbed += process_versions(
            pool,
            &for_versions,
            &context,
            &bulk.shared,
            &mut grabbed_guids,
            source,
            None,
        )
        .await
        .map_err(database)?;
    }
    Ok(grabbed)
}

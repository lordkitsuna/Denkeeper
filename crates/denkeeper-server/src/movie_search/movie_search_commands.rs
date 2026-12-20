//! Radarr's automatic movie search commands (`MoviesSearchService`; D139,
//! the missing movies' D140):
//! search each movie's indexers, judge, and process the decisions.

use chrono::{DateTime, Utc};
use denkeeper_db::commands::{Command, CommandError, HandlerResult, Trigger};
use denkeeper_db::downloads;
use denkeeper_db::movies::{self, MovieRow};
use denkeeper_db::sqlx::PgPool;
use serde::Deserialize;

use crate::movie_search::movie_process::process_movie_decisions;
use crate::movie_search::movie_release_search::{load_movie, movie_facts, search_movie};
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
    let grabbed = search_movies(pool, movies, user_invoked).await?;
    Ok(Some(format!(
        "Completed search for {searched} movies. {grabbed} reports downloaded."
    )))
}

/// `MissingMoviesSearchCommand`: monitored movies of a known year without
/// a file and not in the queue. Its `filterKey` and `filterValue` are
/// unused, as in Radarr. Until movies have files (17h) every movie lacks
/// one.
///
/// # Errors
/// A database error.
pub async fn missing_movies_search(pool: &PgPool, command: &Command) -> HandlerResult {
    let queued: Vec<i32> = downloads::movie_queue_downloads(pool)
        .await
        .map_err(database)?
        .into_iter()
        .filter_map(|row| row.movie_id)
        .collect();
    let mut movies: Vec<MovieRow> = movies::movies(pool)
        .await
        .map_err(database)?
        .into_iter()
        .filter(|row| row.monitored && row.year > 0 && !queued.contains(&row.id))
        .collect();
    movies.sort_by_key(|row| row.id);
    let searched = movies.len();
    let grabbed = search_movies(pool, movies, command.trigger == Trigger::Manual).await?;
    Ok(Some(format!(
        "Completed search for {searched} movies. {grabbed} reports downloaded."
    )))
}

/// Radarr's `SearchForBulkMovies`: each movie in turn, least recently
/// searched first (a stable sort: ties keep the caller's order); a failed
/// search is logged and skipped. The grabs.
async fn search_movies(
    pool: &PgPool,
    mut movies: Vec<MovieRow>,
    user_invoked: bool,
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
    for row in movies {
        let title = row.title;
        let Some(movie) = load_movie(pool, row.id).await.map_err(database)? else {
            continue;
        };
        let (decisions, judges) = match search_movie(pool, movie, mode).await {
            Ok(found) => found,
            Err(error) => {
                tracing::error!(movie = %title, %error, "unable to search for movie");
                continue;
            }
        };
        let processed = process_movie_decisions(pool, decisions, &judges, source, None)
            .await
            .map_err(database)?;
        grabbed += processed.grabbed;
    }
    Ok(grabbed)
}

//! Radarr's automatic movie search commands (`MoviesSearchService`; D139):
//! search each movie's indexers, judge, and process the decisions.

use chrono::{DateTime, Utc};
use denkeeper_db::commands::{Command, CommandError, HandlerResult, Trigger};
use denkeeper_db::sqlx::PgPool;
use serde::Deserialize;

use crate::movie_search::movie_process::process_movie_decisions;
use crate::movie_search::movie_release_search::{LoadedMovie, load_movie, search_movie};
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
    let mut movies: Vec<LoadedMovie> = Vec::new();
    let mut ids = arguments.movie_ids;
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        if let Some(movie) = load_movie(pool, id).await.map_err(database)?
            && (user_invoked
                || (movie.judge.movie.monitored && movie.judge.movie.is_available(0, now)))
        {
            movies.push(movie);
        }
    }
    let searched = movies.len();
    let grabbed = search_movies(pool, movies, user_invoked).await?;
    Ok(Some(format!(
        "Completed search for {searched} movies. {grabbed} reports downloaded."
    )))
}

/// Radarr's `SearchForBulkMovies`: each movie in turn, least recently
/// searched first; a failed search is logged and skipped. The grabs.
async fn search_movies(
    pool: &PgPool,
    mut movies: Vec<LoadedMovie>,
    user_invoked: bool,
) -> Result<usize, CommandError> {
    movies.sort_by_key(|movie| {
        movie
            .row
            .last_search_time
            .unwrap_or(DateTime::<Utc>::MIN_UTC)
    });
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
    for movie in movies {
        let title = movie.row.title.clone();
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

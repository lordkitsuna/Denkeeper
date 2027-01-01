//! The movies' commands (Radarr's `RefreshMovieCommand`,
//! `RefreshCollectionsCommand`, `RescanMovieCommand`, `RenameMovieCommand`,
//! `MoveMovieCommand` and `DownloadedMoviesScanCommand`): their
//! registration and the refresh, rescan and rename handlers, with what a
//! refresh does after it (tags, collections, covers, the add's search).

use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Command, CommandError, HandlerResult, Registry};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::tmdb::TmdbClient;
use serde::Deserialize;
use serde_json::Value;

use crate::commands::{CommandContext, DISK, DISK_LONG_RUNNING, LONG_RUNNING, NO_TMDB_KEY};
use crate::folders::Folders;

/// The movies' refresh, collections, rescan, rename, move and download
/// scan.
pub(crate) fn register(registry: &mut Registry, context: &CommandContext) {
    // Radarr's `RefreshMovieCommand` (D101): `movieIds`, or every movie.
    context.register(
        registry,
        command_names::REFRESH_MOVIE,
        LONG_RUNNING,
        |context, command| async move {
            refresh_movies(
                &context.pool,
                &context.folders,
                context.tmdb.as_deref(),
                &command,
            )
            .await
        },
    );
    // Radarr's `RefreshCollectionsCommand` (D157).
    context.register(
        registry,
        command_names::REFRESH_COLLECTIONS,
        LONG_RUNNING,
        |context, command| async move {
            crate::movie_collections::refresh_collections(
                &context.pool,
                context.tmdb.as_deref(),
                &command,
            )
            .await
        },
    );
    // Radarr's `RescanMovieCommand` (D144).
    context.register(
        registry,
        command_names::RESCAN_MOVIE,
        LONG_RUNNING,
        |context, command| async move {
            rescan_movies(&context.pool, &context.folders, &command).await
        },
    );
    // Radarr's `RenameMovieCommand` (D143); its `RenameFilesCommand` is
    // the shows' `RenameFiles` with a `movieId`.
    context.register(
        registry,
        command_names::RENAME_MOVIE,
        DISK,
        |context, command| async move { rename_movie(&context.pool, &command).await },
    );
    // Radarr's `MoveMovieCommand`, queued by a movie PUT with
    // `moveFiles=true` (D145).
    context.register(
        registry,
        command_names::MOVE_MOVIE,
        DISK,
        |context, command| async move {
            crate::import::series_folder::move_movie(&context.pool, &command).await
        },
    );
    // Radarr's `DownloadedMoviesScanCommand` (D151), as scripts send it.
    context.register(
        registry,
        command_names::DOWNLOADED_MOVIES_SCAN,
        DISK_LONG_RUNNING,
        |context, command| async move {
            crate::import::movie_manual_import::run_downloaded_movies_scan(
                &context.pool,
                &context.folders,
                &command,
            )
            .await
        },
    );
}

/// `RefreshMovieCommand`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshMovieArguments {
    #[serde(default)]
    movie_ids: Vec<i32>,
    /// Radarr's `IsNewMovie`: a new movie's folder is always scanned.
    #[serde(default)]
    is_new_movie: bool,
}

/// Refreshes the movies named, or every movie; one failing doesn't stop
/// the others, and the command fails at the end naming them. Covers are
/// kept in `folders`.
async fn refresh_movies(
    pool: &PgPool,
    folders: &Folders,
    tmdb: Option<&TmdbClient>,
    command: &Command,
) -> HandlerResult {
    let Some(tmdb) = tmdb else {
        return Err(CommandError::new(NO_TMDB_KEY.to_owned()));
    };
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RefreshMovieArguments>(command.body.clone())
            .map_err(|error| {
                CommandError::new(format!("Invalid RefreshMovie arguments: {error}"))
            })?;
    let mut ids = arguments.movie_ids;
    // Every movie: a user's refresh fetches all, a scheduled one those
    // Radarr's `ShouldRefreshMovie` picks; the rest are scanned as after a
    // refresh (D156).
    if ids.is_empty() {
        let now = chrono::Utc::now();
        let mut skipped = Vec::new();
        for movie in denkeeper_db::movies::movies(pool)
            .await
            .map_err(|error| CommandError::new(format!("Could not list movies: {error}")))?
        {
            if command.trigger == commands::Trigger::Manual
                || crate::refresh_rules::should_refresh_movie(&movie, now)
            {
                ids.push(movie.id);
            } else {
                skipped.push(movie.id);
            }
        }
        let rescan = crate::media_settings::media_management(pool)
            .await
            .is_ok_and(|media| {
                crate::commands::rescan_after_refresh(&media.rescan_after_refresh, command.trigger)
            });
        // Radarr's `UpdateTags` for the movies not refreshed too.
        if let Err(error) = crate::auto_tagging::apply::apply_movie_auto_tags(pool, &skipped).await
        {
            tracing::warn!(%error, "auto tags not applied");
        }
        for id in skipped.iter().filter(|_| rescan) {
            if let Err(error) = scan_movie_locked(pool, folders, *id).await {
                tracing::warn!(movie_id = id, %error, "movie rescan failed");
            }
        }
    }
    // Radarr's `CertificationCountry` (D155).
    let country = denkeeper_db::movies::movie_certification_country(pool)
        .await
        .map_err(|error| CommandError::new(format!("Database error: {error}")))?;
    let mut failures = Vec::new();
    for id in &ids {
        let refreshed = denkeeper_metadata::refresh_movie(pool, tmdb, *id, &country).await;
        // Radarr's `UpdateTags` after a refresh, failed or not, but not
        // for a new movie: its add did (D173).
        if !arguments.is_new_movie
            && let Err(error) =
                crate::auto_tagging::apply::apply_movie_auto_tags(pool, &[*id]).await
        {
            tracing::warn!(movie_id = id, %error, "auto tags not applied");
        }
        if let Err(error) = refreshed {
            tracing::warn!(movie_id = id, %error, "movie refresh failed");
            failures.push(format!("movie {id}: {error}"));
        } else if let Ok(Some(movie)) = denkeeper_db::movies::movie(pool, *id).await {
            // Radarr's `AddMovieCollection` in `RefreshMovieInfo` (D157).
            if let Err(error) =
                crate::movie_collections::ensure_movie_collection(pool, tmdb, &movie).await
            {
                tracing::warn!(movie_id = id, %error, "movie collection not kept");
            }
            // Radarr's `MediaCoverService` on `MovieUpdatedEvent` (D147).
            let root = crate::media_cover::movie_root(folders.covers());
            let written = crate::media_cover::ensure_covers(tmdb, &root, *id, &movie.images).await;
            // Radarr's `CreateAfterMediaCoverUpdate` (D149).
            if written > 0
                && let Err(error) =
                    crate::metadata_files::write_movie_images(pool, folders, *id).await
            {
                tracing::warn!(movie_id = id, %error, "movie metadata images not written");
            }
        }
        // Radarr's `RescanMovie` after each refresh, by the setting (D144).
        let rescan = arguments.is_new_movie
            || crate::media_settings::media_management(pool)
                .await
                .is_ok_and(|media| {
                    crate::commands::rescan_after_refresh(
                        &media.rescan_after_refresh,
                        command.trigger,
                    )
                });
        if rescan && let Err(error) = scan_movie_locked(pool, folders, *id).await {
            tracing::warn!(movie_id = id, %error, "movie rescan failed");
            continue;
        }
        // Radarr's `MovieScannedHandler`, scanned or not (D153).
        if let Err(error) = finish_movie_add(pool, *id).await {
            tracing::warn!(movie_id = id, %error, "post-add actions not queued");
        }
    }
    if failures.is_empty() {
        Ok(Some(format!("Refreshed {} movies", ids.len())))
    } else {
        Err(CommandError::new(format!(
            "Refresh failed for {}",
            failures.join("; ")
        )))
    }
}

/// Radarr's `MovieScannedHandler.HandleScanEvents` for a new movie: with
/// `searchForMovie`, `MoviesSearch` for it; the add options are cleared
/// in the same transaction, so this happens once. `true` when a search
/// was queued. (`movieAndCollection` monitoring waits for collections.)
async fn finish_movie_add(pool: &PgPool, id: i32) -> Result<bool, denkeeper_db::sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let Some(options) = denkeeper_db::movies::take_movie_add_options(&mut transaction, id).await?
    else {
        return Ok(false);
    };
    let search = search_for_movie(&options);
    if search {
        commands::push_in(
            &mut transaction,
            &crate::commands::follow_up(
                command_names::MOVIES_SEARCH,
                serde_json::json!({"movieIds": [id]}),
            ),
        )
        .await?;
    }
    transaction.commit().await?;
    tracing::info!(
        movie_id = id,
        search,
        "recently added movie: post-add actions done"
    );
    Ok(search)
}

/// `searchForMovie` in stored add options, in any letter case.
fn search_for_movie(options: &Value) -> bool {
    options.as_object().is_some_and(|options| {
        options
            .iter()
            .any(|(key, value)| key.eq_ignore_ascii_case("searchForMovie") && *value == true)
    })
}

/// A refresh's scan of one movie, holding the disk lock for it: a
/// refresh isn't a disk command, and its scan beside a move or rename
/// half done would forget a file it can't see at its recorded place
/// (D182). Not for a handler that holds the lock already.
async fn scan_movie_locked(
    pool: &PgPool,
    folders: &Folders,
    movie_id: i32,
) -> Result<crate::import::movie_disk_scan::MovieScanResult, denkeeper_db::sqlx::Error> {
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    crate::import::movie_disk_scan::scan_movie(pool, folders, movie_id).await
}

/// `RescanMovieCommand`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RescanMovieArguments {
    movie_id: Option<i32>,
}

/// Radarr's `RescanMovieCommand` (D144): one movie, or every movie; the
/// metadata files' images come from `folders`' covers.
async fn rescan_movies(pool: &PgPool, folders: &Folders, command: &Command) -> HandlerResult {
    let database =
        |error: denkeeper_db::sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RescanMovieArguments>(command.body.clone())
            .map_err(|error| CommandError::new(format!("Invalid RescanMovie arguments: {error}")))?;
    let ids = match arguments.movie_id {
        Some(id) => vec![id],
        None => denkeeper_db::movies::movies(pool)
            .await
            .map_err(database)?
            .iter()
            .map(|movie| movie.id)
            .collect(),
    };
    let (mut added, mut removed) = (0, 0);
    let mut refused: Vec<String> = Vec::new();
    // One movie failing doesn't stop the others; the command fails at the
    // end if any did, naming them.
    let mut failures = Vec::new();
    for id in ids {
        // Not beside a rename or move half done (D181); one movie at a
        // time (D267).
        match scan_movie_locked(pool, folders, id).await {
            Ok(result) => {
                added += result.added;
                removed += result.removed;
                refused.extend(result.refused);
            }
            Err(error) => {
                tracing::warn!(movie_id = id, %error, "movie rescan failed");
                failures.push(format!("movie {id}: {error}"));
            }
        }
    }
    if !failures.is_empty() {
        return Err(CommandError::new(format!(
            "Rescan failed for {}",
            failures.join("; ")
        )));
    }
    Ok(Some(rescan_message(added, removed, &refused)))
}

/// How many files a rescan found and removed, and the first few it
/// didn't take with why, so "0 file(s) found" says what was passed over.
fn rescan_message(added: usize, removed: usize, refused: &[String]) -> String {
    const NAMED: usize = 3;
    let mut message = format!("{added} file(s) found, {removed} removed");
    if !refused.is_empty() {
        message.push_str(&format!(
            "; {} not taken: {}",
            refused.len(),
            refused[..refused.len().min(NAMED)].join(", ")
        ));
        if refused.len() > NAMED {
            message.push_str(&format!(
                " and {} more (see the log)",
                refused.len() - NAMED
            ));
        }
    }
    message
}

/// `RenameMovieCommand`'s arguments.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameMovieArguments {
    #[serde(default)]
    movie_ids: Vec<i32>,
}

/// Radarr's `RenameMovieCommand` (D143); its message is the last movie's
/// count.
async fn rename_movie(pool: &PgPool, command: &Command) -> HandlerResult {
    let arguments =
        denkeeper_api::case_insensitive::from_value::<RenameMovieArguments>(command.body.clone())
            .map_err(|error| CommandError::new(format!("Invalid RenameMovie arguments: {error}")))?;
    let mut message = None;
    for id in arguments.movie_ids {
        let result = crate::import::movie_rename::rename_movie_files(pool, id, None)
            .await
            .map_err(|error| CommandError::new(format!("Database error: {error}")))?;
        if let Some(result) = result {
            message = Some(format!(
                "{} movie files renamed for {}",
                result.renamed, result.title
            ));
        }
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_search_after_an_add_is_read_in_any_letter_case() {
        assert!(
            search_for_movie(&json!({"searchForMovie": true})),
            "searchForMovie true asks for a search"
        );
        assert!(
            search_for_movie(&json!({"SearchForMovie": true})),
            "the flag is read in any letter case"
        );
        assert!(
            !search_for_movie(&json!({"searchForMovie": false})),
            "searchForMovie false asks for none"
        );
        assert!(
            !search_for_movie(&json!(null)),
            "a body without the flag asks for none"
        );
    }
    #[test]
    fn a_rescan_names_what_it_did_not_take() {
        assert_eq!(rescan_message(1, 0, &[]), "1 file(s) found, 0 removed");
        let refused: Vec<String> = (1..=5)
            .map(|index| format!("Reel {index}.mkv (Unable to parse file)"))
            .collect();
        assert_eq!(
            rescan_message(0, 0, &refused[..1]),
            "0 file(s) found, 0 removed; 1 not taken: Reel 1.mkv (Unable to parse file)"
        );
        assert_eq!(
            rescan_message(0, 0, &refused),
            "0 file(s) found, 0 removed; 5 not taken: Reel 1.mkv (Unable to parse file), \
             Reel 2.mkv (Unable to parse file), Reel 3.mkv (Unable to parse file) \
             and 2 more (see the log)"
        );
    }
}

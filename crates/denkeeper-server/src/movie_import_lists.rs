//! The movie list sync (Radarr's `ImportListSyncService` and
//! `FetchAndParseImportListService`; D161): each list due is fetched, its
//! movies matched to TMDB and stored; lists with automatic add add the
//! movies not in the library and not excluded, with the list's options;
//! after a sync of every list with no failure, Radarr's clean library
//! levels apply to the movies on no list.

use std::collections::HashSet;

use chrono::{Duration, Utc};
use denkeeper_db::commands::CommandError;
use denkeeper_db::commands::command_names;
use denkeeper_db::movies::{self, MovieImportListRow, MovieListItemRow};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_importlists::{
    ImportListError, MovieImportList, MovieListItem, TmdbPaging, TmdbPlan,
    find_movie_implementation,
};
use denkeeper_metadata::tmdb::{TmdbClient, TmdbError};
use denkeeper_provider::SettingsFailure;
use serde_json::{Value, json};

use crate::command_queue::queued;
use crate::folders::Folders;
use crate::import_lists::list_fetch;
use crate::movie_adding::{self, MovieAddChoices, MovieAddError, MovieFolder};

/// How long a listed movie's details stand before the sync fetches them
/// again (D162).
const METADATA_AGE: Duration = Duration::days(30);

/// How long TMDB's "no movie" for an item stands before it is asked again
/// (the sync runs every 5 minutes, as the shows' lists; D47).
const LOOKUP_RETRY: Duration = Duration::days(1);

/// What a sync did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MovieSyncOutcome {
    /// The movies the lists gave that TMDB knows, once each.
    pub found: usize,
    pub added: usize,
}

fn database(error: sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

/// A list's movie matched to TMDB, with the list it came from.
struct Found {
    list: MovieImportListRow,
    tmdb_id: i32,
    title: String,
}

/// Radarr's `MapMovieToTmdbMovie` for an item without a TMDB id: its
/// IMDb id through TMDB's find, else its title and year through TMDB's
/// search, first result. `None` when TMDB knows none.
async fn tmdb_match(tmdb: &TmdbClient, item: &MovieListItem) -> Result<Option<i32>, TmdbError> {
    if let Some(imdb) = item.imdb_id.as_deref().filter(|id| !id.trim().is_empty()) {
        return match tmdb.find(imdb.trim(), "imdb_id").await {
            Ok(found) => Ok(found
                .movie_results
                .first()
                .and_then(|movie| i32::try_from(movie.id).ok())),
            Err(TmdbError::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        };
    }
    if item.title.trim().is_empty() {
        return Ok(None);
    }
    let term = if item.year > 1900 {
        format!("{} {}", item.title, item.year)
    } else {
        item.title.clone()
    };
    let found = denkeeper_metadata::lookup_movies(tmdb, &term, "us").await?;
    Ok(found.first().map(|candidate| candidate.metadata.tmdb_id))
}

/// The same item stored from an earlier fetch of any list: by its IMDb
/// id, else by its title and year.
fn earlier<'a>(
    stored: &'a [MovieListItemRow],
    item: &MovieListItem,
) -> Option<&'a MovieListItemRow> {
    stored.iter().find(|old| match item.imdb_id.as_deref() {
        Some(imdb) if !imdb.trim().is_empty() => old.imdb_id.as_deref() == Some(imdb),
        _ => {
            old.imdb_id.is_none()
                && old.year == item.year
                && old.title.eq_ignore_ascii_case(&item.title)
        }
    })
}

/// An item as stored: the list's TMDB id, else a match stored earlier, or
/// TMDB asked (a miss kept a day). TMDB failing to answer is an error:
/// Radarr leaves the item unmatched, so its clean library takes the
/// movie for off every list and removes it; here the list's fetch fails
/// instead ([`fetch_list`]).
async fn store_item(
    tmdb: &TmdbClient,
    list_id: i32,
    item: &MovieListItem,
    stored: &[MovieListItemRow],
) -> Result<MovieListItemRow, TmdbError> {
    let mut row = MovieListItemRow {
        import_list_id: list_id,
        title: item.title.clone(),
        year: item.year.max(0),
        imdb_id: item.imdb_id.clone().filter(|id| !id.trim().is_empty()),
        tmdb_id: item.tmdb_id.max(0),
        tmdb_lookup_failed_at: None,
    };
    if row.tmdb_id > 0 {
        return Ok(row);
    }
    if let Some(old) = earlier(stored, item) {
        if old.tmdb_id > 0 {
            row.tmdb_id = old.tmdb_id;
            return Ok(row);
        }
        if old
            .tmdb_lookup_failed_at
            .is_some_and(|failed| failed + LOOKUP_RETRY > Utc::now())
        {
            row.tmdb_lookup_failed_at = old.tmdb_lookup_failed_at;
            return Ok(row);
        }
    }
    match tmdb_match(tmdb, item).await? {
        Some(id) => row.tmdb_id = id,
        None => {
            tracing::warn!(
                title = %item.title,
                "Couldn't map movie to a movie on The Movie DB. It will not be added"
            );
            row.tmdb_lookup_failed_at = Some(Utc::now());
        }
    }
    Ok(row)
}

/// One list's fetch: its items matched and stored, the list's status
/// recorded. `Ok(None)` when the list failed (it backs off): it couldn't
/// be read, or TMDB couldn't be asked about one of its items. Either way
/// its earlier items stay stored and the sync cleans nothing, so a movie
/// the list still names isn't taken for off it.
async fn fetch_list(
    pool: &PgPool,
    tmdb: &TmdbClient,
    row: &MovieImportListRow,
    stored: &[MovieListItemRow],
) -> Result<Option<Vec<MovieListItemRow>>, sqlx::Error> {
    let name = &row.definition.name;
    let fetched =
        match MovieImportList::new(&row.definition.implementation, &row.definition.settings) {
            Ok(list) => match list.tmdb_plan(Utc::now().date_naive()) {
                Some(plan) => fetch_tmdb_list(tmdb, &plan).await,
                None => list.fetch().await,
            },
            Err(error) => Err(error),
        };
    let items = match fetched {
        Ok(items) => items,
        Err(error) => {
            tracing::warn!(list = %name, %error, "Error during Import List Sync");
            movies::record_movie_list_failure(pool, row.id, list_fetch::failure(&error)).await?;
            return Ok(None);
        }
    };
    tracing::debug!(list = %name, count = items.len(), "movie import list fetched");
    let mut rows: Vec<MovieListItemRow> = Vec::with_capacity(items.len());
    for item in &items {
        let next = match store_item(tmdb, row.id, item, stored).await {
            Ok(next) => next,
            Err(error) => {
                tracing::warn!(
                    list = %name,
                    title = %item.title,
                    %error,
                    "Couldn't map movie to a movie on The Movie DB; the list's sync counts as failed, so the library isn't cleaned"
                );
                movies::record_movie_list_failure(
                    pool,
                    row.id,
                    list_fetch::failure(&list_error(error)),
                )
                .await?;
                return Ok(None);
            }
        };
        // Radarr keeps a movie once per list.
        if next.tmdb_id > 0 && rows.iter().any(|known| known.tmdb_id == next.tmdb_id) {
            continue;
        }
        rows.push(next);
    }
    movies::replace_movie_list_items(pool, row.id, &rows).await?;
    movies::record_movie_list_synced(pool, row.id).await?;
    Ok(Some(rows))
}

/// A TMDb list's error as the list's own, for its back-off (D165).
fn list_error(error: TmdbError) -> ImportListError {
    match error {
        TmdbError::Unauthorized => ImportListError::Status {
            status: 401,
            redirect: false,
        },
        TmdbError::NotFound(_) => ImportListError::Status {
            status: 404,
            redirect: false,
        },
        TmdbError::Status { status, .. } => ImportListError::Status {
            status,
            redirect: false,
        },
        TmdbError::Request { source, .. } | TmdbError::Setup(source) => {
            ImportListError::from(source)
        }
        TmdbError::Decode { source, .. } => ImportListError::Parse(source.to_string()),
    }
}

/// One of a TMDb list's pages; `None` asks without `page`.
async fn tmdb_page(
    tmdb: &TmdbClient,
    plan: &TmdbPlan,
    page: Option<u32>,
) -> Result<Value, ImportListError> {
    let number = page.map(|page| page.to_string());
    let mut query: Vec<(&str, &str)> = plan
        .query
        .iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect();
    if let Some(number) = &number {
        query.push(("page", number));
    }
    tmdb.get_json(&plan.path, &query).await.map_err(list_error)
}

/// A TMDb list's movies (D165): its plan's pages through TMDB, each read
/// as the list reads them. Any page failing fails the fetch, as
/// Radarr's.
async fn fetch_tmdb_list(
    tmdb: &TmdbClient,
    plan: &TmdbPlan,
) -> Result<Vec<MovieListItem>, ImportListError> {
    let mut items = Vec::new();
    match plan.paging {
        TmdbPaging::Single => items.extend(plan.parse(&tmdb_page(tmdb, plan, None).await?)),
        TmdbPaging::Pages(pages) => {
            for page in 1..=pages {
                items.extend(plan.parse(&tmdb_page(tmdb, plan, Some(page)).await?));
            }
        }
        TmdbPaging::AllPages => {
            let first = tmdb_page(tmdb, plan, Some(1)).await?;
            items.extend(plan.parse(&first));
            for page in 2..=TmdbPlan::total_pages(&first) {
                items.extend(plan.parse(&tmdb_page(tmdb, plan, Some(page)).await?));
            }
        }
    }
    Ok(items)
}

/// A TMDb list's test (D165): its first page read through TMDB.
pub(crate) async fn test_tmdb_list(
    tmdb: Option<&TmdbClient>,
    plan: &TmdbPlan,
) -> Vec<SettingsFailure> {
    let first = match tmdb {
        Some(tmdb) => {
            let page = (plan.paging != TmdbPaging::Single).then_some(1);
            tmdb_page(tmdb, plan, page)
                .await
                .map_err(|error| error.to_string())
        }
        None => Err("no TMDB API key is set ([metadata] tmdb_api_key)".to_owned()),
    };
    plan.test_failures(first)
}

/// Whether the list is fetched now: not backing off, and (unless `now`)
/// its minimum refresh interval passed since its last good fetch.
fn is_due(
    row: &MovieImportListRow,
    status: Option<&denkeeper_db::import_lists::ListStatus>,
    now: bool,
) -> Due {
    let Some(status) = status else {
        return Due::Yes;
    };
    if !status.available(Utc::now()) {
        return Due::BackingOff;
    }
    if now {
        return Due::Yes;
    }
    let minutes = find_movie_implementation(&row.definition.implementation)
        .map_or(0, |implementation| implementation.min_refresh_minutes);
    if status
        .last_info_sync
        .is_none_or(|last| last + Duration::minutes(minutes) <= Utc::now())
    {
        Due::Yes
    } else {
        Due::NotYet
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    Yes,
    NotYet,
    BackingOff,
}

/// Radarr's `MapMovieReports` keeping each listed movie's details for
/// discover (D162): fetched for the movies without them, or with old
/// ones; then the details of movies no list names are dropped. A TMDB
/// failure leaves a movie without new details.
async fn keep_metadata(pool: &PgPool, tmdb: &TmdbClient, ids: &[i32]) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    let fresh: HashSet<i32> = movies::movie_list_metadata(pool, ids)
        .await?
        .iter()
        .filter(|stored| stored.fetched_at + METADATA_AGE > now)
        .map(|stored| stored.metadata.tmdb_id)
        .collect();
    let country = movies::movie_certification_country(pool).await?;
    for &id in ids.iter().filter(|id| !fresh.contains(id)) {
        match tmdb.movie_details(i64::from(id)).await {
            Ok(details) => {
                let metadata = denkeeper_metadata::movie_metadata(&details, &country, now);
                movies::save_movie_list_metadata(pool, &metadata, now).await?;
            }
            Err(error) => {
                tracing::warn!(tmdb_id = id, %error, "listed movie's details not fetched")
            }
        }
    }
    movies::trim_movie_list_metadata(pool).await
}

/// Radarr's `ProcessMovieReport` for each movie: a list with automatic
/// add adds what isn't in the library or excluded, once, with its
/// options.
async fn add_found(
    pool: &PgPool,
    tmdb: &TmdbClient,
    found: &[Found],
) -> Result<usize, CommandError> {
    let library: HashSet<i32> = movies::movies(pool)
        .await
        .map_err(database)?
        .iter()
        .map(|movie| movie.tmdb_id)
        .collect();
    let excluded: HashSet<i32> = movies::movie_exclusions(pool)
        .await
        .map_err(database)?
        .iter()
        .map(|exclusion| exclusion.tmdb_id)
        .collect();
    let mut added = 0;
    for movie in found {
        let definition = &movie.list.definition;
        if !definition.enable_auto {
            continue;
        }
        if library.contains(&movie.tmdb_id) {
            tracing::debug!(tmdb_id = movie.tmdb_id, title = %movie.title, "Rejected, Movie Exists in DB");
            continue;
        }
        if excluded.contains(&movie.tmdb_id) {
            tracing::debug!(tmdb_id = movie.tmdb_id, title = %movie.title, "Rejected due to list exclusion");
            continue;
        }
        let monitored = definition.monitor != "none";
        let choices = MovieAddChoices {
            folder: MovieFolder::Root(definition.root_folder_path.clone()),
            monitored,
            minimum_availability: definition.minimum_availability.clone(),
            quality_profile_id: definition.quality_profile_id,
            tags: definition.tags.clone(),
            add_options: Some(json!({
                "monitor": definition.monitor,
                "searchForMovie": monitored && definition.search_on_add,
                "addMethod": "list",
            })),
        };
        let refresh = queued(command_names::REFRESH_MOVIE, Value::Null);
        match movie_adding::add_movie(pool, tmdb, movie.tmdb_id, &choices, refresh).await {
            Ok((movie_id, title)) => {
                added += 1;
                tracing::info!(list = %definition.name, movie_id, %title, "movie added from import list");
            }
            Err(MovieAddError::Exists) => {}
            Err(error) => tracing::warn!(
                list = %definition.name,
                tmdb_id = movie.tmdb_id,
                %error,
                "movie from import list not added"
            ),
        }
    }
    Ok(added)
}

/// Radarr's `CleanLibrary`: by the list sync level, each library movie on
/// no list (by TMDB id, or IMDb id) is logged, unmonitored, or removed
/// with or without its files.
async fn clean_library(pool: &PgPool, folders: &Folders) -> Result<(), CommandError> {
    let level = movies::movie_list_sync_level(pool)
        .await
        .map_err(database)?;
    if level == "disabled" {
        return Ok(());
    }
    let listed = movies::movie_list_items(pool, None)
        .await
        .map_err(database)?;
    for movie in movies::movies(pool).await.map_err(database)? {
        let on_a_list = listed.iter().any(|item| {
            (item.tmdb_id > 0 && item.tmdb_id == movie.tmdb_id)
                || item.imdb_id.as_deref().is_some_and(|imdb| {
                    !imdb.trim().is_empty() && movie.imdb_id.as_deref() == Some(imdb)
                })
        });
        if on_a_list {
            continue;
        }
        let title = &movie.title;
        match level.as_str() {
            "logOnly" => tracing::info!(
                %title,
                "was in your library, but not found in your lists --> You might want to unmonitor or remove it"
            ),
            "keepAndUnmonitor" => {
                if movie.monitored {
                    tracing::info!(
                        %title,
                        "was in your library, but not found in your lists --> Keeping in library but Unmonitoring it"
                    );
                    movies::set_movie_monitored(pool, movie.id, false)
                        .await
                        .map_err(database)?;
                }
            }
            "removeAndKeep" | "removeAndDelete" => {
                let delete_files = level == "removeAndDelete";
                tracing::info!(
                    %title,
                    delete_files,
                    "was in your library, but not found in your lists --> Removing from library"
                );
                // Planned (D178): the movie and its file's row stay, so
                // the library is as it was once the mode is off.
                let planned = crate::dry_run::Planned {
                    library: Some(denkeeper_profiles::Library::Movies),
                    kind: crate::dry_run::PlannedKind::RemoveFromLibrary,
                    subject: title,
                    source: &movie.path,
                    target: "",
                };
                if crate::dry_run::instead(pool, &planned).await {
                    continue;
                }
                crate::movie_removal::remove_movie(pool, folders, movie.id, delete_files, false)
                    .await
                    .map_err(database)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Radarr's `ImportListSyncCommand` for the movie lists: the list
/// `definition_id` names now (Radarr's `SyncList`: enabled, with valid
/// settings), else every enabled list due (`SyncAll`, which cleans the
/// library after a sync where no list failed). `None` when no list was
/// asked.
///
/// # Errors
/// The database's.
pub async fn sync_movie_lists(
    pool: &PgPool,
    folders: &Folders,
    tmdb: &TmdbClient,
    definition_id: Option<i32>,
) -> Result<Option<MovieSyncOutcome>, CommandError> {
    let lists = movies::movie_import_lists(pool).await.map_err(database)?;
    let chosen: Vec<&MovieImportListRow> = lists
        .iter()
        .filter(|row| row.definition.enabled)
        .filter(|row| definition_id.is_none_or(|id| row.id == id))
        .filter(|row| {
            definition_id.is_none()
                || find_movie_implementation(&row.definition.implementation)
                    .is_some_and(|found| found.validate(&row.definition.settings).is_empty())
        })
        .collect();
    if chosen.is_empty() {
        return Ok(None);
    }
    let statuses = movies::movie_list_statuses(pool).await.map_err(database)?;
    let stored = movies::movie_list_items(pool, None)
        .await
        .map_err(database)?;
    let mut any_failure = false;
    let mut synced = 0;
    let mut found: Vec<Found> = Vec::new();
    for row in chosen {
        let status = statuses
            .iter()
            .find(|status| status.import_list_id == row.id);
        match is_due(row, status, definition_id.is_some()) {
            Due::Yes => {}
            Due::NotYet => continue,
            Due::BackingOff => {
                // Radarr: a list down means no clean.
                any_failure = true;
                continue;
            }
        }
        let Some(rows) = fetch_list(pool, tmdb, row, &stored)
            .await
            .map_err(database)?
        else {
            any_failure = true;
            continue;
        };
        synced += 1;
        for item in rows.into_iter().filter(|item| item.tmdb_id > 0) {
            // The first list with a movie gives its options.
            if !found.iter().any(|known| known.tmdb_id == item.tmdb_id) {
                found.push(Found {
                    list: row.clone(),
                    tmdb_id: item.tmdb_id,
                    title: item.title,
                });
            }
        }
    }
    if definition_id.is_none() && synced == 0 {
        return Ok(Some(MovieSyncOutcome::default()));
    }
    let ids: Vec<i32> = found.iter().map(|movie| movie.tmdb_id).collect();
    keep_metadata(pool, tmdb, &ids).await.map_err(database)?;
    if definition_id.is_none() && !any_failure {
        clean_library(pool, folders).await?;
    }
    let added = add_found(pool, tmdb, &found).await?;
    Ok(Some(MovieSyncOutcome {
        found: found.len(),
        added,
    }))
}

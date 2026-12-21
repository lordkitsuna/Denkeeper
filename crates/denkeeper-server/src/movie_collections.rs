//! Radarr's movie collections (D157): a collection kept once a library
//! movie in it is refreshed, `RefreshCollections` fetching them again,
//! and monitored collections adding their missing movies (D158).

use chrono::{DateTime, TimeDelta, Utc};
use denkeeper_db::commands::{
    self, Command, CommandError, CommandFlags, HandlerResult, NewCommand, Priority, Trigger,
};
use denkeeper_db::library;
use denkeeper_db::movies::{self, CollectionSettings, MovieCollectionRow, MovieRow};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_metadata::tmdb::{TmdbClient, TmdbError};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::disk;
use crate::movie_adding::{self, MovieAddChoices, MovieFolder};

/// Why a collection wasn't kept or fetched.
#[derive(Debug, thiserror::Error)]
pub enum CollectionError {
    #[error(transparent)]
    Tmdb(#[from] TmdbError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Radarr's `AddMovieCollection` from `RefreshMovieInfo`: keeps the
/// collection `movie` belongs to unless it's kept already, with the
/// movie's profile, minimum availability, best root folder and tags;
/// monitored when added with `movieAndCollection`, searching on add with
/// `searchForMovie`. The new collection's id; `None` without a collection,
/// when kept, or when TMDB doesn't have it.
///
/// # Errors
/// TMDB's or the database's.
pub async fn ensure_movie_collection(
    pool: &PgPool,
    tmdb: &TmdbClient,
    movie: &MovieRow,
) -> Result<Option<i32>, CollectionError> {
    let Some(tmdb_id) = movie.collection_tmdb_id else {
        return Ok(None);
    };
    if movies::movie_collection_id(pool, tmdb_id).await?.is_some() {
        return Ok(None);
    }
    let Some(info) = denkeeper_metadata::fetch_collection(tmdb, tmdb_id).await? else {
        tracing::warn!(tmdb_id, "collection not on TMDB; not kept");
        return Ok(None);
    };
    let roots = library::movie_root_folders(pool).await?;
    let path = disk::clean_path(&movie.path);
    let root_folder_path = roots
        .iter()
        .filter(|root| disk::is_parent_path(&root.path, &path))
        .max_by_key(|root| root.path.len())
        .map(|root| root.path.clone())
        .or_else(|| {
            std::path::Path::new(&path)
                .parent()
                .map(|parent| parent.display().to_string())
        })
        .unwrap_or_default();
    let options = movie.add_options.as_ref();
    let settings = CollectionSettings {
        monitored: option(options, "monitor")
            .and_then(Value::as_str)
            .is_some_and(|monitor| monitor.eq_ignore_ascii_case("movieAndCollection")),
        search_on_add: option(options, "searchForMovie").is_some_and(|search| *search == true),
        quality_profile_id: movie.quality_profile_id,
        minimum_availability: movie.minimum_availability.clone(),
        root_folder_path,
        tags: movie.tags.clone(),
    };
    let added = movies::add_movie_collection(pool, &info, &settings).await?;
    if let Some(id) = added {
        tracing::info!(collection_id = id, tmdb_id, title = %info.title, "collection added");
        // Radarr's `MovieCollectionAddedHandler`; only a monitored
        // collection has anything to sync, its movies being stored (D158).
        if settings.monitored {
            commands::push(
                pool,
                &queued("RefreshCollections", json!({"collectionIds": [id]})),
            )
            .await?;
        }
    }
    Ok(added)
}

/// A command queued after a handler's own work, as upstream's event
/// handlers push one.
pub(crate) fn queued(name: &str, body: Value) -> NewCommand {
    NewCommand {
        name: name.to_owned(),
        body,
        priority: Priority::Normal,
        trigger: Trigger::Unspecified,
        flags: CommandFlags {
            is_long_running: true,
            ..CommandFlags::default()
        },
        send_updates_to_client: false,
        update_scheduled_task: true,
        client_user_agent: None,
        max_attempts: 2,
        suppress_messages: false,
    }
}

/// Radarr's `SyncCollectionMovies`: a monitored collection's movies in
/// cinemas or released and not in the library are added with its
/// profile, root folder, minimum availability and tags, monitored,
/// searched for when it searches on add; excluded ones are left out
/// (D159). One that can't be added is logged and skipped, as Radarr's
/// `AddMovies` with `ignoreErrors`. The number added.
///
/// # Errors
/// The database's reading the collection's movies.
pub async fn sync_collection_movies(
    pool: &PgPool,
    tmdb: &TmdbClient,
    collection: &MovieCollectionRow,
) -> Result<usize, sqlx::Error> {
    if !collection.monitored {
        return Ok(0);
    }
    let parts = movies::movie_collection_parts(pool, &[collection.id]).await?;
    let choices = MovieAddChoices {
        folder: MovieFolder::Root(collection.root_folder_path.clone()),
        monitored: true,
        minimum_availability: collection.minimum_availability.clone(),
        quality_profile_id: collection.quality_profile_id,
        tags: collection.tags.clone(),
        add_options: Some(json!({
            "monitor": "movieOnly",
            "searchForMovie": collection.search_on_add,
            "addMethod": "collection",
        })),
    };
    let mut added = 0;
    for part in parts.iter().filter(|part| {
        part.movie_id.is_none()
            && !part.excluded
            && matches!(part.part.status.as_str(), "inCinemas" | "released")
    }) {
        let tmdb_id = part.part.tmdb_id;
        let refresh = queued("RefreshMovie", Value::Null);
        match movie_adding::add_movie(pool, tmdb, tmdb_id, &choices, refresh).await {
            Ok((movie_id, _)) => {
                added += 1;
                tracing::info!(
                    collection_id = collection.id,
                    movie_id,
                    "collection movie added"
                );
            }
            Err(error) => tracing::warn!(
                collection_id = collection.id,
                tmdb_id,
                %error,
                "collection movie not added"
            ),
        }
    }
    Ok(added)
}

/// An add option by name, in any letter case.
fn option<'a>(options: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    options?
        .as_object()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// Radarr's `ShouldRefresh` for a collection: never fetched, or over 15
/// days ago.
#[must_use]
pub fn should_refresh_collection(collection: &MovieCollectionRow, now: DateTime<Utc>) -> bool {
    collection
        .last_info_sync
        .is_none_or(|last| last < now - TimeDelta::days(15))
}

/// `RefreshCollectionsCommand`'s arguments, in any letter case.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshCollectionsArguments {
    #[serde(default)]
    collection_ids: Vec<i32>,
}

/// Radarr's `RefreshCollectionService`: the collections named, or every
/// one; those named, or a user asks for, or `ShouldRefresh` picks, are
/// fetched again (title, overview, images and movies from TMDB; one TMDB
/// no longer has is removed), then each monitored one adds its missing
/// movies. One failing doesn't stop the others; the command fails at the
/// end naming them.
pub async fn refresh_collections(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    command: &Command,
) -> HandlerResult {
    let Some(tmdb) = tmdb else {
        return Err(CommandError::new(crate::commands::NO_TMDB_KEY.to_owned()));
    };
    let arguments = denkeeper_api::case_insensitive::from_value::<RefreshCollectionsArguments>(
        command.body.clone(),
    )
    .map_err(|error| CommandError::new(format!("Invalid RefreshCollections arguments: {error}")))?;
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let named = !arguments.collection_ids.is_empty();
    let all = movies::movie_collections(pool, named.then_some(&arguments.collection_ids[..]))
        .await
        .map_err(database)?;
    let now = Utc::now();
    let mut refreshed = 0;
    let mut added = 0;
    let mut failures = Vec::new();
    for collection in all {
        let due = named
            || command.trigger == Trigger::Manual
            || should_refresh_collection(&collection, now);
        if due {
            match refresh_collection(pool, tmdb, &collection).await {
                Ok(true) => refreshed += 1,
                Ok(false) => continue,
                Err(error) => {
                    tracing::warn!(collection_id = collection.id, %error, "collection refresh failed");
                    failures.push(format!("{}: {error}", collection.title));
                    continue;
                }
            }
        }
        // Radarr's `SyncCollectionMovies`, refreshed or not (D158).
        match sync_collection_movies(pool, tmdb, &collection).await {
            Ok(count) => added += count,
            Err(error) => failures.push(format!("{}: {error}", collection.title)),
        }
    }
    if failures.is_empty() {
        Ok(Some(format!(
            "Refreshed {refreshed} collections, added {added} movies"
        )))
    } else {
        Err(CommandError::new(format!(
            "Refresh failed for {}",
            failures.join("; ")
        )))
    }
}

/// Radarr's `RefreshCollectionInfo` for one collection; `false` when
/// TMDB no longer has it and it was removed.
async fn refresh_collection(
    pool: &PgPool,
    tmdb: &TmdbClient,
    collection: &MovieCollectionRow,
) -> Result<bool, CollectionError> {
    match denkeeper_metadata::fetch_collection(tmdb, collection.tmdb_id).await? {
        Some(info) => {
            movies::update_movie_collection_info(pool, collection.id, &info).await?;
            tracing::debug!(collection_id = collection.id, "collection refreshed");
            Ok(true)
        }
        None => {
            movies::delete_movie_collection(pool, collection.id).await?;
            tracing::warn!(
                collection_id = collection.id,
                tmdb_id = collection.tmdb_id,
                "collection no longer on TMDB; removed"
            );
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn collections_are_fetched_again_after_15_days() {
        let now: DateTime<Utc> = "2026-12-20T00:00:00Z".parse().unwrap();
        let mut collection = MovieCollectionRow {
            id: 1,
            tmdb_id: 1,
            title: String::new(),
            clean_title: String::new(),
            sort_title: String::new(),
            overview: None,
            images: json!([]),
            monitored: false,
            quality_profile_id: 1,
            root_folder_path: String::new(),
            search_on_add: false,
            minimum_availability: "released".to_owned(),
            added: now,
            last_info_sync: None,
            tags: Vec::new(),
        };
        assert!(should_refresh_collection(&collection, now));
        collection.last_info_sync = Some(now - TimeDelta::days(14));
        assert!(!should_refresh_collection(&collection, now));
        collection.last_info_sync = Some(now - TimeDelta::days(16));
        assert!(should_refresh_collection(&collection, now));
    }

    #[test]
    fn add_options_are_read_in_any_case() {
        let options = json!({"Monitor": "MovieAndCollection", "searchforMovie": true});
        assert_eq!(
            option(Some(&options), "monitor").and_then(Value::as_str),
            Some("MovieAndCollection")
        );
        assert_eq!(option(Some(&options), "searchForMovie"), Some(&json!(true)));
        assert_eq!(option(None, "monitor"), None);
    }
}

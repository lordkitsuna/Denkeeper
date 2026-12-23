//! Applying the plan's library (D176, 17j2): collections with Radarr's
//! settings, then each movie added from TMDB with Radarr's settings (no
//! "movie added" notice: it was added long ago), its added date and its
//! file as Radarr recorded it, then the import list exclusions.
//!
//! Radarr's TMDB id can be stale (TMDB merges duplicates); when TMDB no
//! longer has it, the movie is found again by its IMDb id. A movie is one
//! unit: if adding it fails, the log says so and the next goes on. Its
//! refresh is queued, as for any added movie (D153): the worker runs it,
//! at the next start after a command-line import.

use denkeeper_db::movies::{self, CollectionSettings, NewMovieFile};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::tmdb::TmdbClient;
use serde_json::Value;

use super::radarr_model::{RadarrData, RadarrMovie, RadarrMovieFile};
use super::radarr_plan::RadarrPlan;
use super::radarr_run::RadarrIds;
use crate::disk;
use crate::movie_adding::{self, MovieAddChoices, MovieAddError, MovieFolder};
use crate::movie_collections::queued;
use crate::sonarr_import::apply_settings::ImportLog;
use crate::sonarr_import::dry_run::ImportError;
use crate::sonarr_import::import_plan::Action;

/// Adds the collections, movies and exclusions the plan creates. Without
/// TMDB no movie or collection can be added.
pub async fn apply_movie_library(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    data: &RadarrData,
    plan: &RadarrPlan,
    ids: &RadarrIds,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let fallback_profile = movies::movie_quality_profiles(pool)
        .await?
        .first()
        .map(|profile| (profile.id, profile.name.clone()));
    let profile_of =
        |radarr: i32, what: &str, log: &mut ImportLog| match ids.quality_profiles.get(&radarr) {
            Some(id) => Some(*id),
            None => {
                let (id, name) = fallback_profile.as_ref()?;
                log.done(format!(
                    "{what}: its quality profile wasn't imported; using {name}"
                ));
                Some(*id)
            }
        };
    let tags_of = |radarr: &[i32]| -> Vec<i32> {
        let mut tags: Vec<i32> = radarr
            .iter()
            .filter_map(|tag| ids.tags.get(tag).copied())
            .collect();
        tags.sort_unstable();
        tags.dedup();
        tags
    };

    let collections: Vec<_> = data
        .collections
        .iter()
        .zip(&plan.collections)
        .filter(|(_, item)| item.action != Action::Skip)
        .collect();
    let movies_to_add: Vec<_> = plan
        .movies
        .iter()
        .filter(|movie| movie.item.action == Action::Create)
        .collect();
    let tmdb = match tmdb {
        Some(tmdb) => Some(tmdb),
        None => {
            for (count, what) in [
                (movies_to_add.len(), "movies"),
                (collections.len(), "collections"),
            ] {
                if count > 0 {
                    log.failed(format!(
                        "{count} {what}: adding needs a TMDB key ([metadata] tmdb_api_key)"
                    ));
                }
            }
            None
        }
    };

    if let Some(tmdb) = tmdb {
        for (collection, item) in collections {
            let Some(quality_profile_id) =
                profile_of(collection.quality_profile_id, &item.name, log)
            else {
                log.failed(format!(
                    "collection {}: there is no quality profile",
                    item.name
                ));
                continue;
            };
            let settings = CollectionSettings {
                monitored: collection.monitored,
                search_on_add: collection.search_on_add,
                quality_profile_id,
                minimum_availability: collection.minimum_availability.to_owned(),
                root_folder_path: disk::clean_path(&collection.root_folder_path),
                tags: tags_of(&collection.tags),
            };
            match keep_collection(pool, tmdb, collection.tmdb_id, &settings).await {
                Ok(line) => log.done(format!("Collection {}: {line}", item.name)),
                Err(reason) => log.failed(format!("collection {}: {reason}", item.name)),
            }
        }

        for planned in movies_to_add {
            let Some(movie) = data
                .movies
                .iter()
                .find(|movie| movie.id == planned.radarr_id)
            else {
                continue;
            };
            let Some(quality_profile_id) =
                profile_of(movie.quality_profile_id, &planned.item.name, log)
            else {
                log.failed(format!(
                    "{}: there is no quality profile",
                    planned.item.name
                ));
                continue;
            };
            let choices = MovieAddChoices {
                folder: MovieFolder::Path(disk::clean_path(&movie.path)),
                monitored: movie.monitored,
                minimum_availability: movie.minimum_availability.to_owned(),
                quality_profile_id,
                tags: tags_of(&movie.tags),
                add_options: None,
            };
            let file = data
                .movie_files
                .iter()
                .filter(|file| file.movie_id == movie.id)
                .max_by_key(|file| file.id);
            match add_movie(pool, tmdb, movie, &choices, file, log).await {
                Ok(line) => log.done(format!("{}: {line}", planned.item.name)),
                Err(reason) => log.failed(format!("{}: {reason}", planned.item.name)),
            }
        }
    }

    let exclusions: Vec<(i32, String, i32)> = data
        .exclusions
        .iter()
        .zip(&plan.exclusions)
        .filter(|(_, item)| item.action == Action::Create)
        .map(|(exclusion, _)| {
            (
                exclusion.tmdb_id,
                exclusion.title.clone(),
                exclusion.year.max(0),
            )
        })
        .collect();
    if !exclusions.is_empty() {
        let mut connection = pool.acquire().await?;
        match movies::add_movie_exclusions(&mut connection, &exclusions).await {
            Ok(_) => log.done(format!(
                "Import list exclusions: {} added",
                exclusions.len()
            )),
            Err(error) => log.failed(format!("import list exclusions: {error}")),
        }
    }
    Ok(())
}

/// The collection from TMDB with Radarr's settings; one kept already (a
/// refresh may have added it meanwhile) takes Radarr's settings.
async fn keep_collection(
    pool: &PgPool,
    tmdb: &TmdbClient,
    tmdb_id: i32,
    settings: &CollectionSettings,
) -> Result<&'static str, String> {
    let database = |error: denkeeper_db::sqlx::Error| error.to_string();
    if movies::movie_collection_id(pool, tmdb_id)
        .await
        .map_err(database)?
        .is_none()
    {
        let info = denkeeper_metadata::fetch_collection(tmdb, tmdb_id)
            .await
            .map_err(|error| format!("TMDB: {error}"))?
            .ok_or_else(|| format!("TMDB has no collection {tmdb_id}"))?;
        if movies::add_movie_collection(pool, &info, settings)
            .await
            .map_err(database)?
            .is_some()
        {
            return Ok("added");
        }
    }
    let id = movies::movie_collection_id(pool, tmdb_id)
        .await
        .map_err(database)?
        .ok_or("it vanished while being kept")?;
    let mut connection = pool.acquire().await.map_err(database)?;
    movies::update_movie_collection(&mut connection, id, settings)
        .await
        .map_err(database)?;
    Ok("Radarr's settings applied")
}

/// Adds one movie, by Radarr's TMDB id or, when TMDB no longer has it,
/// the one its IMDb id finds; then its added date and file. The log line.
async fn add_movie(
    pool: &PgPool,
    tmdb: &TmdbClient,
    movie: &RadarrMovie,
    choices: &MovieAddChoices,
    file: Option<&RadarrMovieFile>,
    log: &mut ImportLog,
) -> Result<String, String> {
    let refresh = || queued("RefreshMovie", Value::Null);
    let added =
        match movie_adding::add_imported_movie(pool, tmdb, movie.tmdb_id, choices, refresh()).await
        {
            Err(MovieAddError::NotFound(_)) => {
                let found = find_again(pool, tmdb, movie).await.ok_or_else(|| {
                    format!(
                        "TMDB has no movie {}, and none with its IMDb id",
                        movie.tmdb_id
                    )
                })?;
                // A run before brought it under the id TMDB has now.
                if movies::movie_by_tmdb_id(pool, found)
                    .await
                    .map_err(|error| error.to_string())?
                    .is_some()
                {
                    return Ok(format!("already in Denkeeper as TMDB {found}"));
                }
                log.done(format!(
                    "{}: TMDB no longer has {}; using {found}, found by its IMDb id",
                    movie.title, movie.tmdb_id
                ));
                movie_adding::add_imported_movie(pool, tmdb, found, choices, refresh()).await
            }
            other => other,
        };
    let (movie_id, _) = added.map_err(|error| match error {
        MovieAddError::Exists => "already in Denkeeper".to_owned(),
        other => other.to_string(),
    })?;
    let database = |error: denkeeper_db::sqlx::Error| {
        format!("added, but its file or date couldn't be stored: {error}")
    };
    if let Some(added) = movie.added {
        movies::set_movie_added(pool, movie_id, added)
            .await
            .map_err(database)?;
    }
    let Some(file) = file else {
        return Ok("added".to_owned());
    };
    let Some(relative_path) = &file.relative_path else {
        return Ok("added; its file has no path in Radarr, a rescan finds it".to_owned());
    };
    let short = |value: i32| i16::try_from(value).unwrap_or(1);
    let mut connection = pool.acquire().await.map_err(|error| error.to_string())?;
    let file_id = NewMovieFile {
        movie_id,
        relative_path: relative_path.clone(),
        size: file.size,
        scene_name: file.scene_name.clone(),
        release_group: file.release_group.clone(),
        edition: file.edition.clone(),
        original_file_path: file.original_file_path.clone(),
        indexer_flags: file.indexer_flags,
        // Radarr doesn't keep a file's indexer.
        indexer: None,
        quality_id: file.quality_id,
        revision_version: short(file.revision_version),
        revision_real: i16::try_from(file.revision_real).unwrap_or(0),
        revision_is_repack: file.revision_is_repack,
        languages: file.languages.clone(),
    }
    .insert(&mut connection)
    .await
    .map_err(database)?;
    if let Some(date_added) = file.date_added {
        movies::set_movie_file_date_added(&mut *connection, file_id, date_added)
            .await
            .map_err(database)?;
    }
    Ok("added with its file".to_owned())
}

/// The TMDB id a Radarr movie's IMDb id leads to, when it isn't in the
/// library already.
async fn find_again(pool: &PgPool, tmdb: &TmdbClient, movie: &RadarrMovie) -> Option<i32> {
    let imdb = movie.imdb_id.as_ref()?;
    let country = movies::movie_certification_country(pool).await.ok()?;
    let found = denkeeper_metadata::lookup_movies(tmdb, &format!("imdb:{imdb}"), &country)
        .await
        .ok()?;
    found
        .first()
        .map(|candidate| candidate.metadata.tmdb_id)
        .filter(|id| *id != movie.tmdb_id)
}

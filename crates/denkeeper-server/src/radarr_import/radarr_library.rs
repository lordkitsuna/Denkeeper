//! Applying the plan's library (D176, 17j2): collections with Radarr's
//! settings, then each movie added from TMDB with Radarr's settings (no
//! "movie added" notice: it was added long ago), its added date and its
//! file as Radarr recorded it, then the import list exclusions.
//!
//! Radarr's TMDB id can be stale (TMDB merges duplicates); when TMDB no
//! longer has it, the movie is found again by its IMDb id. A movie is one
//! unit: if adding it fails, the log says so and the next goes on. Its
//! refresh is queued, as for any added movie (D153), but only once its
//! file is in, so that the refresh's scan can't record the file first:
//! the worker runs it, at the next start after a command-line import.
//! An import from the page stages its movies and collections
//! ([`stage_movie_library`]) and the background job adds them
//! ([`add_staged`], D194).

use denkeeper_db::commands;
use denkeeper_db::commands::command_names;
use denkeeper_db::imports::{ClaimedItem, ItemStep};
use denkeeper_db::movies::{self, CollectionSettings, NewMovieFile};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::tmdb::TmdbClient;
use serde_json::Value;

use super::radarr_model::{RadarrData, RadarrMovie, RadarrMovieFile};
use super::radarr_plan::RadarrPlan;
use super::radarr_run::RadarrIds;
use crate::command_queue::queued;
use crate::disk;
use crate::import_job::library_job::{ItemPlace, ItemResult};
use crate::movie_adding::{self, MovieAddChoices, MovieAddError, MovieFolder};
use crate::upstream_import::import_error::ImportError;
use crate::upstream_import::import_log::ImportLog;
use crate::upstream_import::plan_item::Action;
use crate::upstream_import::shared_apply;

/// A movie or collection staged for adding (D194, 22c), with Radarr's
/// settings as Denkeeper's ids.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StagedRadarr {
    Movie(Box<StagedMovie>),
    Collection(StagedCollection),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StagedMovie {
    /// The plan's name for it.
    pub name: String,
    pub movie: RadarrMovie,
    pub quality_profile_id: i32,
    pub tags: Vec<i32>,
    /// Its newest file in Radarr.
    pub file: Option<RadarrMovieFile>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StagedCollection {
    pub name: String,
    pub tmdb_id: i32,
    pub monitored: bool,
    pub search_on_add: bool,
    pub quality_profile_id: i32,
    pub minimum_availability: String,
    pub root_folder_path: String,
    pub tags: Vec<i32>,
}

impl StagedRadarr {
    /// The title the import page shows while it's added.
    #[must_use]
    pub fn title(&self) -> String {
        match self {
            Self::Movie(movie) => movie.name.clone(),
            Self::Collection(collection) => format!("Collection {}", collection.name),
        }
    }
}

/// Adds the collections, movies and exclusions the plan creates, one
/// after another. Without TMDB no movie or collection can be added.
pub async fn apply_movie_library(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    data: &RadarrData,
    plan: &RadarrPlan,
    ids: &RadarrIds,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let staged = stage_movie_library(pool, tmdb.is_some(), data, plan, ids, log).await?;
    if let Some(tmdb) = tmdb {
        // Collections first, as before the background job (D194).
        let (collections, movies): (Vec<_>, Vec<_>) = staged
            .into_iter()
            .partition(|item| matches!(item, StagedRadarr::Collection(_)));
        for item in collections.into_iter().chain(movies) {
            add_staged_item(pool, tmdb, item, ItemPlace::INLINE)
                .await
                .into_log(log);
        }
    }
    apply_movie_exclusions(pool, data, plan, log).await
}

/// The movies, then the collections, the plan creates, each with what
/// adding it needs; then the import list exclusions, which need no
/// TMDB. Collections come last so that their movies are in, with
/// Radarr's settings, before a collection sync could add them (D194).
/// Without TMDB (`has_tmdb` false) nothing is staged
/// and the log says why.
///
/// # Errors
/// The database's.
pub async fn stage_movie_library(
    pool: &PgPool,
    has_tmdb: bool,
    data: &RadarrData,
    plan: &RadarrPlan,
    ids: &RadarrIds,
    log: &mut ImportLog,
) -> Result<Vec<StagedRadarr>, ImportError> {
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
    if !has_tmdb {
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
        return Ok(Vec::new());
    }

    let mut staged = Vec::new();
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
        staged.push(StagedRadarr::Movie(Box::new(StagedMovie {
            name: planned.item.name.clone(),
            movie: movie.clone(),
            quality_profile_id,
            tags: shared_apply::mapped_ids(&movie.tags, &ids.tags),
            file: data
                .movie_files
                .iter()
                .filter(|file| file.movie_id == movie.id)
                .max_by_key(|file| file.id)
                .cloned(),
        })));
    }
    for (collection, item) in collections {
        let Some(quality_profile_id) = profile_of(collection.quality_profile_id, &item.name, log)
        else {
            log.failed(format!(
                "collection {}: there is no quality profile",
                item.name
            ));
            continue;
        };
        staged.push(StagedRadarr::Collection(StagedCollection {
            name: item.name.clone(),
            tmdb_id: collection.tmdb_id,
            monitored: collection.monitored,
            search_on_add: collection.search_on_add,
            quality_profile_id,
            minimum_availability: collection.minimum_availability.to_owned(),
            root_folder_path: disk::clean_path(&collection.root_folder_path),
            tags: shared_apply::mapped_ids(&collection.tags, &ids.tags),
        }));
    }
    Ok(staged)
}

/// The import list exclusions the plan creates.
///
/// # Errors
/// The database's.
pub async fn apply_movie_exclusions(
    pool: &PgPool,
    data: &RadarrData,
    plan: &RadarrPlan,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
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

/// Adds one movie or collection staged by [`stage_movie_library`] and
/// kept as JSON: the background job's unit. A movie an earlier try
/// added goes on from the step it reached, on the movie that try made.
pub async fn add_staged(pool: &PgPool, tmdb: &TmdbClient, item: &ClaimedItem) -> ItemResult {
    match serde_json::from_value::<StagedRadarr>(item.payload.clone()) {
        Ok(staged) => add_staged_item(pool, tmdb, staged, ItemPlace::of(item)).await,
        Err(error) => ItemResult::failed(format!("its staged data is unreadable: {error}")),
    }
}

async fn add_staged_item(
    pool: &PgPool,
    tmdb: &TmdbClient,
    item: StagedRadarr,
    place: ItemPlace,
) -> ItemResult {
    let mut log = ImportLog::default();
    match item {
        StagedRadarr::Collection(collection) => {
            let settings = CollectionSettings {
                monitored: collection.monitored,
                search_on_add: collection.search_on_add,
                quality_profile_id: collection.quality_profile_id,
                minimum_availability: collection.minimum_availability,
                root_folder_path: collection.root_folder_path,
                tags: collection.tags,
            };
            match keep_collection(pool, tmdb, collection.tmdb_id, &settings).await {
                Ok(line) => log.done(format!("Collection {}: {line}", collection.name)),
                Err(reason) => log.failed(format!("collection {}: {reason}", collection.name)),
            }
        }
        StagedRadarr::Movie(staged) => {
            let choices = MovieAddChoices {
                folder: MovieFolder::Path(disk::clean_path(&staged.movie.path)),
                monitored: staged.movie.monitored,
                minimum_availability: staged.movie.minimum_availability.clone(),
                quality_profile_id: staged.quality_profile_id,
                tags: staged.tags,
                add_options: None,
            };
            let added = match (place.step, place.resumed()) {
                (ItemStep::Finished, _) => Ok("an earlier try finished adding it".to_owned()),
                (_, Some(movie_id)) => {
                    finish_movie(pool, &staged.movie, movie_id, staged.file.as_ref(), place).await
                }
                (_, None) => {
                    add_movie(
                        pool,
                        tmdb,
                        &staged.movie,
                        &choices,
                        staged.file.as_ref(),
                        place,
                        &mut log,
                    )
                    .await
                }
            };
            match added {
                Ok(line) => log.done(format!("{}: {line}", staged.name)),
                Err(reason) => log.failed(format!("{}: {reason}", staged.name)),
            }
        }
    }
    ItemResult::from_log(log)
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
/// the one its IMDb id finds, recording it as the item's step (`place`);
/// then its added date, file and refresh ([`fill_movie`]). The log line.
async fn add_movie(
    pool: &PgPool,
    tmdb: &TmdbClient,
    movie: &RadarrMovie,
    choices: &MovieAddChoices,
    file: Option<&RadarrMovieFile>,
    place: ItemPlace,
    log: &mut ImportLog,
) -> Result<String, String> {
    let added =
        match movie_adding::add_imported_movie(pool, tmdb, movie.tmdb_id, choices, place).await {
            Err(MovieAddError::NotFound(_)) => {
                let found = find_again(pool, tmdb, movie).await.ok_or_else(|| {
                    format!(
                        "TMDB has no movie {}, and none with its IMDb id",
                        movie.tmdb_id
                    )
                })?;
                // A run before brought it under the id TMDB has now; its
                // refresh is queued, as below for one already in.
                if let Some(existing) = movies::movie_by_tmdb_id(pool, found)
                    .await
                    .map_err(|error| error.to_string())?
                {
                    queue_refresh(pool, existing.id).await?;
                    return Ok(format!("already in Denkeeper as TMDB {found}"));
                }
                log.done(format!(
                    "{}: TMDB no longer has {}; using {found}, found by its IMDb id",
                    movie.title, movie.tmdb_id
                ));
                movie_adding::add_imported_movie(pool, tmdb, found, choices, place).await
            }
            other => other,
        };
    let movie_id = match added {
        Ok((id, _)) => id,
        Err(MovieAddError::Exists) => {
            // Added outside this import (an earlier try's is found by
            // the item's step): its refresh is queued now, so the movie
            // isn't left without its first refresh and scan.
            if let Some(existing) = movies::movie_by_tmdb_id(pool, movie.tmdb_id)
                .await
                .map_err(|error| error.to_string())?
            {
                queue_refresh(pool, existing.id).await?;
            }
            return Err("already in Denkeeper".to_owned());
        }
        Err(other) => return Err(other.to_string()),
    };
    fill_movie(pool, movie, movie_id, file, place).await
}

/// Goes on with the movie an earlier try added (`movie_id`): filled in
/// unless it was deleted since. The log line.
async fn finish_movie(
    pool: &PgPool,
    movie: &RadarrMovie,
    movie_id: i32,
    file: Option<&RadarrMovieFile>,
    place: ItemPlace,
) -> Result<String, String> {
    if movies::movie(pool, movie_id)
        .await
        .map_err(|error| error.to_string())?
        .is_none()
    {
        return Ok(
            "deleted from Denkeeper since an earlier try added it; not added again".to_owned(),
        );
    }
    fill_movie(pool, movie, movie_id, file, place).await
}

/// An added movie's added date and file as Radarr has them, then its
/// first refresh (collection, covers, the folder scan), as for any added
/// movie (D153), queued with the item's last step: only once Radarr's
/// file is in, so that its scan can't record the file first without
/// Radarr's quality, languages and dates. Both parts can run again. The
/// log line, or why the file failed.
async fn fill_movie(
    pool: &PgPool,
    movie: &RadarrMovie,
    movie_id: i32,
    file: Option<&RadarrMovieFile>,
    place: ItemPlace,
) -> Result<String, String> {
    let outcome = add_movie_file(pool, movie, movie_id, file).await;
    let database = |error: denkeeper_db::sqlx::Error| {
        format!(
            "added, but its refresh couldn't be queued ({error}); it is finished when the import is run again"
        )
    };
    let refresh = movie_adding::new_movie_refresh(
        queued(command_names::REFRESH_MOVIE, Value::Null),
        movie_id,
    );
    let mut transaction = pool.begin().await.map_err(database)?;
    commands::push_in(&mut transaction, &refresh)
        .await
        .map_err(database)?;
    place
        .mark_finished(&mut transaction)
        .await
        .map_err(database)?;
    transaction.commit().await.map_err(database)?;
    outcome
}

/// Queues the first refresh of a movie already in Denkeeper.
async fn queue_refresh(pool: &PgPool, movie_id: i32) -> Result<(), String> {
    let refresh = movie_adding::new_movie_refresh(
        queued(command_names::REFRESH_MOVIE, Value::Null),
        movie_id,
    );
    match commands::push(pool, &refresh).await {
        Ok(_) => Ok(()),
        Err(error) => Err(format!(
            "added, but its refresh couldn't be queued ({error}); refresh it to finish"
        )),
    }
}

/// An added movie's added date and file as Radarr has them, in one
/// transaction; storing the file again replaces the record of the one
/// stored before. The log line.
async fn add_movie_file(
    pool: &PgPool,
    movie: &RadarrMovie,
    movie_id: i32,
    file: Option<&RadarrMovieFile>,
) -> Result<String, String> {
    let database = |error: denkeeper_db::sqlx::Error| {
        format!("added, but its file or date couldn't be stored: {error}")
    };
    let mut transaction = pool.begin().await.map_err(database)?;
    if let Some(added) = movie.added {
        movies::set_movie_added(&mut *transaction, movie_id, added)
            .await
            .map_err(database)?;
    }
    let line = match file.map(|file| (file, &file.relative_path)) {
        None => "added",
        Some((_, None)) => "added; its file has no path in Radarr, a rescan finds it",
        Some((file, Some(relative_path))) => {
            let relative_path = relative_path.clone();
            let short = |value: i32| i16::try_from(value).unwrap_or(1);
            let file_id = NewMovieFile {
                movie_id,
                relative_path,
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
                // Radarr's own model isn't copied; a later read fills it.
                media_info: None,
            }
            .insert(&mut transaction)
            .await
            .map_err(database)?;
            if let Some(date_added) = file.date_added {
                movies::set_movie_file_date_added(&mut *transaction, file_id, date_added)
                    .await
                    .map_err(database)?;
            }
            "added with its file"
        }
    };
    transaction.commit().await.map_err(database)?;
    Ok(line.to_owned())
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

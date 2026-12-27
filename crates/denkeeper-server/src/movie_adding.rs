//! Adding a movie from TMDB with the add choices (Radarr's
//! `AddMovieService`), shared by `POST /api/v3/movie` and the monitored
//! collections' sync (D158).

use chrono::Utc;
use denkeeper_db::commands::{self, NewCommand};
use denkeeper_db::library;
use denkeeper_db::movies::{self, MovieMetadata, NewMovie};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_metadata::tmdb::{TmdbClient, TmdbError};
use denkeeper_organizer::movie_file_name_builder::{MovieNamingConfig, NamingMovie, movie_folder};
use serde_json::{Value, json};

use crate::disk;

/// Where the new movie's folder goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovieFolder {
    /// A path the caller has checked.
    Path(String),
    /// A root folder: the movie folder format's name goes under it, and the
    /// path is checked.
    Root(String),
}

/// The user's settings for a new movie.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieAddChoices {
    pub folder: MovieFolder,
    pub monitored: bool,
    /// API v3 `MovieStatusType`, one Radarr allows here.
    pub minimum_availability: String,
    pub quality_profile_id: i32,
    pub tags: Vec<i32>,
    /// Radarr's `AddMovieOptions` as stored until the first refresh.
    pub add_options: Option<Value>,
}

/// Why a movie wasn't added.
#[derive(Debug, thiserror::Error)]
pub enum MovieAddError {
    #[error("This movie has already been added")]
    Exists,
    #[error("A movie with this ID was not found ({0})")]
    NotFound(i32),
    #[error("TMDB lookup failed: {0}")]
    Tmdb(TmdbError),
    /// Upstream's validator name, its message and the path.
    #[error("{1}")]
    Path(&'static str, String, String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Radarr's `AddMovie`: TMDB's details mapped by the certification
/// country, the folder named by the naming settings under a root folder,
/// and in one transaction the movie stored and `refresh` queued for it
/// (Radarr's `MovieAddedHandler`; its body becomes the new movie's
/// `RefreshMovie` arguments). The new id and title.
///
/// # Errors
/// Already in the library, unknown to TMDB, TMDB failing, a path breaking
/// upstream's rules, or the database's.
pub async fn add_movie(
    pool: &PgPool,
    tmdb: &TmdbClient,
    tmdb_id: i32,
    choices: &MovieAddChoices,
    refresh: NewCommand,
) -> Result<(i32, String), MovieAddError> {
    add(pool, tmdb, tmdb_id, choices, Some(refresh), true).await
}

/// [`add_movie`] for a movie an import brings over (D176): no
/// `MovieAddedEvent`, as the movie was added long ago, elsewhere, and
/// no refresh queued: the import queues it ([`new_movie_refresh`]) once
/// Radarr's file is in, so that the refresh's scan can't record the
/// file first without Radarr's quality, languages and dates.
///
/// # Errors
/// As [`add_movie`].
pub async fn add_imported_movie(
    pool: &PgPool,
    tmdb: &TmdbClient,
    tmdb_id: i32,
    choices: &MovieAddChoices,
) -> Result<(i32, String), MovieAddError> {
    add(pool, tmdb, tmdb_id, choices, None, false).await
}

/// `refresh` as a new movie's first `RefreshMovie`: the movie's id, and
/// its folder scanned.
#[must_use]
pub fn new_movie_refresh(mut refresh: NewCommand, movie_id: i32) -> NewCommand {
    refresh.body = json!({"movieIds": [movie_id], "isNewMovie": true});
    refresh
}

async fn add(
    pool: &PgPool,
    tmdb: &TmdbClient,
    tmdb_id: i32,
    choices: &MovieAddChoices,
    refresh: Option<NewCommand>,
    announce: bool,
) -> Result<(i32, String), MovieAddError> {
    if movies::movie_by_tmdb_id(pool, tmdb_id).await?.is_some() {
        return Err(MovieAddError::Exists);
    }
    let details = match tmdb.movie_details(i64::from(tmdb_id)).await {
        Ok(details) => details,
        Err(TmdbError::NotFound(_)) => return Err(MovieAddError::NotFound(tmdb_id)),
        Err(error) => return Err(MovieAddError::Tmdb(error)),
    };
    let metadata: MovieMetadata = denkeeper_metadata::movie_metadata(
        &details,
        &movies::movie_certification_country(pool).await?,
        Utc::now(),
    );
    let path = match &choices.folder {
        MovieFolder::Path(path) => disk::clean_path(path),
        MovieFolder::Root(root) => {
            let built = format!(
                "{}/{}",
                disk::clean_path(root),
                folder_name(&movies::movie_naming_config(pool).await?, &metadata)
            );
            let mut roots: Vec<String> = library::movie_root_folders(pool)
                .await?
                .into_iter()
                .map(|root| root.path)
                .collect();
            roots.extend(
                library::root_folders(pool)
                    .await?
                    .into_iter()
                    .map(|root| root.path),
            );
            let paths: Vec<String> = movies::movies(pool)
                .await?
                .iter()
                .map(|movie| disk::clean_path(&movie.path))
                .collect();
            if let Some((code, message)) = movie_path_failure(&built, &roots, &paths) {
                return Err(MovieAddError::Path(code, message, built));
            }
            built
        }
    };
    let new = NewMovie {
        title_slug: denkeeper_metadata::movie_title_slug(&metadata.title, metadata.tmdb_id),
        metadata,
        path,
        monitored: choices.monitored,
        minimum_availability: choices.minimum_availability.clone(),
        quality_profile_id: choices.quality_profile_id,
        tags: choices.tags.clone(),
        add_options: choices.add_options.clone(),
    };
    let mut transaction = pool.begin().await?;
    let id = match movies::insert_movie(&mut transaction, &new).await {
        Ok(id) => id,
        Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
            return Err(MovieAddError::Exists);
        }
        Err(error) => return Err(error.into()),
    };
    movies::update_movie_metadata(&mut transaction, id, &new.metadata).await?;
    // Radarr's `MovieAddedEvent` (D166), with `AddMovieOptions.AddMethod`.
    if announce {
        let mut notice = crate::notifications::notice_builder::movie_notice(
            &mut transaction,
            denkeeper_notifications::Event::MovieAdded,
            id,
        )
        .await?;
        notice.add_method = Some(
            new.add_options
                .as_ref()
                .and_then(|options| options["addMethod"].as_str())
                .unwrap_or("manual")
                .to_owned(),
        );
        crate::notifications::notice_builder::queue(&mut transaction, &notice).await?;
    }
    if let Some(refresh) = refresh {
        commands::push_in(&mut transaction, &new_movie_refresh(refresh, id)).await?;
    }
    transaction.commit().await?;
    tracing::info!(movie_id = id, title = %new.metadata.title, "movie added");
    // Radarr's `UpdateTags` in `AddMovie` (D173); the movie is added
    // either way.
    if let Err(error) = crate::auto_tagging::apply::apply_movie_auto_tags(pool, &[id]).await {
        tracing::warn!(movie_id = id, %error, "auto tags not applied");
    }
    Ok((id, new.metadata.title))
}

/// What naming reads of a movie's metadata.
pub(crate) fn naming_movie(meta: &MovieMetadata) -> NamingMovie {
    NamingMovie {
        title: meta.title.clone(),
        original_title: meta.original_title.clone(),
        year: meta.year,
        imdb_id: meta.imdb_id.clone(),
        tmdb_id: meta.tmdb_id.into(),
        certification: meta.certification.clone(),
        collection_title: meta.collection_title.clone(),
        translations: meta
            .translations
            .iter()
            .map(|translation| (translation.language_id, translation.title.clone()))
            .collect(),
    }
}

/// Radarr's `GetMovieFolder`: the movie folder format's name.
pub(crate) fn folder_name(config: &MovieNamingConfig, meta: &MovieMetadata) -> String {
    movie_folder(config, &naming_movie(meta))
}

/// Upstream's path rules for a movie folder, across both libraries' root
/// folders: valid, not a root folder, not another movie's, not above one,
/// not a system folder.
pub(crate) fn movie_path_failure(
    raw: &str,
    roots: &[String],
    movie_paths: &[String],
) -> Option<(&'static str, String)> {
    if !disk::is_valid_path(raw) {
        return Some(("PathValidator", format!("Invalid Path: '{raw}'")));
    }
    let path = disk::clean_path(raw);
    if roots.contains(&path) {
        return Some((
            "RootFolderValidator",
            format!("Path '{path}' is already configured as a root folder"),
        ));
    }
    if movie_paths.contains(&path) {
        return Some((
            "MoviePathValidator",
            format!("Path '{path}' is already configured for another movie"),
        ));
    }
    if movie_paths
        .iter()
        .any(|existing| disk::is_parent_path(&path, existing))
    {
        return Some((
            "MovieAncestorValidator",
            format!("Path '{path}' is an ancestor of an existing movie"),
        ));
    }
    if let Some((relation, folder)) = disk::system_folder(&path) {
        return Some((
            "SystemFolderValidator",
            format!("Path '{path}' is {relation} system folder {folder}"),
        ));
    }
    None
}

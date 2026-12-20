//! Writing the movies' enabled Kodi consumer's files (Radarr's
//! `MetadataService`; D149) and keeping them in `movie_extra_files` with
//! `kind = 'metadata'`, so an unchanged NFO isn't written again and a
//! movie file's NFO follows its renames. A file that can't be written is
//! logged and left; only database errors stop the work.

use std::path::{Path, PathBuf};

use denkeeper_db::metadata;
use denkeeper_db::movies::{self, MovieExtraFile, MovieFileRow, MovieRow, NewMovieExtraFile};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_parser::movie_language::{MovieIsoLanguage, MovieLanguage};
use denkeeper_profiles::Library;

use super::movie_kodi::{
    self, MovieKodiSettings, NfoCredit, NfoMovie, movie_image_names, movie_nfo, nfo_name,
};
use super::writer::{hash, write_file};

/// Radarr's consumer class name, the files' `consumer`.
const CONSUMER: &str = "XbmcMetadata";
/// Radarr's `MetadataType` names, as stored.
const MOVIE_METADATA: &str = "MovieMetadata";
const MOVIE_IMAGE: &str = "MovieImage";

/// The movies' Kodi consumer's settings, and whether it is on; `None`
/// without one.
async fn kodi(pool: &PgPool) -> Result<Option<(MovieKodiSettings, bool)>, sqlx::Error> {
    Ok(metadata::metadata_consumers(pool, Library::Movies)
        .await?
        .into_iter()
        .find(|row| row.definition.implementation == CONSUMER)
        .map(|row| {
            (
                MovieKodiSettings::from_settings(&row.definition.settings),
                row.definition.enable,
            )
        }))
}

/// Everything the files are written from, read once.
struct Context {
    settings: MovieKodiSettings,
    movie: MovieRow,
    folder: PathBuf,
    /// The movie's extra files of every kind: metadata rows to compare,
    /// other rows that may stand where a metadata file goes.
    extras: Vec<MovieExtraFile>,
    recycle_bin: String,
}

/// The context when the Kodi consumer is on and the movie and its folder
/// are there (Radarr skips a movie whose folder is missing).
async fn load(pool: &PgPool, movie_id: i32) -> Result<Option<Context>, sqlx::Error> {
    let Some((settings, true)) = kodi(pool).await? else {
        return Ok(None);
    };
    let Some(movie) = movies::movie(pool, movie_id).await? else {
        return Ok(None);
    };
    let folder = PathBuf::from(&movie.path);
    if movie.path.is_empty() || !tokio::fs::try_exists(&folder).await.unwrap_or(false) {
        tracing::info!(
            movie_id,
            "movie folder does not exist, metadata not written"
        );
        return Ok(None);
    }
    let extras = movies::movie_extra_files(pool, movie_id).await?;
    let recycle_bin = crate::media_settings::media_management(pool)
        .await?
        .recycle_bin;
    Ok(Some(Context {
        settings,
        movie,
        folder,
        extras,
        recycle_bin,
    }))
}

fn is_kodi(extra: &MovieExtraFile, metadata_type: &str) -> bool {
    extra.kind == "metadata"
        && extra.consumer.as_deref() == Some(CONSUMER)
        && extra.metadata_type.as_deref() == Some(metadata_type)
}

/// Radarr's `CleanMetadataFileService.Clean`: metadata rows whose file is
/// gone are forgotten.
async fn clean(pool: &PgPool, context: &mut Context) -> Result<(), sqlx::Error> {
    let mut gone = Vec::new();
    for extra in context
        .extras
        .iter()
        .filter(|extra| extra.kind == "metadata")
    {
        if !tokio::fs::try_exists(context.folder.join(&extra.relative_path))
            .await
            .unwrap_or(true)
        {
            gone.push(extra.id);
        }
    }
    if !gone.is_empty() {
        movies::delete_movie_extra_files(pool, &gone).await?;
        context.extras.retain(|extra| !gone.contains(&extra.id));
    }
    Ok(())
}

/// Radarr's `MetadataService.CreateAfterMovieScan`: the movie's images and
/// each of its files' NFO, after a scan.
///
/// # Errors
/// The database's.
pub async fn write_movie(pool: &PgPool, movie_id: i32) -> Result<(), sqlx::Error> {
    let Some(mut context) = load(pool, movie_id).await? else {
        return Ok(());
    };
    clean(pool, &mut context).await?;
    movie_images(pool, &mut context).await?;
    for file in movies::movie_files(pool, Some(&[movie_id]), None).await? {
        movie_metadata(pool, &mut context, &file, false).await?;
    }
    Ok(())
}

/// Radarr's `CreateAfterMediaCoverUpdate`: the images, after a refresh
/// fetched new covers.
///
/// # Errors
/// The database's.
pub async fn write_movie_images(pool: &PgPool, movie_id: i32) -> Result<(), sqlx::Error> {
    let Some(mut context) = load(pool, movie_id).await? else {
        return Ok(());
    };
    clean(pool, &mut context).await?;
    movie_images(pool, &mut context).await
}

/// Radarr's `CreateAfterMovieImport`: the imported file's NFO, written
/// whatever was there; with the images when the import made the movie's
/// folder (Radarr's `CreateAfterMovieFolder`).
///
/// # Errors
/// The database's.
pub async fn write_imported_movie(
    pool: &PgPool,
    movie_id: i32,
    movie_file_id: i32,
    made_folder: bool,
) -> Result<(), sqlx::Error> {
    let Some(mut context) = load(pool, movie_id).await? else {
        return Ok(());
    };
    if made_folder {
        movie_images(pool, &mut context).await?;
    }
    if let Some(file) = movies::movie_files(pool, None, Some(&[movie_file_id]))
        .await?
        .into_iter()
        .next()
    {
        movie_metadata(pool, &mut context, &file, true).await?;
    }
    Ok(())
}

/// Radarr's `MoveFilesAfterRename` for the Kodi consumer, on or off: the
/// file's NFO takes the file's new name. The number moved.
///
/// # Errors
/// The database's.
pub async fn move_movie_metadata_after_rename(
    pool: &PgPool,
    movie_path: &Path,
    movie_id: i32,
    movie_file_id: i32,
    movie_relative_path: &str,
) -> Result<usize, sqlx::Error> {
    let Some((settings, _)) = kodi(pool).await? else {
        return Ok(0);
    };
    let nfos: Vec<MovieExtraFile> = movies::movie_extra_files(pool, movie_id)
        .await?
        .into_iter()
        .filter(|extra| {
            is_kodi(extra, MOVIE_METADATA) && extra.movie_file_id == Some(movie_file_id)
        })
        .collect();
    let target = nfo_name(movie_relative_path, &settings);
    let mut moved = 0;
    for nfo in nfos {
        if nfo.relative_path == target {
            continue;
        }
        let (from, to) = (
            movie_path.join(&nfo.relative_path),
            movie_path.join(&target),
        );
        if let Err(error) = tokio::fs::rename(&from, &to).await {
            tracing::warn!(path = %from.display(), %error, "unable to move metadata file after rename");
            continue;
        }
        movies::move_movie_extra_file(pool, nfo.id, &target, 0).await?;
        moved += 1;
    }
    Ok(moved)
}

/// Radarr's `GetMetadataFile`: the first row the test picks; the others
/// are duplicates, recycled and forgotten.
async fn existing(
    pool: &PgPool,
    context: &mut Context,
    test: impl Fn(&MovieExtraFile) -> bool,
) -> Result<Option<MovieExtraFile>, sqlx::Error> {
    let mut matching: Vec<MovieExtraFile> = context
        .extras
        .iter()
        .filter(|extra| test(extra))
        .cloned()
        .collect();
    if matching.is_empty() {
        return Ok(None);
    }
    let first = matching.remove(0);
    if !matching.is_empty() {
        let ids: Vec<i32> = matching.iter().map(|extra| extra.id).collect();
        let (bin, folder) = (context.recycle_bin.clone(), context.folder.clone());
        let _ = tokio::task::spawn_blocking(move || {
            crate::import::movie_extras::recycle_movie_extras(&bin, &folder, &matching);
        })
        .await;
        movies::delete_movie_extra_files(pool, &ids).await?;
        context.extras.retain(|extra| !ids.contains(&extra.id));
    }
    Ok(Some(first))
}

/// Radarr's `OtherExtraFileRenamer`: an extra imported with the movie (a
/// release's own `.nfo`) standing where a metadata file goes is kept as
/// `…-orig`, recycling an older `-orig` first.
async fn move_other_aside(
    pool: &PgPool,
    context: &mut Context,
    relative_path: &str,
) -> Result<(), sqlx::Error> {
    let Some(index) = context
        .extras
        .iter()
        .position(|extra| extra.kind != "metadata" && extra.relative_path == relative_path)
    else {
        return Ok(());
    };
    let other = context.extras.swap_remove(index);
    let from = context.folder.join(relative_path);
    if !tokio::fs::try_exists(&from).await.unwrap_or(false) {
        return Ok(());
    }
    let aside = format!("{relative_path}-orig");
    if let Some(older) = context
        .extras
        .iter()
        .position(|extra| extra.kind != "metadata" && extra.relative_path == aside)
    {
        let older = context.extras.swap_remove(older);
        let (bin, folder) = (context.recycle_bin.clone(), context.folder.clone());
        let recycled = vec![older.clone()];
        let _ = tokio::task::spawn_blocking(move || {
            crate::import::movie_extras::recycle_movie_extras(&bin, &folder, &recycled);
        })
        .await;
        movies::delete_movie_extra_files(pool, &[older.id]).await?;
    }
    let to = context.folder.join(&aside);
    if let Err(error) = tokio::fs::rename(&from, &to).await {
        tracing::warn!(path = %from.display(), %error, "extra file not moved aside for metadata");
        return Ok(());
    }
    movies::delete_movie_extra_files(pool, &[other.id]).await?;
    let id = movies::upsert_movie_extra_file(
        pool,
        &NewMovieExtraFile {
            movie_id: other.movie_id,
            movie_file_id: other.movie_file_id,
            kind: other.kind.clone(),
            relative_path: aside.clone(),
            extension: format!("{}-orig", other.extension),
            language_id: other.language_id,
            language_tags: other.language_tags.clone(),
            title: other.title.clone(),
            copy: other.copy,
            consumer: other.consumer.clone(),
            metadata_type: other.metadata_type.clone(),
            hash: other.hash.clone(),
        },
    )
    .await?;
    context.extras.push(MovieExtraFile {
        id,
        relative_path: aside,
        ..other
    });
    Ok(())
}

/// What the NFO is written from: the translation in the settings'
/// language when there is one, the cast and crew, the tags.
async fn nfo_movie(pool: &PgPool, context: &Context) -> Result<NfoMovie, sqlx::Error> {
    let movie = &context.movie;
    let original = movie
        .original_language
        .as_deref()
        .and_then(MovieIsoLanguage::find)
        .map_or(MovieLanguage::ENGLISH.id, |iso| iso.language.id);
    let language = context.settings.language(original);
    let translation = movies::translations(pool, &[movie.id])
        .await?
        .into_iter()
        .map(|(_, translation)| translation)
        .find(|translation| translation.language_id == language);
    let credits = movies::movie_credits(pool, Some(movie.id))
        .await?
        .into_iter()
        .map(|credit| NfoCredit {
            name: credit.name,
            character: credit.character,
            job: credit.job,
            order: credit.credit_order,
            headshot_url: credit.headshot_url,
        })
        .collect();
    let tag_labels = denkeeper_db::library::tags(pool)
        .await?
        .into_iter()
        .filter(|tag| movie.tags.contains(&tag.id))
        .map(|tag| tag.label)
        .collect();
    Ok(NfoMovie {
        title: translation
            .as_ref()
            .map_or_else(|| movie.title.clone(), |found| found.title.clone()),
        original_title: movie.original_title.clone(),
        plot: translation
            .and_then(|found| found.overview)
            .or_else(|| movie.overview.clone()),
        ratings: movie.ratings.clone(),
        runtime: movie.runtime,
        images: movie.images.clone(),
        certification: movie.certification.clone(),
        tmdb_id: movie.tmdb_id,
        imdb_id: movie.imdb_id.clone(),
        genres: movie.genres.clone(),
        collection_tmdb_id: movie.collection_tmdb_id,
        collection_title: movie.collection_title.clone(),
        tag_labels,
        status: movie.status.clone(),
        credits,
        in_cinemas: movie.in_cinemas,
        year: movie.year,
        studio: movie.studio.clone(),
        youtube_trailer_id: movie.youtube_trailer_id.clone(),
    })
}

/// Radarr's `ProcessMovieMetadata`: the file's NFO, moved to its current
/// name and written unless what it would say is what it says. `fresh`
/// (an import) compares with nothing: Radarr passes no existing files.
async fn movie_metadata(
    pool: &PgPool,
    context: &mut Context,
    file: &MovieFileRow,
    fresh: bool,
) -> Result<(), sqlx::Error> {
    let relative = nfo_name(&file.relative_path, &context.settings);
    let full = context.folder.join(&relative);
    let watched = tokio::fs::read_to_string(&full)
        .await
        .is_ok_and(|text| movie_kodi::was_watched(&text));
    let movie = nfo_movie(pool, context).await?;
    let Some(contents) = movie_nfo(&movie, watched, &context.settings) else {
        return Ok(());
    };
    move_other_aside(pool, context, &relative).await?;
    let found = if fresh {
        None
    } else {
        existing(pool, context, |extra| {
            is_kodi(extra, MOVIE_METADATA) && extra.movie_file_id == Some(file.id)
        })
        .await?
    };
    if let Some(found) = &found
        && found.relative_path != relative
    {
        let from = context.folder.join(&found.relative_path);
        if let Err(error) = tokio::fs::rename(&from, &full).await {
            tracing::warn!(path = %from.display(), %error, "metadata file not moved to its new name");
        }
    }
    let hash = hash(&contents);
    if found.as_ref().is_some_and(|found| {
        found.relative_path == relative && found.hash.as_deref() == Some(&hash)
    }) {
        return Ok(());
    }
    if !write_file(&full, contents.as_bytes()).await {
        return Ok(());
    }
    let row = NewMovieExtraFile {
        movie_id: context.movie.id,
        movie_file_id: Some(file.id),
        kind: "metadata".to_owned(),
        relative_path: relative.clone(),
        extension: crate::import::extra_files::extension_of(Path::new(&relative)),
        consumer: Some(CONSUMER.to_owned()),
        metadata_type: Some(MOVIE_METADATA.to_owned()),
        hash: Some(hash),
        ..NewMovieExtraFile::default()
    };
    if let Some(found) = found.filter(|found| found.relative_path != relative) {
        movies::delete_movie_extra_files(pool, &[found.id]).await?;
        context.extras.retain(|extra| extra.id != found.id);
    }
    movies::upsert_movie_extra_file(pool, &row).await?;
    tracing::info!(file = %relative, "movie metadata written");
    Ok(())
}

/// Radarr's `ProcessMovieImages`: each cover kept under `MediaCover/`
/// (D147) copied into the folder as `poster.jpg` and `fanart.jpg`, when
/// not there yet. Radarr records an image it couldn't copy too; here only
/// one that is there gets a row.
async fn movie_images(pool: &PgPool, context: &mut Context) -> Result<(), sqlx::Error> {
    let covers = crate::media_cover::movie_root(&crate::media_cover::root_folder());
    for kind in movie_image_names(&context.movie.images, &context.settings) {
        let relative = format!("{kind}.jpg");
        let full = context.folder.join(&relative);
        if tokio::fs::try_exists(&full).await.unwrap_or(true) {
            continue;
        }
        move_other_aside(pool, context, &relative).await?;
        let found = existing(pool, context, |extra| {
            is_kodi(extra, MOVIE_IMAGE) && extra.relative_path == relative
        })
        .await?;
        let source = {
            let (covers, name, id) = (covers.clone(), relative.clone(), context.movie.id);
            tokio::task::spawn_blocking(move || crate::media_cover::cover_file(&covers, id, &name))
                .await
                .ok()
                .flatten()
        };
        let Some(source) = source else {
            tracing::debug!(movie_id = context.movie.id, kind, "no cover kept to copy");
            continue;
        };
        if let Err(error) = tokio::fs::copy(&source, &full).await {
            tracing::warn!(path = %full.display(), %error, "movie image not copied");
            continue;
        }
        if found.is_none() {
            movies::upsert_movie_extra_file(
                pool,
                &NewMovieExtraFile {
                    movie_id: context.movie.id,
                    movie_file_id: None,
                    kind: "metadata".to_owned(),
                    relative_path: relative.clone(),
                    extension: ".jpg".to_owned(),
                    consumer: Some(CONSUMER.to_owned()),
                    metadata_type: Some(MOVIE_IMAGE.to_owned()),
                    ..NewMovieExtraFile::default()
                },
            )
            .await?;
        }
        tracing::info!(file = %relative, "movie image written");
    }
    Ok(())
}

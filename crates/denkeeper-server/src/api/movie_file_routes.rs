//! Radarr's `/api/v3/moviefile` (its `MovieFileController`; D141): list,
//! get, edit and delete movie files, one or in bulk. Deleting a file
//! removes it from disk (Radarr's `MediaFileDeletionService
//! .DeleteMovieFile`) with `movieFileDeleted` history.

use std::path::Path as FilePath;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{MovieFileListResource, MovieFileRequest, MovieFileResource};
use denkeeper_db::movies::{
    self, MovieFileEdit, MovieFileRow, MovieHistoryEvent, MovieRow, NewMovieHistory,
};
use denkeeper_db::sqlx::{self, Connection, PgConnection, PgPool};
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_parser::movie_title_parser::movie_scene_title;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::movie_history_routes::{RecordedMovies, languages_json};
use crate::api::movie_release_routes::quality_json;
use crate::api::query::Query;
use crate::movie_search::movie_decision::stored_quality;
use crate::movie_search::movie_specs::flag_names;

/// Radarr's `Language.Any` and `Language.Original`, never stored on a
/// file by the editors.
const ANY: i32 = -1;
const ORIGINAL: i32 = -2;

/// The files as Radarr shows them, with their movies' profiles and
/// formats; files of movies that are gone are skipped.
pub(crate) async fn file_resources(
    api: &ApiState,
    files: &[MovieFileRow],
) -> Result<Vec<MovieFileResource>, ApiError> {
    let ids: Vec<i32> = files.iter().map(|file| file.movie_id).collect();
    let movies = RecordedMovies::load(api, &ids).await?;
    Ok(files
        .iter()
        .filter_map(|file| {
            let movie = movies.movie(file.movie_id)?;
            Some(file_resource(&movies, movie, file))
        })
        .collect())
}

/// Radarr's `MovieFileResourceMapper.ToResource(movie, ...)`.
pub(crate) fn file_resource(
    movies: &RecordedMovies,
    movie: &MovieRow,
    file: &MovieFileRow,
) -> MovieFileResource {
    let quality = stored_quality(
        file.quality_id,
        file.revision_version,
        file.revision_real,
        file.revision_is_repack,
    );
    let (custom_formats, custom_format_score, quality_cutoff_not_met) = movies.file_formats(file);
    MovieFileResource {
        id: file.id,
        movie_id: file.movie_id,
        relative_path: file.relative_path.clone(),
        path: FilePath::new(&movie.path)
            .join(&file.relative_path)
            .to_string_lossy()
            .into_owned(),
        size: file.size,
        date_added: file.date_added,
        scene_name: file.scene_name.clone(),
        release_group: file.release_group.clone(),
        edition: file.edition.clone(),
        languages: languages_json(&file.languages),
        quality: quality_json(&quality),
        custom_formats,
        custom_format_score,
        indexer_flags: file.indexer_flags,
        media_info: file.media_info.clone(),
        original_file_path: file.original_file_path.clone(),
        quality_cutoff_not_met,
    }
}

/// `movieId` (repeatable) or `movieFileIds`; 400 when neither.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieFileResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let movie_ids = query.ints("movieId")?;
    let ids = query.ints("movieFileIds")?;
    let files = if !movie_ids.is_empty() {
        movies::movie_files(&api.pool, Some(&movie_ids), None).await?
    } else if !ids.is_empty() {
        movies::movie_files(&api.pool, None, Some(&ids)).await?
    } else {
        return Err(ApiError::BadRequest(
            "movieId or movieFileIds must be provided".to_owned(),
        ));
    };
    Ok(Json(file_resources(&api, &files).await?))
}

async fn one(pool: &PgPool, id: i32) -> Result<MovieFileRow, ApiError> {
    movies::movie_files(pool, None, Some(&[id]))
        .await?
        .into_iter()
        .next()
        .ok_or(ApiError::NotFound)
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<MovieFileResource>, ApiError> {
    let file = one(&api.pool, id).await?;
    file_resources(&api, std::slice::from_ref(&file))
        .await?
        .pop()
        .map(Json)
        .ok_or(ApiError::NotFound)
}

/// A quality body (`{quality: {id}, revision: {version, real, isRepack}}`)
/// as a known Radarr quality id and revision.
fn quality_of(value: &Value) -> Result<(i32, i16, i16, bool), ApiError> {
    let id = value["quality"]["id"]
        .as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .filter(|id| MovieQuality::find_by_id(*id).is_some())
        .ok_or_else(|| ApiError::BadRequest(format!("Invalid quality: {value}")))?;
    let revision = &value["revision"];
    let small = |field: &str, default: i16| {
        revision[field]
            .as_i64()
            .and_then(|number| i16::try_from(number).ok())
            .unwrap_or(default)
    };
    Ok((
        id,
        small("version", 1),
        small("real", 0),
        revision["isRepack"].as_bool().unwrap_or(false),
    ))
}

/// Language bodies as Radarr ids, nulls skipped; `editor` leaves out Any
/// and Original, as Radarr's editors do. An unknown id is refused rather
/// than stored as no language (Radarr's `Language.FindById` throws).
fn languages_of(languages: &[Value], editor: bool) -> Result<Vec<i32>, ApiError> {
    let mut ids = Vec::with_capacity(languages.len());
    for language in languages.iter().filter(|language| !language.is_null()) {
        let id = language["id"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
            .filter(|id| MovieLanguage::by_id(*id).is_some())
            .ok_or_else(|| ApiError::BadRequest(format!("Invalid language: {language}")))?;
        if !editor || (id != ANY && id != ORIGINAL) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Radarr's rule for a sent scene name: kept only when it is one.
fn scene_name_of(sent: Option<&String>) -> Option<String> {
    sent.filter(|name| movie_scene_title(name).is_some())
        .cloned()
}

/// The single `PUT`: Radarr sets the quality, languages, flags and edition
/// as sent (a missing edition clears it); the group and scene name only
/// when sent.
fn edit_of(request: &MovieFileRequest) -> Result<MovieFileEdit, ApiError> {
    Ok(MovieFileEdit {
        quality: request
            .quality
            .as_ref()
            .filter(|q| !q.is_null())
            .map(quality_of)
            .transpose()?,
        languages: request
            .languages
            .as_deref()
            .map(|l| languages_of(l, false))
            .transpose()?,
        indexer_flags: request.indexer_flags,
        edition: Some(request.edition.clone()),
        release_group: request.release_group.clone(),
        scene_name: scene_name_of(request.scene_name.as_ref()),
    })
}

/// The bulk `PUT`'s entry: only what is sent changes.
fn bulk_edit_of(request: &MovieFileRequest) -> Result<MovieFileEdit, ApiError> {
    Ok(MovieFileEdit {
        quality: request
            .quality
            .as_ref()
            .filter(|q| !q.is_null())
            .map(quality_of)
            .transpose()?,
        languages: request
            .languages
            .as_deref()
            .map(|l| languages_of(l, true))
            .transpose()?,
        indexer_flags: request.indexer_flags,
        edition: request.edition.clone().map(Some),
        release_group: request.release_group.clone(),
        scene_name: scene_name_of(request.scene_name.as_ref()),
    })
}

/// 202 with the file as saved.
pub async fn update(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: MovieFileRequest = read_body(&headers, &body, "movie file")?;
    let edit = edit_of(&request)?;
    if !movies::update_movie_file(&api.pool, id, &edit).await? {
        return Err(ApiError::NotFound);
    }
    let file = one(&api.pool, id).await?;
    let resource = file_resources(&api, std::slice::from_ref(&file))
        .await?
        .pop()
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::ACCEPTED, Json(resource)).into_response())
}

/// Saves `edits` in one transaction; returns the files saved, unknown ids
/// skipped.
async fn save_all(
    api: &ApiState,
    edits: &[(i32, MovieFileEdit)],
) -> Result<Vec<MovieFileResource>, ApiError> {
    let mut connection = api.pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let mut saved = Vec::new();
    for (id, edit) in edits {
        if movies::update_movie_file(&mut *transaction, *id, edit).await? {
            saved.push(*id);
        }
    }
    transaction.commit().await?;
    drop(connection);
    let files = movies::movie_files(&api.pool, None, Some(&saved)).await?;
    file_resources(api, &files).await
}

/// `PUT /api/v3/moviefile/editor` (Radarr's obsolete editor): the same
/// changes to every file named; 200 with them.
pub async fn editor(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<MovieFileResource>>, ApiError> {
    let request: MovieFileListResource = read_body(&headers, &body, "movie files")?;
    let edit = MovieFileEdit {
        quality: request
            .quality
            .as_ref()
            .filter(|q| !q.is_null())
            .map(quality_of)
            .transpose()?,
        languages: request
            .languages
            .as_deref()
            .map(|l| languages_of(l, true))
            .transpose()?,
        indexer_flags: request.indexer_flags,
        edition: request.edition.clone().map(Some),
        release_group: request.release_group.clone(),
        scene_name: scene_name_of(request.scene_name.as_ref()),
    };
    let edits: Vec<(i32, MovieFileEdit)> = request
        .movie_file_ids
        .iter()
        .map(|id| (*id, edit.clone()))
        .collect();
    Ok(Json(save_all(&api, &edits).await?))
}

/// `PUT /api/v3/moviefile/bulk`: each file's own changes; 200 with them.
pub async fn update_bulk(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<MovieFileResource>>, ApiError> {
    let requests: Vec<MovieFileRequest> = read_body(&headers, &body, "movie files")?;
    let mut edits = Vec::with_capacity(requests.len());
    for request in &requests {
        edits.push((request.id, bulk_edit_of(request)?));
    }
    Ok(Json(save_all(&api, &edits).await?))
}

/// 200; 404 for an unknown file, 409 when the movie's root folder is
/// missing or empty (Radarr's guard against an unmounted disk).
pub async fn delete(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    let file = one(&api.pool, id).await?;
    delete_files(&api.pool, &[file]).await?;
    Ok(StatusCode::OK)
}

/// 200 with `{}`; 400 without ids; unknown ids are skipped.
pub async fn delete_bulk(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: MovieFileListResource = read_body(&headers, &body, "movie files")?;
    if request.movie_file_ids.is_empty() {
        return Err(ApiError::BadRequest(
            "movieFileIds must be provided".to_owned(),
        ));
    }
    let files = movies::movie_files(&api.pool, None, Some(&request.movie_file_ids)).await?;
    delete_files(&api.pool, &files).await?;
    Ok(Json(json!({})))
}

/// Radarr's `DeleteMovieFile` for each file: the folder holding the
/// movie's folder must be there and hold folders; the file goes from disk
/// when it is there (to the recycle bin when the settings name one, D54),
/// then from the database either way, with history (reason `Manual`);
/// folders left empty go when the settings say so.
pub(crate) async fn delete_files(pool: &PgPool, files: &[MovieFileRow]) -> Result<(), ApiError> {
    delete_files_of(pool, files, None).await
}

/// [`delete_files`] for the main files (`version` `None`) or an extra
/// version's file (D186), which has no extras and its own history.
pub(crate) async fn delete_files_of(
    pool: &PgPool,
    files: &[MovieFileRow],
    version: Option<i32>,
) -> Result<(), ApiError> {
    let media = crate::media_settings::media_management(pool).await?;
    for file in files {
        let Some(movie) = movies::movie(pool, file.movie_id).await? else {
            continue;
        };
        let movie_path = FilePath::new(&movie.path).to_path_buf();
        check_root(&movie_path).await?;
        let full = movie_path.join(&file.relative_path);
        if crate::dry_run::active() {
            // Planned (D178): the file and its row stay.
            crate::dry_run::plan_paths(
                pool,
                denkeeper_profiles::Library::Movies,
                crate::dry_run::PlannedKind::DeleteFile,
                &movie.title,
                &full,
                FilePath::new(&media.recycle_bin),
            )
            .await;
            continue;
        }
        let target = full.clone();
        let bin = media.recycle_bin.clone();
        let subfolder = crate::import::recycle_bin::subfolder(&movie_path, &file.relative_path);
        // Radarr's `MovieFileDeletedEvent`: the file's extras go to the
        // recycle bin too; their rows go with its row (D146).
        let extras = if version.is_none() {
            crate::import::movie_extras::extras_to_recycle(pool, &[file.id]).await?
        } else {
            Vec::new()
        };
        let extras_folder = movie_path.clone();
        let removed = tokio::task::spawn_blocking(move || {
            crate::import::movie_extras::recycle_movie_extras(&bin, &extras_folder, &extras);
            if target.is_file() {
                crate::import::recycle_bin::recycle_file(&bin, &target, &subfolder).map(|()| true)
            } else {
                Ok(false)
            }
        })
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
        match removed {
            Ok(true) => tracing::info!(path = %full.display(), "movie file deleted"),
            Ok(false) => {}
            Err(error) => {
                tracing::error!(path = %full.display(), %error, "unable to delete movie file");
                return Err(ApiError::Internal("Unable to delete movie file".to_owned()));
            }
        }
        forget_of(pool, &movie, file, "Manual", version).await?;
        // Radarr's `MediaFileDeletionService` on `MovieFileDeletedEvent`.
        if media.delete_empty_folders {
            let folder = movie_path.clone();
            crate::blocking::run("remove empty movie folder", move || {
                crate::import::file_attributes::remove_empty_series_folder(&folder);
            })
            .await;
        }
    }
    Ok(())
}

/// Radarr's guard before a movie file is deleted: the folder holding the
/// movie's folder must be there and hold folders.
///
/// # Errors
/// `Conflict` when it doesn't (likely an unmounted share).
async fn check_root(movie_path: &FilePath) -> Result<(), ApiError> {
    let root = movie_path
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_default();
    let checked = root.clone();
    let problem = tokio::task::spawn_blocking(move || root_folder_problem(&checked))
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    if let Some(problem) = problem {
        tracing::warn!(root = %root, problem, "not deleting movie files");
        return Err(ApiError::Conflict(format!(
            "Movie's root folder ({root}) {problem}."
        )));
    }
    Ok(())
}

/// Deletes an extra version of `movie_id` with its file (D186) in D181's
/// order: the root folder checked, then the version's rows (its file's
/// with them) go under its lock, refused while a download of it is in
/// the queue (D192), and only once that is committed does its file go to
/// the recycle bin, with the `MovieFileDelete` notice. A grab linking a
/// download in between thus leaves the version with its file. The
/// file's history goes with the version's. Not for dry run mode, whose
/// callers plan instead.
///
/// # Errors
/// `Conflict` when the root folder is missing or empty; the file can't
/// be removed (the version is gone by then); the database's.
pub(crate) async fn delete_version_with_file(
    pool: &PgPool,
    movie_id: i32,
    version: i32,
) -> Result<movies::MovieVersionDeletion, ApiError> {
    let file = movies::movie_version_files(pool, &[movie_id])
        .await?
        .into_iter()
        .find(|found| found.version_id == version)
        .map(|found| found.file);
    let movie = movies::movie(pool, movie_id).await?;
    if let (Some(_), Some(movie)) = (&file, &movie) {
        check_root(FilePath::new(&movie.path)).await?;
    }
    let deleted = movies::delete_movie_version(pool, movie_id, version).await?;
    let (movies::MovieVersionDeletion::Deleted, Some(file), Some(movie)) = (deleted, file, movie)
    else {
        return Ok(deleted);
    };
    let media = crate::media_settings::media_management(pool).await?;
    let movie_path = FilePath::new(&movie.path).to_path_buf();
    let full = movie_path.join(&file.relative_path);
    let target = full.clone();
    let bin = media.recycle_bin.clone();
    let subfolder = crate::import::recycle_bin::subfolder(&movie_path, &file.relative_path);
    let removed = tokio::task::spawn_blocking(move || {
        if target.is_file() {
            crate::import::recycle_bin::recycle_file(&bin, &target, &subfolder).map(|()| true)
        } else {
            Ok(false)
        }
    })
    .await
    .map_err(|error| ApiError::Internal(error.to_string()))?;
    match removed {
        Ok(true) => tracing::info!(path = %full.display(), "movie version's file deleted"),
        Ok(false) => {}
        Err(error) => {
            tracing::error!(path = %full.display(), %error, "unable to delete movie file");
            return Err(ApiError::Internal("Unable to delete movie file".to_owned()));
        }
    }
    let mut connection = pool.acquire().await?;
    let mut notice = crate::notifications::notice_builder::movie_notice(
        &mut connection,
        denkeeper_notifications::Event::MovieFileDelete,
        movie_id,
    )
    .await?;
    notice.file = Some(crate::notifications::notice_builder::movie_notice_file(
        &movie.path,
        &file,
    ));
    notice.delete_reason = Some("Manual".to_owned());
    crate::notifications::notice_builder::queue(&mut connection, &notice).await?;
    drop(connection);
    if media.delete_empty_folders {
        crate::blocking::run("remove empty movie folder", move || {
            crate::import::file_attributes::remove_empty_series_folder(&movie_path);
        })
        .await;
    }
    Ok(movies::MovieVersionDeletion::Deleted)
}

/// Why the folder can't be trusted: missing, or with no folders in it
/// (unmounted), in Radarr's words.
fn root_folder_problem(root: &str) -> Option<&'static str> {
    let path = FilePath::new(root);
    if !path.is_dir() {
        return Some("doesn't exist");
    }
    let has_folders = std::fs::read_dir(path).is_ok_and(|entries| {
        entries
            .filter_map(Result::ok)
            .any(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
    });
    (!has_folders).then_some("is empty. Rescan will not update movies as a failsafe")
}

/// The file's record goes with Radarr's `movieFileDeleted` history, in one
/// transaction; `reason` is its `DeleteMediaFileReason`. `version` names
/// an extra version's file (D186).
async fn forget_of(
    pool: &PgPool,
    movie: &MovieRow,
    file: &MovieFileRow,
    reason: &str,
    version: Option<i32>,
) -> Result<(), ApiError> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let gone = match version {
        None => movies::delete_movie_files(&mut *transaction, &[file.id]).await?,
        Some(_) => movies::delete_movie_version_files(&mut *transaction, &[file.id]).await?,
    };
    if gone == 0 {
        return Ok(());
    }
    deleted_history_of(&mut transaction, &movie.path, file, reason, version).await?;
    transaction.commit().await?;
    Ok(())
}

/// Radarr's `movieFileDeleted` history row for a file whose record is
/// gone, with Radarr's `DeleteMediaFileReason` (`Manual`, `Upgrade`, ...),
/// its `MovieFileDeletedEvent` notice (D166), and but for an upgrade,
/// Radarr's `AutoUnmonitorPreviouslyDownloadedMovies` (D171).
pub(crate) async fn deleted_history(
    connection: &mut PgConnection,
    movie_path: &str,
    file: &MovieFileRow,
    reason: &str,
) -> Result<i32, sqlx::Error> {
    deleted_history_of(connection, movie_path, file, reason, None).await
}

/// [`deleted_history`] for the main file (`version` `None`) or an extra
/// version's (D186): a version's row is linked to it, and a version's
/// file going doesn't unmonitor the movie.
pub(crate) async fn deleted_history_of(
    connection: &mut PgConnection,
    movie_path: &str,
    file: &MovieFileRow,
    reason: &str,
    version: Option<i32>,
) -> Result<i32, sqlx::Error> {
    let path = FilePath::new(movie_path).join(&file.relative_path);
    let mut data = serde_json::Map::new();
    data.insert("reason".to_owned(), json!(reason));
    if let Some(group) = &file.release_group {
        data.insert("releaseGroup".to_owned(), json!(group));
    }
    data.insert("size".to_owned(), json!(file.size.to_string()));
    data.insert(
        "indexerFlags".to_owned(),
        json!(flag_names(file.indexer_flags)),
    );
    let history_id = NewMovieHistory {
        movie_id: file.movie_id,
        event_type: MovieHistoryEvent::MovieFileDeleted,
        quality_id: file.quality_id,
        revision_version: file.revision_version,
        revision_real: file.revision_real,
        revision_is_repack: file.revision_is_repack,
        source_title: path.to_string_lossy().into_owned(),
        download_id: None,
        languages: file.languages.clone(),
        data: Value::Object(data),
    }
    .insert(&mut *connection)
    .await?;
    if let Some(version) = version {
        movies::link_history_version(&mut *connection, history_id, version).await?;
    }
    let event = if reason == "Upgrade" {
        denkeeper_notifications::Event::MovieFileDeleteForUpgrade
    } else {
        denkeeper_notifications::Event::MovieFileDelete
    };
    let mut notice =
        crate::notifications::notice_builder::movie_notice(connection, event, file.movie_id)
            .await?;
    notice.file = Some(crate::notifications::notice_builder::movie_notice_file(
        movie_path, file,
    ));
    notice.delete_reason = Some(reason.to_owned());
    crate::notifications::notice_builder::queue(connection, &notice).await?;
    if reason != "Upgrade"
        && version.is_none()
        && crate::media_settings::movie_media_management(&mut *connection)
            .await?
            .auto_unmonitor_previously_downloaded_movies
    {
        movies::set_movie_monitored(&mut *connection, file.movie_id, false).await?;
    }
    Ok(history_id)
}

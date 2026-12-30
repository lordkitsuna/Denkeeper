//! Radarr's `/api/v3/moviefile` (its `MovieFileController`; D141): list,
//! get, edit and delete movie files, one or in bulk. Deleting a file
//! removes it from disk (Radarr's `MediaFileDeletionService
//! .DeleteMovieFile`, in `import::movie_file_deletion`) with
//! `movieFileDeleted` history.

use std::path::Path as FilePath;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::{MovieFileListResource, MovieFileRequest, MovieFileResource};
use denkeeper_db::movies::{self, MovieFileEdit, MovieFileRow, MovieRow};
use denkeeper_db::sqlx::{Connection, PgPool};
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_parser::movie_title_parser::movie_scene_title;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::movie_history_routes::RecordedMovies;
use crate::api::query::Query;
use crate::import::movie_file_deletion::{self, DeleteMovieFileError};
use crate::movie_search::movie_decision::stored_quality;
use crate::movie_search::movie_json::{languages_json, quality_json};

/// Radarr's `Language.Any` and `Language.Original`, never stored on a
/// file by the editors.
const ANY: i32 = -1;
const ORIGINAL: i32 = -2;

impl From<DeleteMovieFileError> for ApiError {
    fn from(error: DeleteMovieFileError) -> Self {
        match error {
            DeleteMovieFileError::RootFolder(message) => Self::Conflict(message),
            DeleteMovieFileError::Disk => Self::Internal(error.to_string()),
            DeleteMovieFileError::Database(error) => error.into(),
            DeleteMovieFileError::Task(error) => Self::Internal(error.to_string()),
        }
    }
}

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
        // The stored model isn't Radarr's `MediaInfoResource`; that
        // formatting comes later (D241).
        media_info: None,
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
    movie_file_deletion::delete_files(&api.pool, &[file]).await?;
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
    movie_file_deletion::delete_files(&api.pool, &files).await?;
    Ok(Json(json!({})))
}

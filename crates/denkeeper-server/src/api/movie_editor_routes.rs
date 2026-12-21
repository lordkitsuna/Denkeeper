//! `/api/v3/movie/editor` (Radarr's `MovieEditorController` and
//! `MovieEditorValidator`; D153): bulk edit and bulk delete of movies.

use std::path::Path as FilePath;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use denkeeper_api::{MovieResource, ValidationFailure, parse_minimum_availability};
use denkeeper_db::commands::{self, Priority, Trigger};
use denkeeper_db::library;
use denkeeper_db::movies::{self, MovieSettings};
use denkeeper_organizer::movie_file_name_builder::movie_folder;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::movie_routes::{profile_exists, remove_movie, resources};
use crate::api::series_edit::read_body;
use crate::disk;
use crate::import::movie_import_download::naming_movie_of;

/// Radarr's `MovieEditorResource`; anything `None` stays as it is.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MovieEditorRequest {
    movie_ids: Vec<i32>,
    monitored: Option<bool>,
    quality_profile_id: Option<i32>,
    minimum_availability: Option<String>,
    root_folder_path: Option<String>,
    tags: Option<Vec<i32>>,
    apply_tags: Option<String>,
    move_files: bool,
    delete_files: bool,
    add_import_exclusion: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApplyTags {
    Add,
    Remove,
    Replace,
}

fn apply_tags(text: Option<&str>) -> Result<ApplyTags, ApiError> {
    match text.map(str::trim) {
        None | Some("") => Ok(ApplyTags::Add),
        Some(text) if text.eq_ignore_ascii_case("add") => Ok(ApplyTags::Add),
        Some(text) if text.eq_ignore_ascii_case("remove") => Ok(ApplyTags::Remove),
        Some(text) if text.eq_ignore_ascii_case("replace") => Ok(ApplyTags::Replace),
        Some(text) => Err(ApiError::BadRequest(format!("Invalid applyTags: {text}"))),
    }
}

/// A movie's tags after the request's.
fn new_tags(current: &[i32], tags: &[i32], apply: ApplyTags) -> Vec<i32> {
    let mut new: Vec<i32> = match apply {
        ApplyTags::Add => current.iter().chain(tags).copied().collect(),
        ApplyTags::Remove => current
            .iter()
            .copied()
            .filter(|tag| !tags.contains(tag))
            .collect(),
        ApplyTags::Replace => tags.to_vec(),
    };
    new.sort_unstable();
    new.dedup();
    new
}

/// Radarr's `MovieEditorValidator` over what the request changes: the root
/// folder (a valid path of a movie root folder) and the quality profile,
/// and the tags (which Radarr doesn't check; a missing tag would fail the
/// foreign key).
async fn failures(
    api: &ApiState,
    request: &MovieEditorRequest,
) -> Result<Vec<ValidationFailure>, ApiError> {
    let mut failures = Vec::new();
    if let Some(root) = request
        .root_folder_path
        .as_deref()
        .filter(|root| !root.trim().is_empty())
    {
        if !disk::is_valid_path(root) {
            failures.push(ValidationFailure::rule(
                "RootFolderPath",
                "PathValidator",
                format!("Invalid Path: '{root}'"),
                json!(root),
            ));
        } else {
            let clean = disk::clean_path(root);
            let roots = library::movie_root_folders(&api.pool).await?;
            if !roots.iter().any(|folder| folder.path == clean) {
                failures.push(ValidationFailure::rule(
                    "RootFolderPath",
                    "RootFolderExistsValidator",
                    format!("Root folder '{root}' does not exist"),
                    json!(root),
                ));
            }
        }
    }
    if let Some(profile) = request.quality_profile_id {
        if profile <= 0 {
            failures.push(ValidationFailure::rule(
                "QualityProfileId",
                "GreaterThanValidator",
                "'Quality Profile Id' must be greater than '0'.".to_owned(),
                json!(profile),
            ));
        } else if !profile_exists(api, profile).await? {
            failures.push(ValidationFailure::rule(
                "QualityProfileId",
                "QualityProfileExistsValidator",
                "Quality Profile does not exist".to_owned(),
                json!(profile),
            ));
        }
    }
    if let Some(tags) = &request.tags {
        let missing = library::missing_tags(&api.pool, tags).await?;
        if !missing.is_empty() {
            let list: Vec<String> = missing.iter().map(ToString::to_string).collect();
            failures.push(ValidationFailure::rule(
                "Tags",
                "TagExistsValidator",
                format!("Tag {} does not exist", list.join(", ")),
                json!(tags),
            ));
        }
    }
    Ok(failures)
}

/// `PUT`: 200 with the movies changed. Everything is checked first, then
/// applied in one transaction. A new root folder moves each movie's
/// folder under it: the path only (the folder name kept, Radarr's
/// `useExistingRelativeFolder`), or with `moveFiles` a queued `MoveMovie`
/// per movie to the folder the naming settings give (Radarr queues one
/// `BulkMoveMovie`; D145); a movie already being moved keeps its path.
/// Unknown ids are skipped.
pub async fn update(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Vec<MovieResource>>, ApiError> {
    let request: MovieEditorRequest = read_body(&headers, &body, "movie editor")?;
    let apply = apply_tags(request.apply_tags.as_deref())?;
    let minimum =
        match request.minimum_availability.as_deref() {
            None => None,
            Some(text) => Some(parse_minimum_availability(text).ok_or_else(|| {
                ApiError::BadRequest(format!("Invalid minimumAvailability: {text}"))
            })?),
        };
    let failures = failures(&api, &request).await?;
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    let root = request
        .root_folder_path
        .as_deref()
        .filter(|root| !root.trim().is_empty())
        .map(disk::clean_path);
    let naming = movies::movie_naming_config(&api.pool).await?;
    let mut rows = Vec::with_capacity(request.movie_ids.len());
    for id in &request.movie_ids {
        if let Some(row) = movies::movie(&api.pool, *id).await?
            && !rows
                .iter()
                .any(|known: &movies::MovieRow| known.id == row.id)
        {
            rows.push(row);
        }
    }
    // The folder names first: they read the database outside the
    // transaction.
    let mut folders = Vec::with_capacity(rows.len());
    for row in &rows {
        folders.push(if root.is_some() && request.move_files {
            Some(movie_folder(
                &naming,
                &naming_movie_of(&api.pool, row).await?,
            ))
        } else {
            None
        });
    }
    let mut transaction = api.pool.begin().await?;
    for (row, folder) in rows.iter().zip(folders) {
        let Some((stored_path, pending)) =
            movies::movie_path_for_move(&mut transaction, row.id).await?
        else {
            continue;
        };
        let mut path = stored_path.clone();
        let mut destination = None;
        if let Some(root) = &root {
            if pending.is_some() {
                tracing::warn!(
                    movie_id = row.id,
                    "movie is already being moved; path not changed"
                );
            } else if let Some(folder) = folder {
                destination = Some(disk::clean_path(
                    &FilePath::new(root).join(folder).to_string_lossy(),
                ));
            } else {
                let name = FilePath::new(&stored_path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                path = disk::clean_path(&FilePath::new(root).join(name).to_string_lossy());
            }
        }
        movies::update_movie_settings(
            &mut transaction,
            row.id,
            &MovieSettings {
                monitored: request.monitored.unwrap_or(row.monitored),
                minimum_availability: minimum
                    .map_or_else(|| row.minimum_availability.clone(), str::to_owned),
                quality_profile_id: request.quality_profile_id.unwrap_or(row.quality_profile_id),
                path,
                tags: request
                    .tags
                    .as_deref()
                    .map_or_else(|| row.tags.clone(), |tags| new_tags(&row.tags, tags, apply)),
            },
        )
        .await?;
        if let Some(destination) = destination
            && destination != disk::clean_path(&stored_path)
        {
            movies::set_movie_pending_path(&mut transaction, row.id, &destination).await?;
            let command = api
                .registry
                .new_command(
                    "MoveMovie",
                    json!({"movieId": row.id, "sourcePath": stored_path, "destinationPath": destination}),
                    Priority::Normal,
                    Trigger::Manual,
                )
                .map_err(|unknown| ApiError::Internal(format!("Unknown command: {}", unknown.0)))?;
            commands::push_in(&mut transaction, &command).await?;
        }
    }
    transaction.commit().await?;
    tracing::info!(count = rows.len(), "movies edited in bulk");
    let ids: Vec<i32> = rows.iter().map(|row| row.id).collect();
    // Radarr's `UpdateTags` in `UpdateMovie(list)` (D173).
    crate::auto_tagging::apply::apply_movie_auto_tags(&api.pool, &ids).await?;
    let mut stored = Vec::with_capacity(ids.len());
    for id in &ids {
        if let Some(row) = movies::movie(&api.pool, *id).await? {
            stored.push(row);
        }
    }
    Ok(Json(resources(&api, &stored).await?))
}

/// `DELETE`: 200 with `{}`; each movie as `DELETE /api/v3/movie/{id}` with
/// the request's `deleteFiles` and `addImportExclusion` (D159); unknown
/// ids are skipped.
pub async fn delete(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: MovieEditorRequest = read_body(&headers, &body, "movie editor")?;
    for id in &request.movie_ids {
        remove_movie(
            &api.pool,
            *id,
            request.delete_files,
            request.add_import_exclusion,
        )
        .await?;
    }
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_added_removed_or_replaced() {
        assert_eq!(new_tags(&[3, 1], &[2, 1], ApplyTags::Add), [1, 2, 3]);
        assert_eq!(new_tags(&[3, 1], &[1], ApplyTags::Remove), [3]);
        assert_eq!(new_tags(&[3, 1], &[5], ApplyTags::Replace), [5]);
        assert_eq!(apply_tags(None).unwrap(), ApplyTags::Add);
        assert_eq!(apply_tags(Some("REPLACE")).unwrap(), ApplyTags::Replace);
        assert!(apply_tags(Some("merge")).is_err());
    }
}

//! `/api/v1/artist/editor` (Lidarr's `ArtistEditorController` and
//! `ArtistEditorValidator`; D177): bulk edit and bulk delete of artists.

use std::path::Path as FilePath;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::ValidationFailure;
use denkeeper_db::library;
use denkeeper_db::music::{self, ArtistEdit};
use denkeeper_organizer::track_file_name_builder::{NamingArtist, artist_folder};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::{monitor_new_items, queue_artist_move, remove_artist, resources};
use crate::api::series_edit::read_body;
use crate::disk;

/// Lidarr's `ArtistEditorResource`; anything `None` stays as it is.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ArtistEditorRequest {
    artist_ids: Vec<i32>,
    monitored: Option<bool>,
    monitor_new_items: Option<String>,
    quality_profile_id: Option<i32>,
    metadata_profile_id: Option<i32>,
    root_folder_path: Option<String>,
    tags: Option<Vec<i32>>,
    apply_tags: Option<String>,
    move_files: bool,
    delete_files: bool,
    add_import_list_exclusion: bool,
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

/// An artist's tags after the request's.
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

/// Lidarr's `ArtistEditorValidator` over what the request changes: the
/// root folder (a valid path of a music root folder) and the profiles;
/// and the tags (which Lidarr doesn't check; a missing tag would fail
/// the foreign key).
async fn failures(
    api: &ApiState,
    request: &ArtistEditorRequest,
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
            let roots = music::music_root_folders(&api.pool).await?;
            if !roots
                .iter()
                .any(|folder| disk::clean_path(&folder.path) == clean)
            {
                failures.push(ValidationFailure::rule(
                    "RootFolderPath",
                    "RootFolderExistsValidator",
                    format!("Root folder '{root}' does not exist"),
                    json!(root),
                ));
            }
        }
    }
    let qualities = music::music_quality_profiles(&api.pool).await?;
    let metadatas = music::music_metadata_profiles(&api.pool).await?;
    for (field, display, value, known, code, message) in [
        (
            "QualityProfileId",
            "Quality Profile Id",
            request.quality_profile_id,
            request
                .quality_profile_id
                .is_some_and(|id| qualities.iter().any(|profile| profile.id == id)),
            "QualityProfileExistsValidator",
            "Quality Profile does not exist",
        ),
        (
            "MetadataProfileId",
            "Metadata Profile Id",
            request.metadata_profile_id,
            request
                .metadata_profile_id
                .is_some_and(|id| metadatas.iter().any(|profile| profile.id == id)),
            "MetadataProfileExistsValidator",
            "Metadata profile does not exist",
        ),
    ] {
        let Some(value) = value else {
            continue;
        };
        if value <= 0 {
            failures.push(ValidationFailure::rule(
                field,
                "GreaterThanValidator",
                format!("'{display}' must be greater than '0'."),
                json!(value),
            ));
        } else if !known {
            failures.push(ValidationFailure::rule(
                field,
                code,
                message.to_owned(),
                json!(value),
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

/// `PUT`: 202 with the artists changed. Everything is checked first,
/// then applied in one transaction. A new root folder moves each
/// artist's folder under it: the path only (the folder name kept,
/// Lidarr's `useExistingRelativeFolder`; the track files' paths follow),
/// or with `moveFiles` a queued `MoveArtist` per artist to the folder
/// the naming settings give (Lidarr queues one `BulkMoveArtist`); an
/// artist already being moved keeps its path. Unknown ids are skipped.
pub async fn update(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let request: ArtistEditorRequest = read_body(&headers, &body, "artist editor")?;
    let apply = apply_tags(request.apply_tags.as_deref())?;
    let failures = failures(&api, &request).await?;
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    let root = request
        .root_folder_path
        .as_deref()
        .filter(|root| !root.trim().is_empty())
        .map(disk::clean_path);
    let naming = music::music_naming_config(&api.pool).await?;
    let mut artists = Vec::with_capacity(request.artist_ids.len());
    for id in &request.artist_ids {
        if let Some(artist) = music::artist_views(&api.pool, Some(*id)).await?.pop()
            && !artists
                .iter()
                .any(|known: &music::ArtistView| known.id == artist.id)
        {
            artists.push(artist);
        }
    }
    let mut transaction = api.pool.begin().await?;
    for artist in &artists {
        let Some((stored_path, pending)) =
            music::artist_path_for_move(&mut transaction, artist.id).await?
        else {
            continue;
        };
        let mut path = stored_path.clone();
        let mut destination = None;
        if let Some(root) = &root {
            if pending.is_some() {
                tracing::warn!(
                    artist_id = artist.id,
                    "artist is already being moved; path not changed"
                );
            } else if request.move_files {
                let folder = artist_folder(
                    &naming,
                    &NamingArtist {
                        name: artist.name.clone(),
                        sort_name: artist.metadata_sort_name.clone(),
                        disambiguation: Some(artist.disambiguation.clone()),
                        genres: artist.genres.clone(),
                        foreign_artist_id: artist.foreign_artist_id.clone(),
                    },
                );
                destination = Some(disk::clean_path(
                    &FilePath::new(root).join(folder).to_string_lossy(),
                ));
            } else {
                let name = FilePath::new(&stored_path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                path = disk::clean_path(&FilePath::new(root).join(name).to_string_lossy());
                if path != disk::clean_path(&stored_path) {
                    music::repath_track_files(&mut transaction, &stored_path, &path).await?;
                }
            }
        }
        music::update_artist(
            &mut transaction,
            artist.id,
            &ArtistEdit {
                path,
                monitored: request.monitored.unwrap_or(artist.monitored),
                monitor_new_items: request.monitor_new_items.as_deref().map_or_else(
                    || artist.monitor_new_items.clone(),
                    |text| monitor_new_items(Some(text)),
                ),
                quality_profile_id: request
                    .quality_profile_id
                    .unwrap_or(artist.quality_profile_id),
                metadata_profile_id: request
                    .metadata_profile_id
                    .unwrap_or(artist.metadata_profile_id),
                tags: request.tags.as_deref().map_or_else(
                    || artist.tags.clone(),
                    |tags| new_tags(&artist.tags, tags, apply),
                ),
            },
        )
        .await?;
        if let Some(destination) = destination
            && destination != disk::clean_path(&stored_path)
        {
            queue_artist_move(
                &api,
                &mut transaction,
                artist.id,
                &stored_path,
                &destination,
            )
            .await?;
        }
    }
    transaction.commit().await?;
    tracing::info!(count = artists.len(), "artists edited in bulk");
    let ids: Vec<i32> = artists.iter().map(|artist| artist.id).collect();
    Ok((StatusCode::ACCEPTED, Json(resources(&api, &ids).await?)).into_response())
}

/// `DELETE`: 200 with `{}`; each artist as `DELETE /api/v1/artist/{id}`
/// with the request's `deleteFiles` and `addImportListExclusion`. Unknown
/// ids are skipped.
pub async fn delete(
    State(api): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let request: ArtistEditorRequest = read_body(&headers, &body, "artist editor")?;
    for id in &request.artist_ids {
        remove_artist(
            &api,
            *id,
            request.delete_files,
            request.add_import_list_exclusion,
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
        assert_eq!(apply_tags(Some("REPLACE")).unwrap(), ApplyTags::Replace);
        assert!(apply_tags(Some("merge")).is_err());
    }
}

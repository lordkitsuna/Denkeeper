//! `/api/v1/artist/editor` (Lidarr's `ArtistEditorController` and
//! `ArtistEditorValidator`; D177): bulk edit and bulk delete of artists.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::ValidationFailure;
use denkeeper_db::music::{self, ArtistEdit};
use denkeeper_organizer::track_file_name_builder::{NamingArtist, artist_folder};
use denkeeper_profiles::Library;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::artist_routes::{MonitorNewItems, queue_artist_move, remove_artist, resources};
use crate::api::body::read_body;
use crate::api::editor_common::{self, ApplyTags};
use crate::disk;

/// Lidarr's `ArtistEditorResource`; anything `None` stays as it is.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ArtistEditorRequest {
    artist_ids: Vec<i32>,
    monitored: Option<bool>,
    monitor_new_items: Option<MonitorNewItems>,
    quality_profile_id: Option<i32>,
    metadata_profile_id: Option<i32>,
    root_folder_path: Option<String>,
    tags: Option<Vec<i32>>,
    apply_tags: Option<String>,
    move_files: bool,
    delete_files: bool,
    add_import_list_exclusion: bool,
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
    if let Some(root) = editor_common::requested_root(request.root_folder_path.as_deref())
        && let Some(failure) =
            editor_common::root_folder_failure(&api.pool, Library::Music, root).await?
    {
        failures.push(failure);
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
    if let Some(tags) = &request.tags
        && let Some(failure) = editor_common::tags_failure(&api.pool, tags).await?
    {
        failures.push(failure);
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
    let apply = ApplyTags::parse(request.apply_tags.as_deref())?;
    let failures = failures(&api, &request).await?;
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    let root =
        editor_common::requested_root(request.root_folder_path.as_deref()).map(disk::clean_path);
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
                destination = Some(editor_common::under_root(root, &folder));
            } else {
                path = editor_common::rehome(root, &stored_path);
                if path != disk::clean_path(&stored_path) {
                    music::repath_track_files(
                        &mut transaction,
                        &disk::clean_path(&stored_path),
                        &path,
                    )
                    .await?;
                }
            }
        }
        music::update_artist(
            &mut transaction,
            artist.id,
            &ArtistEdit {
                path,
                monitored: request.monitored.unwrap_or(artist.monitored),
                monitor_new_items: request.monitor_new_items.map_or_else(
                    || artist.monitor_new_items.clone(),
                    |value| value.name().to_owned(),
                ),
                quality_profile_id: request
                    .quality_profile_id
                    .unwrap_or(artist.quality_profile_id),
                metadata_profile_id: request
                    .metadata_profile_id
                    .unwrap_or(artist.metadata_profile_id),
                tags: request.tags.as_deref().map_or_else(
                    || artist.tags.clone(),
                    |tags| apply.apply(&artist.tags, tags),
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

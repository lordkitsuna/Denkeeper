//! Lidarr's `/api/v1/rename` (its `RenameTrackController`; D177): what
//! renaming an artist's or an album's track files would change. Ported
//! from Lidarr's `RenameTrackController` and `RenameTrackResource`
//! (GPLv3, Copyright Team Lidarr).

use axum::Json;
use axum::extract::{RawQuery, State};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::music_import::track_rename::track_rename_previews;

/// The previews of `artistId` (one album's with `albumId`); 404 for an
/// artist that isn't there, as Lidarr's.
pub async fn previews(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let artist_id = query.int("artistId")?.unwrap_or(0);
    let album_id = query.int("albumId")?;
    let previews = track_rename_previews(&api.pool, artist_id, album_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(
        previews
            .into_iter()
            .map(|preview| {
                json!({
                    "id": 0,
                    "artistId": preview.artist_id,
                    "albumId": preview.album_id,
                    "trackNumbers": preview.track_numbers,
                    "trackFileId": preview.track_file_id,
                    "existingPath": preview.existing_path,
                    "newPath": preview.new_path,
                })
            })
            .collect(),
    ))
}

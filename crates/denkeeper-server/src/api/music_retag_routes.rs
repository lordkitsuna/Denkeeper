//! Lidarr's `/api/v1/retag` (its `RetagTrackController`; D177): the
//! files whose tags a retag of an artist or an album would change, and
//! how. Ported from Lidarr's `RetagTrackController` and
//! `RetagTrackResource` (GPLv3, Copyright Team Lidarr).

use axum::Json;
use axum::extract::{RawQuery, State};
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::music_import::track_retag::retag_previews;

/// The previews of `artistId`, or of one album with `albumId`; an
/// unknown artist or album has none, as Lidarr's.
pub async fn previews(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<Value>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let artist_id = query.int("artistId")?.unwrap_or(0);
    let album_id = query.int("albumId")?;
    let previews = retag_previews(&api.pool, &api.folders, artist_id, album_id).await?;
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
                    "path": preview.path,
                    "changes": preview.changes.iter().map(|(field, old, new)| json!({
                        "field": field, "oldValue": old, "newValue": new,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    ))
}

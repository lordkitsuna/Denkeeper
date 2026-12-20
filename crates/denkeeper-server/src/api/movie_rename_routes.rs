//! Radarr's `/api/v3/rename` (its `RenameMovieController`; D143): what
//! renaming the movies' files would change.

use axum::Json;
use axum::extract::{RawQuery, State};
use denkeeper_api::RenameMovieResource;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;
use crate::import::movie_rename::movie_rename_previews;

/// The previews of each `movieId`; 400 without one, as Radarr.
pub async fn previews(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<RenameMovieResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let ids = query.ints("movieId")?;
    if ids.is_empty() {
        return Err(ApiError::BadRequest("movieId must be provided".to_owned()));
    }
    Ok(Json(
        movie_rename_previews(&api.pool, &ids)
            .await?
            .into_iter()
            .map(|preview| RenameMovieResource {
                id: 0,
                movie_id: preview.movie_id,
                movie_file_id: preview.movie_file_id,
                existing_path: preview.existing_path,
                new_path: preview.new_path,
            })
            .collect(),
    ))
}

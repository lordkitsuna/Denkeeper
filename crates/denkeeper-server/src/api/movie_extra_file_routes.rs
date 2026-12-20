//! Radarr's `/api/v3/extrafile` (its `ExtraFileController`; D146): a
//! movie's extra files.

use axum::Json;
use axum::extract::{RawQuery, State};
use denkeeper_api::MovieExtraFileResource;
use denkeeper_db::movies;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::query::Query;

/// The movie's subtitles, then its metadata files, then its other
/// extras, each by path, as Radarr lists them. Without a `movieId` Radarr
/// binds 0, a movie that has none.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieExtraFileResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let movie_id = query.int("movieId")?.unwrap_or(0);
    let mut files = movies::movie_extra_files(&api.pool, movie_id).await?;
    let rank = |kind: &str| match kind {
        "subtitle" => 0,
        "metadata" => 1,
        _ => 2,
    };
    // Stable: the rows come by path.
    files.sort_by_key(|file| rank(&file.kind));
    Ok(Json(
        files
            .into_iter()
            .map(|file| {
                let subtitle = file.kind == "subtitle";
                MovieExtraFileResource {
                    id: file.id,
                    movie_id: file.movie_id,
                    movie_file_id: file.movie_file_id,
                    relative_path: file.relative_path,
                    extension: file.extension,
                    language_tags: subtitle.then_some(file.language_tags),
                    title: if subtitle { file.title } else { None },
                    kind: file.kind,
                }
            })
            .collect(),
    ))
}

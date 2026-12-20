//! `/api/v5/mediacover/{seriesId}/{filename}` (upstream's v5
//! `MediaCoverController`; D67): a series' cover from disk, or its full
//! size when the size asked for isn't there; Radarr's
//! `/api/v3/mediacover/{movieId}/{filename}` the same for a movie (D147).

use axum::body::Body;
use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::media_cover;

/// The cover file, `image/jpeg`; 404 when there is none. Shared with the
/// UI's `/MediaCover/{seriesId}/{filename}`, the address series resources
/// carry.
pub async fn cover(Path((series_id, name)): Path<(i32, String)>) -> Response {
    serve(media_cover::root_folder(), series_id, name).await
}

/// A movie's cover, as [`cover`]. Shared with the UI's
/// `/MediaCover/Movies/{movieId}/{filename}`, the address movie resources
/// carry.
pub async fn movie_cover(Path((movie_id, name)): Path<(i32, String)>) -> Response {
    serve(
        media_cover::movie_root(&media_cover::root_folder()),
        movie_id,
        name,
    )
    .await
}

async fn serve(root: std::path::PathBuf, id: i32, name: String) -> Response {
    let file = tokio::task::spawn_blocking(move || {
        let path = media_cover::cover_file(&root, id, &name)?;
        std::fs::read(path).ok()
    })
    .await
    .ok()
    .flatten();
    match file {
        Some(bytes) => (
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                // The addresses carry `lastWrite`, so a new cover is a new URL.
                (header::CACHE_CONTROL, "private, max-age=86400"),
            ],
            Body::from(bytes),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

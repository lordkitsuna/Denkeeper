//! `/api/v5/mediacover/{seriesId}/{filename}` (upstream's v5
//! `MediaCoverController`; D67): a series' cover from disk, or its full
//! size when the size asked for isn't there.

use axum::body::Body;
use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::media_cover;

/// The cover file, `image/jpeg`; 404 when there is none. Shared with the
/// UI's `/MediaCover/{seriesId}/{filename}`, the address series resources
/// carry.
pub async fn cover(Path((series_id, name)): Path<(i32, String)>) -> Response {
    let file = tokio::task::spawn_blocking(move || {
        let path = media_cover::cover_file(&media_cover::root_folder(), series_id, &name)?;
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

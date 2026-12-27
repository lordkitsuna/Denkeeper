//! `/api/v5/mediacover/{seriesId}/{filename}` (upstream's v5
//! `MediaCoverController`; D67): a series' cover from disk, or its full
//! size when the size asked for isn't there; Radarr's
//! `/api/v3/mediacover/{movieId}/{filename}` the same for a movie (D147).

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::folders::Folders;
use crate::media_cover;

/// The cover file, `image/jpeg`; 404 when there is none. Shared with the
/// UI's `/MediaCover/{seriesId}/{filename}`, the address series resources
/// carry.
pub async fn cover(
    State(folders): State<Folders>,
    Path((series_id, name)): Path<(i32, String)>,
) -> Response {
    serve(folders.covers().to_path_buf(), series_id, name).await
}

/// A movie's cover, as [`cover`]. Shared with the UI's
/// `/MediaCover/Movies/{movieId}/{filename}`, the address movie resources
/// carry.
pub async fn movie_cover(
    State(folders): State<Folders>,
    Path((movie_id, name)): Path<(i32, String)>,
) -> Response {
    serve(media_cover::movie_root(folders.covers()), movie_id, name).await
}

/// Lidarr's `/api/v1/mediacover/artist/{artistId}/{filename}` (D177),
/// shared with `/MediaCover/Artists/{artistId}/{filename}`, the address
/// artist resources carry.
pub async fn artist_cover(
    State(folders): State<Folders>,
    Path((artist_id, name)): Path<(i32, String)>,
) -> Response {
    let root = crate::music_covers::artist_root(folders.covers());
    serve_music(root, artist_id, name).await
}

/// Lidarr's `/api/v1/mediacover/album/{albumId}/{filename}`, shared with
/// `/MediaCover/Albums/{albumId}/{filename}`.
pub async fn album_cover(
    State(folders): State<Folders>,
    Path((album_id, name)): Path<(i32, String)>,
) -> Response {
    let root = crate::music_covers::album_root(folders.covers());
    serve_music(root, album_id, name).await
}

async fn serve_music(root: std::path::PathBuf, id: i32, name: String) -> Response {
    let file = tokio::task::spawn_blocking(move || {
        let path = crate::music_covers::cover_file(&root, id, &name)?;
        let png = path.extension().is_some_and(|ext| ext == "png");
        std::fs::read(path).ok().map(|bytes| (bytes, png))
    })
    .await
    .ok()
    .flatten();
    match file {
        Some((bytes, png)) => (
            [
                (
                    header::CONTENT_TYPE,
                    if png { "image/png" } else { "image/jpeg" },
                ),
                (header::CACHE_CONTROL, "private, max-age=86400"),
            ],
            Body::from(bytes),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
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

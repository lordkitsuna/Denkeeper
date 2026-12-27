//! Routes every page uses: the live events, the posters and signing out.

use axum::Router;
use axum::routing;

use crate::ui::live_events;
use crate::ui::sign_in_pages;
use crate::ui::ui_state::UiState;

/// This area's routes, with no layer or fallback: `app::router` adds them
/// once every area is merged.
pub(super) fn routes() -> Router<UiState> {
    Router::new()
        .route("/events", routing::get(live_events::stream))
        .route(
            "/MediaCover/{series_id}/{filename}",
            routing::get(crate::api::media_cover_routes::cover),
        )
        .route(
            "/MediaCover/Movies/{movie_id}/{filename}",
            routing::get(crate::api::media_cover_routes::movie_cover),
        )
        .route(
            "/MediaCover/Artists/{artist_id}/{filename}",
            routing::get(crate::api::media_cover_routes::artist_cover),
        )
        .route(
            "/MediaCover/Albums/{album_id}/{filename}",
            routing::get(crate::api::media_cover_routes::album_cover),
        )
        .route("/logout", routing::post(sign_in_pages::logout))
}

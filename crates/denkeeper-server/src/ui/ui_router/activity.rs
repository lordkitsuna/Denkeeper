//! The Activity, Wanted and Calendar pages.

use axum::Router;
use axum::middleware;
use axum::routing;

use crate::ui::activity_pages;
use crate::ui::calendar_page;
use crate::ui::cleanup_page;
use crate::ui::manual_import_page;
use crate::ui::movie_wanted_pages;
use crate::ui::music_wanted_pages;
use crate::ui::ui_access;
use crate::ui::ui_state::UiState;
use crate::ui::wanted_pages;

/// This area's routes, with no layer or fallback: `app::router` adds them
/// once every area is merged.
pub(super) fn routes() -> Router<UiState> {
    Router::new()
        .merge(activity())
        .merge(wanted())
        .merge(calendar())
}

/// The queue, history, blocklist and cleanup (`/activity`).
fn activity() -> Router<UiState> {
    Router::new()
        .route("/activity/queue", routing::get(activity_pages::queue))
        .route(
            "/activity/queue/refresh",
            routing::post(activity_pages::refresh_queue),
        )
        .route(
            "/activity/queue/bulk",
            routing::post(activity_pages::bulk_queue),
        )
        .route(
            "/activity/queue/{id}/remove",
            routing::post(activity_pages::remove_from_queue),
        )
        .route(
            "/activity/queue/{id}/grab",
            routing::post(activity_pages::grab_from_queue),
        )
        .route(
            "/activity/queue/{id}/importanyway",
            routing::post(activity_pages::import_anyway),
        )
        .route(
            "/activity/queue/{id}/removenow",
            routing::post(activity_pages::remove_now),
        )
        .route(
            "/activity/queue/{id}/removelater",
            routing::post(activity_pages::remove_later),
        )
        .route("/activity/history", routing::get(activity_pages::history))
        .route(
            "/activity/history/{id}/failed",
            routing::post(activity_pages::mark_failed),
        )
        .route(
            "/activity/blocklist",
            routing::get(activity_pages::blocklist),
        )
        .route(
            "/activity/blocklist/bulk",
            routing::post(activity_pages::bulk_blocklist),
        )
        .route(
            "/activity/blocklist/clear",
            routing::post(activity_pages::clear_blocklist),
        )
        .route(
            "/activity/blocklist/{id}/remove",
            routing::post(activity_pages::remove_from_blocklist),
        )
        .route(
            "/activity/cleanup",
            routing::get(cleanup_page::show)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/activity/cleanup/confirm",
            routing::post(cleanup_page::confirm),
        )
        .route(
            "/activity/cleanup/remove",
            routing::post(cleanup_page::remove),
        )
}

/// Missing and cutoff unmet items of the three libraries, and manual import.
fn wanted() -> Router<UiState> {
    Router::new()
        .route("/wanted/missing", routing::get(wanted_pages::missing))
        .route(
            "/wanted/cutoffunmet",
            routing::get(wanted_pages::cutoff_unmet),
        )
        .route("/wanted/search", routing::post(wanted_pages::search))
        .route("/wanted/selected", routing::post(wanted_pages::selected))
        .route(
            "/wanted/movies/missing",
            routing::get(movie_wanted_pages::missing),
        )
        .route(
            "/wanted/movies/cutoffunmet",
            routing::get(movie_wanted_pages::cutoff_unmet),
        )
        .route(
            "/wanted/movies/search",
            routing::post(movie_wanted_pages::search),
        )
        .route(
            "/wanted/movies/selected",
            routing::post(movie_wanted_pages::selected),
        )
        .route(
            "/wanted/music/missing",
            routing::get(music_wanted_pages::missing),
        )
        .route(
            "/wanted/music/cutoffunmet",
            routing::get(music_wanted_pages::cutoff_unmet),
        )
        .route(
            "/wanted/music/search",
            routing::post(music_wanted_pages::search),
        )
        .route(
            "/wanted/music/selected",
            routing::post(music_wanted_pages::selected),
        )
        .route(
            "/wanted/import",
            routing::get(manual_import_page::page)
                .post(manual_import_page::submit)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
}

/// The calendar and its search for missing items.
fn calendar() -> Router<UiState> {
    Router::new()
        .route("/calendar", routing::get(calendar_page::calendar))
        .route(
            "/calendar/search",
            routing::post(calendar_page::search_missing),
        )
}

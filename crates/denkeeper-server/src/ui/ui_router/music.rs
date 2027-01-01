//! The music pages (`/music`).

use axum::Router;
use axum::middleware;
use axum::routing;

use crate::ui::interactive_search_page;
use crate::ui::music_import_page;
use crate::ui::music_library_import_page;
use crate::ui::music_organize_page;
use crate::ui::music_pages;
use crate::ui::ui_access;
use crate::ui::ui_state::UiState;

/// This area's routes, with no layer or fallback: `app::router` adds them
/// once every area is merged.
pub(super) fn routes() -> Router<UiState> {
    Router::new()
        .merge(index())
        .merge(add())
        .merge(albums())
        .merge(artists())
}

/// The artist index.
fn index() -> Router<UiState> {
    Router::new().route("/music", routing::get(music_pages::index))
}

/// Adding artists and albums, library import and manual import.
fn add() -> Router<UiState> {
    Router::new()
        .route(
            "/music/add",
            routing::get(music_pages::show_add)
                .post(music_pages::add)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route("/music/add/album", routing::post(music_pages::add_album))
        .route(
            "/music/import",
            routing::get(music_import_page::page)
                .post(music_import_page::submit)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/music/libraryimport",
            routing::get(music_library_import_page::page)
                .post(music_library_import_page::submit)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
}

/// An album's page, monitoring, release, interactive search and files.
fn albums() -> Router<UiState> {
    Router::new()
        .route("/music/album/{mbid}", routing::get(music_pages::album))
        .route(
            "/music/album/{mbid}/monitor",
            routing::post(music_pages::monitor_album_page),
        )
        .route(
            "/music/album/{mbid}/release",
            routing::post(music_pages::choose_release),
        )
        .route(
            "/music/album/{mbid}/search",
            routing::get(interactive_search_page::show_album)
                .post(music_pages::search_album)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/music/album/{mbid}/search/grab",
            routing::post(interactive_search_page::grab_album),
        )
        .route(
            "/music/album/{mbid}/file/{file_id}/delete",
            routing::post(music_pages::delete_track_file),
        )
}

/// An artist's details, monitoring, organizing and editing.
fn artists() -> Router<UiState> {
    Router::new()
        .route(
            "/music/{mbid}/rename",
            routing::get(music_organize_page::show_rename)
                .post(music_organize_page::rename)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/music/{mbid}/retag",
            routing::get(music_organize_page::show_retag)
                .post(music_organize_page::retag)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route("/music/{mbid}", routing::get(music_pages::details))
        .route("/music/{mbid}/monitor", routing::post(music_pages::monitor))
        .route("/music/{mbid}/refresh", routing::post(music_pages::refresh))
        .route("/music/{mbid}/search", routing::post(music_pages::search))
        .route(
            "/music/{mbid}/album/{id}/monitor",
            routing::post(music_pages::monitor_album),
        )
        .route(
            "/music/{mbid}/albums/monitor",
            routing::post(music_pages::monitor_album_type),
        )
        .route(
            "/music/{mbid}/edit",
            routing::get(music_pages::show_edit).post(music_pages::save_edit),
        )
        .route(
            "/music/{mbid}/delete",
            routing::get(music_pages::show_delete).post(music_pages::delete),
        )
}

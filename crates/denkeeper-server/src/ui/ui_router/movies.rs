//! The movie pages (`/movies`).

use axum::Router;
use axum::middleware;
use axum::routing;

use crate::ui::interactive_search_page;
use crate::ui::movie_collection_page;
use crate::ui::movie_discover_page;
use crate::ui::movie_import_page;
use crate::ui::movie_pages;
use crate::ui::movie_select_pages;
use crate::ui::movie_version_pages;
use crate::ui::series_filter_pages;
use crate::ui::ui_access;
use crate::ui::ui_state::UiState;

/// This area's routes, with no layer or fallback: `app::router` adds them
/// once every area is merged.
pub(super) fn routes() -> Router<UiState> {
    Router::new()
        .merge(versions())
        .merge(index())
        .merge(add())
        .merge(details())
}

/// A movie's versions and their interactive searches.
fn versions() -> Router<UiState> {
    Router::new()
        .route(
            "/movies/{slug}/versions",
            routing::post(movie_version_pages::add),
        )
        .route(
            "/movies/{slug}/versions/{id}",
            routing::post(movie_version_pages::update),
        )
        .route(
            "/movies/{slug}/versions/{id}/delete",
            routing::post(movie_version_pages::delete),
        )
        .route(
            "/movies/{slug}/versions/{id}/file/delete",
            routing::post(movie_version_pages::delete_file),
        )
        .route(
            "/movies/{slug}/versions/{id}/search",
            routing::get(interactive_search_page::show_movie_version)
                .post(movie_version_pages::search)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/movies/{slug}/versions/{id}/search/grab",
            routing::post(interactive_search_page::grab_movie_version),
        )
}

/// The movie index, its select mode and its custom filters.
fn index() -> Router<UiState> {
    Router::new()
        .route(
            "/movies/select",
            routing::get(movie_select_pages::reopen).post(movie_select_pages::choose),
        )
        .route(
            "/movies/select/apply",
            routing::get(movie_select_pages::reopen).post(movie_select_pages::apply),
        )
        .route(
            "/movies/filters",
            routing::get(series_filter_pages::movie_list),
        )
        .route(
            "/movies/filters/new",
            routing::get(series_filter_pages::movie_new),
        )
        .route(
            "/movies/filters/save",
            routing::post(series_filter_pages::movie_save),
        )
        .route(
            "/movies/filters/{id}",
            routing::get(series_filter_pages::movie_edit),
        )
        .route(
            "/movies/filters/{id}/delete",
            routing::post(series_filter_pages::movie_delete),
        )
        .route("/movies", routing::get(movie_pages::index))
}

/// Adding movies, manual import, collections and discovery.
fn add() -> Router<UiState> {
    Router::new()
        .route(
            "/movies/collections",
            routing::get(movie_collection_page::page),
        )
        .route(
            "/movies/collections/refresh",
            routing::post(movie_collection_page::refresh),
        )
        .route(
            "/movies/collections/{id}/edit",
            routing::get(movie_collection_page::show_edit).post(movie_collection_page::save_edit),
        )
        .route(
            "/movies/discover",
            routing::get(movie_discover_page::page)
                .post(movie_discover_page::submit)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/movies/import",
            routing::get(movie_import_page::page)
                .post(movie_import_page::submit)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/movies/add",
            routing::get(movie_pages::show_add)
                .post(movie_pages::add)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
}

/// A movie's details, interactive search, files and editing.
fn details() -> Router<UiState> {
    Router::new()
        .route("/movies/{slug}", routing::get(movie_pages::details))
        .route(
            "/movies/{slug}/search",
            routing::get(interactive_search_page::show_movie)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/movies/{slug}/search/grab",
            routing::post(interactive_search_page::grab_movie),
        )
        .route(
            "/movies/{slug}/search/blocklist",
            routing::post(interactive_search_page::blocklist_movie),
        )
        .route(
            "/movies/{slug}/monitor",
            routing::post(movie_pages::monitor),
        )
        .route(
            "/movies/{slug}/command",
            routing::post(movie_pages::command),
        )
        .route(
            "/movies/{slug}/file/{file_id}/delete",
            routing::post(movie_pages::delete_file),
        )
        .route(
            "/movies/{slug}/edit",
            routing::get(movie_pages::show_edit).post(movie_pages::save_edit),
        )
        .route(
            "/movies/{slug}/delete",
            routing::get(movie_pages::show_delete).post(movie_pages::delete),
        )
}

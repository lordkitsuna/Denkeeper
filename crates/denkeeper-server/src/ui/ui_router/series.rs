//! The series pages (`/series`, `/add`).

use axum::Router;
use axum::middleware;
use axum::routing;

use crate::ui::add_import_page;
use crate::ui::add_series_page;
use crate::ui::episode_details_page;
use crate::ui::interactive_search_page;
use crate::ui::season_pack_page;
use crate::ui::series_details_page;
use crate::ui::series_edit_page;
use crate::ui::series_filter_pages;
use crate::ui::series_index_page;
use crate::ui::series_organize_page;
use crate::ui::series_select_pages;
use crate::ui::series_version_pages;
use crate::ui::ui_access;
use crate::ui::ui_state::UiState;

/// This area's routes, with no layer or fallback: `app::router` adds them
/// once every area is merged.
pub(super) fn routes() -> Router<UiState> {
    Router::new()
        .merge(versions())
        .merge(index())
        .merge(details())
        .merge(add())
}

/// A series' versions (D186) and their interactive searches.
fn versions() -> Router<UiState> {
    Router::new()
        .route(
            "/series/{slug}/versions",
            routing::post(series_version_pages::add),
        )
        .route(
            "/series/{slug}/versions/{id}",
            routing::post(series_version_pages::update),
        )
        .route(
            "/series/{slug}/versions/{id}/delete",
            routing::post(series_version_pages::delete),
        )
        .route(
            "/series/{slug}/versions/{id}/search",
            routing::get(interactive_search_page::show_series_version)
                .post(series_version_pages::search)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/series/{slug}/versions/{id}/search/grab",
            routing::post(interactive_search_page::grab_series_version),
        )
}

/// The series index, its select mode and its custom filters.
fn index() -> Router<UiState> {
    Router::new()
        .route("/series", routing::get(series_index_page::show))
        .route(
            "/series/command",
            routing::post(series_index_page::run_command),
        )
        .route(
            "/series/columns",
            routing::post(series_index_page::set_columns),
        )
        .route(
            "/series/select",
            routing::get(series_select_pages::reopen).post(series_select_pages::choose),
        )
        .route(
            "/series/select/apply",
            routing::get(series_select_pages::reopen).post(series_select_pages::apply),
        )
        .route(
            "/series/filters",
            routing::get(series_filter_pages::series_list),
        )
        .route(
            "/series/filters/new",
            routing::get(series_filter_pages::series_new),
        )
        .route(
            "/series/filters/save",
            routing::post(series_filter_pages::series_save),
        )
        .route(
            "/series/filters/{id}",
            routing::get(series_filter_pages::series_edit),
        )
        .route(
            "/series/filters/{id}/delete",
            routing::post(series_filter_pages::series_delete),
        )
}

/// A series' details, episodes, interactive search, history, organizing and editing.
fn details() -> Router<UiState> {
    Router::new()
        .route("/series/{slug}", routing::get(series_details_page::show))
        .route(
            "/series/{slug}/search",
            routing::get(interactive_search_page::show)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/series/{slug}/search/grab",
            routing::post(interactive_search_page::grab),
        )
        .route(
            "/series/{slug}/search/blocklist",
            routing::post(interactive_search_page::blocklist),
        )
        .route(
            "/series/{slug}/history",
            routing::get(episode_details_page::series_history),
        )
        .route(
            "/series/{slug}/episode/{id}",
            routing::get(episode_details_page::show),
        )
        .route(
            "/series/{slug}/episode/{id}/delete-file",
            routing::post(episode_details_page::delete_file),
        )
        .route(
            "/series/{slug}/monitor",
            routing::post(series_details_page::monitor_series),
        )
        .route(
            "/series/{slug}/season/{number}/monitor",
            routing::post(series_details_page::monitor_season),
        )
        .route(
            "/series/{slug}/episode/{id}/monitor",
            routing::post(series_details_page::monitor_episode),
        )
        .route(
            "/series/{slug}/command",
            routing::post(series_details_page::run_command),
        )
        .route(
            "/series/{slug}/season/{number}/pack",
            routing::get(season_pack_page::show)
                .post(season_pack_page::replace)
                // Its list searches the indexers (D192, D260).
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/series/{slug}/organize",
            routing::get(series_organize_page::show)
                .post(series_organize_page::rename)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/series/{slug}/edit",
            routing::get(series_edit_page::show_edit).post(series_edit_page::save_edit),
        )
        .route(
            "/series/{slug}/delete",
            routing::get(series_edit_page::show_delete).post(series_edit_page::delete),
        )
}

/// Adding series, one by one or from a library folder.
fn add() -> Router<UiState> {
    Router::new()
        .route(
            "/add/import",
            routing::get(add_import_page::page)
                .post(add_import_page::submit)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
        .route(
            "/add/new",
            routing::get(add_series_page::show)
                .post(add_series_page::add)
                .layer(middleware::from_fn(ui_access::same_origin_navigation)),
        )
}

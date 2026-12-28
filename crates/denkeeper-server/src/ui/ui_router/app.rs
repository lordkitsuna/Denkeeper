//! The UI router: the areas' pages merged behind the viewer check, then
//! the open routes, all behind the same-origin check.

use axum::Router;
use axum::middleware;
use axum::routing;

use crate::ui::assets;
use crate::ui::other_pages;
use crate::ui::page_frame;
use crate::ui::sign_in_pages;
use crate::ui::ui_access;
use crate::ui::ui_router::activity;
use crate::ui::ui_router::movie_settings;
use crate::ui::ui_router::movies;
use crate::ui::ui_router::music;
use crate::ui::ui_router::music_settings;
use crate::ui::ui_router::series;
use crate::ui::ui_router::settings;
use crate::ui::ui_router::shared;
use crate::ui::ui_router::system;
use crate::ui::ui_state::UiState;

/// Sidebar pages with their own handlers.
const BUILT: &[&str] = &[
    "/series",
    "/movies",
    "/movies/add",
    "/movies/import",
    "/movies/collections",
    "/movies/discover",
    "/settings/movies",
    "/music",
    "/music/add",
    "/music/libraryimport",
    "/music/import",
    "/settings/music",
    "/add/new",
    "/add/import",
    "/activity/queue",
    "/activity/history",
    "/activity/blocklist",
    "/activity/cleanup",
    "/wanted/missing",
    "/wanted/cutoffunmet",
    "/wanted/import",
    "/settings",
    "/settings/mediamanagement",
    "/settings/general",
    "/settings/indexers",
    "/settings/downloadclients",
    "/settings/connect",
    "/settings/importlists",
    "/settings/metadata",
    "/settings/tags",
    "/settings/profiles",
    "/settings/quality",
    "/settings/customformats",
    "/settings/import",
    "/settings/ui",
    "/system/status",
    "/system/tasks",
    "/system/backup",
    "/system/libraryreset",
    "/system/recyclebin",
    "/system/events",
    "/system/dryrun",
    "/calendar",
    "/system/logs/files",
];

/// The UI router. Its fallback is the UI's 404 page; the caller keeps
/// `/api` and `/ping` ahead of it.
///
/// The areas' routers carry no layers or fallback of their own: the
/// viewer check and the 404 page are added once every page is merged,
/// so they cover the same routes as before the split.
pub fn router(ui: UiState) -> Router {
    let mut pages = Router::new()
        .merge(series::routes())
        .merge(movies::routes())
        .merge(music::routes())
        .merge(activity::routes())
        .merge(settings::routes())
        .merge(movie_settings::routes())
        .merge(music_settings::routes())
        .merge(system::routes())
        .merge(shared::routes());
    // Sections share their path with their first child.
    let mut placeholders = std::collections::BTreeSet::new();
    for (_, path) in page_frame::nav_pages() {
        if !BUILT.contains(&path) && placeholders.insert(path) {
            pages = pages.route(path, routing::get(other_pages::not_built));
        }
    }
    let pages = pages
        .fallback(other_pages::not_found)
        .layer(middleware::from_fn_with_state(
            ui.clone(),
            ui_access::require_viewer,
        ));

    Router::new()
        .route(
            "/login",
            routing::get(sign_in_pages::show).post(sign_in_pages::submit),
        )
        .route("/static/{name}", routing::get(assets::serve))
        // A redirect only; the page it leads to checks the viewer.
        .route("/", routing::get(other_pages::home))
        .merge(pages)
        .layer(middleware::from_fn(ui_access::same_origin))
        .with_state(ui)
}

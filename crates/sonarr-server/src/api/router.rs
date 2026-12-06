//! The `/api` routes and their API key check.

use axum::Router;
use axum::middleware;
use axum::routing;

use crate::api::api_state::ApiState;
use crate::api::{
    api_info, api_key, command_routes, episode_routes, parse_routes, root_folder_routes,
    series_add, series_edit, series_routes,
};

/// Every `/api` route, behind the API key. Unknown `/api` paths fall through to
/// the app's 404 without asking for a key, as upstream (routing runs before
/// authorization there).
pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api", routing::get(api_info::get))
        .route(
            "/api/v5/command",
            routing::get(command_routes::list).post(command_routes::create),
        )
        .route(
            "/api/v5/command/{id}",
            routing::get(command_routes::get).delete(command_routes::cancel),
        )
        .route(
            "/api/v5/rootfolder",
            routing::get(root_folder_routes::list).post(root_folder_routes::create),
        )
        .route(
            "/api/v5/rootfolder/{id}",
            routing::get(root_folder_routes::get).delete(root_folder_routes::delete),
        )
        .route(
            "/api/v5/series",
            routing::get(series_routes::list).post(series_add::create),
        )
        .route("/api/v5/parse", routing::get(parse_routes::parse))
        .route("/api/v5/series/lookup", routing::get(series_routes::lookup))
        .route(
            "/api/v5/series/{id}",
            routing::get(series_routes::get)
                .put(series_edit::update)
                .delete(series_add::delete),
        )
        .route(
            "/api/v5/series/{id}/season",
            routing::put(series_edit::update_season),
        )
        .route("/api/v5/episode", routing::get(episode_routes::list))
        .route(
            "/api/v5/episode/monitor",
            routing::put(series_edit::update_episodes),
        )
        .route(
            "/api/v5/episode/{id}",
            routing::get(episode_routes::get).put(series_edit::update_episode),
        )
        .route_layer(middleware::from_fn_with_state(
            state.api_key.clone(),
            api_key::require,
        ))
        .with_state(state)
}

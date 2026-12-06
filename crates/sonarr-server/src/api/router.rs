//! The `/api` routes and their API key check.

use axum::Router;
use axum::middleware;
use axum::routing;

use crate::api::api_state::ApiState;
use crate::api::{api_info, api_key, command_routes};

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
        .route_layer(middleware::from_fn_with_state(
            state.api_key.clone(),
            api_key::require,
        ))
        .with_state(state)
}

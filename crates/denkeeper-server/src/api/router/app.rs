//! The `/api` router: the APIs' areas merged (Sonarr's v3 under
//! `/sonarr/api/v3`, D230), then the API key check.

use axum::Router;
use axum::middleware;
use axum::routing;

use crate::api::api_state::ApiState;
use crate::api::router::sonarr_v3;
use crate::api::router::v1;
use crate::api::router::v3;
use crate::api::router::v5;
use crate::api::{api_info, api_key};

/// Every `/api` route, behind the API key. Unknown `/api` paths fall through to
/// the app's 404 without asking for a key, as upstream (routing runs before
/// authorization there).
///
/// The key check is a `route_layer`, which wraps only the routes added
/// before it: every area is merged above it.
pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api", routing::get(api_info::get))
        .merge(v5::routes())
        .merge(v3::routes())
        .merge(v1::routes())
        .merge(sonarr_v3::routes(&state))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            api_key::require,
        ))
        .with_state(state)
}

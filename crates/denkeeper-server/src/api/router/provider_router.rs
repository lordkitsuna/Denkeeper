//! One provider kind's routes, which the three APIs share.

use axum::Router;
use axum::routing;

use crate::api::api_state::ApiState;
use crate::api::provider_routes;
use crate::api::provider_routes::ProviderKind;

/// A provider kind's routes under `base` (upstream's `ProviderControllerBase`).
pub(super) fn provider_router<K: ProviderKind>(base: &str) -> Router<ApiState> {
    let router = Router::new()
        .route(
            base,
            routing::get(provider_routes::list::<K>).post(provider_routes::create::<K>),
        )
        .route(
            &format!("{base}/schema"),
            routing::get(provider_routes::schema::<K>),
        )
        .route(
            &format!("{base}/test"),
            routing::post(provider_routes::test::<K>),
        )
        .route(
            &format!("{base}/testall"),
            routing::post(provider_routes::test_all::<K>),
        )
        .route(
            &format!("{base}/action/{{name}}"),
            routing::post(provider_routes::action::<K>),
        )
        .route(
            &format!("{base}/{{id}}"),
            routing::get(provider_routes::get::<K>)
                .put(provider_routes::update::<K>)
                .delete(provider_routes::delete::<K>),
        );
    if !K::BULK {
        return router;
    }
    router.route(
        &format!("{base}/bulk"),
        routing::put(provider_routes::bulk_update::<K>).delete(provider_routes::bulk_delete::<K>),
    )
}

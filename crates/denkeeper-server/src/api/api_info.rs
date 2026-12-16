//! `GET /api`.

use axum::Json;
use denkeeper_api::ApiInfoResource;

pub async fn get() -> Json<ApiInfoResource> {
    Json(ApiInfoResource::current())
}

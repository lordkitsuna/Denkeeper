//! `GET /api`.

use axum::Json;
use sonarr_api::ApiInfoResource;

pub async fn get() -> Json<ApiInfoResource> {
    Json(ApiInfoResource::current())
}

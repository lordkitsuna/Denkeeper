//! `GET`/`HEAD /ping`, Sonarr's unauthenticated health probe.
//!
//! Upstream (`Sonarr.Http/Ping/PingController.cs`) answers `{"status":"OK"}`, or
//! 500 with `{"status":"Error"}` when the config table can't be read. There is
//! no database yet, so this always answers OK; the database check arrives with
//! PLAN.md step 2.

use axum::Json;
use serde::Serialize;

/// `PingResource` in the v5 OpenAPI spec.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PingResource {
    pub status: Option<String>,
}

pub async fn ping() -> Json<PingResource> {
    Json(PingResource {
        status: Some("OK".to_owned()),
    })
}

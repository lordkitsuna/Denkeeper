//! API v5 against a real PostgreSQL 19, every response checked against
//! Sonarr's vendored OpenAPI spec (`crates/denkeeper-api/openapi/v5.json`).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test api_v5
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

mod backup;
mod calendar;
mod commands;
mod common;
mod connections;
mod delays;
mod disk_scan;
mod download_clients;
mod episodes;
mod health;
mod history;
mod import;
mod import_lists;
mod indexers;
mod manual_import;
mod metadata;
mod naming;
mod profiles;
mod push;
mod queue;
mod root_folders;
mod search;
mod season_packs;
mod series;
mod settings;
mod system;
mod tags;
mod versions;
mod wanted;

use std::sync::LazyLock;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use denkeeper_test_support::app::{KEY, MATCHED_ROUTE, api_router_alone};
use denkeeper_test_support::spec::{Spec, Statuses};
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

/// The limited key (D199) every app here also accepts.
const LIMITED: &str = "fedcba9876543210fedcba9876543210";

/// The routes this build serves; each must exist in Sonarr's spec, and
/// each of the spec's operations the API router serves must be here
/// (`every_operation_served_is_listed`).
const ROUTES: &[(&str, &str)] = &[
    ("get", "/api"),
    ("get", "/api/v5/command"),
    ("post", "/api/v5/command"),
    ("get", "/api/v5/command/{id}"),
    ("delete", "/api/v5/command/{id}"),
    ("get", "/api/v5/parse"),
    ("get", "/api/v5/rootfolder"),
    ("post", "/api/v5/rootfolder"),
    ("get", "/api/v5/rootfolder/{id}"),
    ("delete", "/api/v5/rootfolder/{id}"),
    ("get", "/api/v5/series"),
    ("post", "/api/v5/series/import"),
    ("post", "/api/v5/series"),
    ("get", "/api/v5/series/{id}"),
    ("put", "/api/v5/series/{id}"),
    ("delete", "/api/v5/series/{id}"),
    ("put", "/api/v5/series/{id}/season"),
    ("get", "/api/v5/series/{id}/folder"),
    ("put", "/api/v5/episode/{id}"),
    ("put", "/api/v5/episode/monitor"),
    ("get", "/api/v5/series/lookup"),
    ("get", "/api/v5/episode"),
    ("get", "/api/v5/episode/{id}"),
    ("get", "/api/v5/connection"),
    ("post", "/api/v5/connection"),
    ("get", "/api/v5/connection/schema"),
    ("post", "/api/v5/connection/test"),
    ("post", "/api/v5/connection/testall"),
    ("post", "/api/v5/connection/action/{name}"),
    ("get", "/api/v5/connection/{id}"),
    ("put", "/api/v5/connection/{id}"),
    ("delete", "/api/v5/connection/{id}"),
    ("get", "/api/v5/downloadclient"),
    ("post", "/api/v5/downloadclient"),
    ("put", "/api/v5/downloadclient/bulk"),
    ("delete", "/api/v5/downloadclient/bulk"),
    ("get", "/api/v5/downloadclient/schema"),
    ("post", "/api/v5/downloadclient/test"),
    ("post", "/api/v5/downloadclient/testall"),
    ("post", "/api/v5/downloadclient/action/{name}"),
    ("get", "/api/v5/downloadclient/{id}"),
    ("put", "/api/v5/downloadclient/{id}"),
    ("delete", "/api/v5/downloadclient/{id}"),
    ("get", "/api/v5/importlistexclusion"),
    ("post", "/api/v5/importlistexclusion"),
    ("delete", "/api/v5/importlistexclusion/bulk"),
    ("get", "/api/v5/importlistexclusion/{id}"),
    ("put", "/api/v5/importlistexclusion/{id}"),
    ("delete", "/api/v5/importlistexclusion/{id}"),
    ("get", "/api/v5/metadata"),
    ("post", "/api/v5/metadata"),
    ("get", "/api/v5/metadata/schema"),
    ("post", "/api/v5/metadata/test"),
    ("post", "/api/v5/metadata/testall"),
    ("post", "/api/v5/metadata/action/{name}"),
    ("get", "/api/v5/metadata/{id}"),
    ("put", "/api/v5/metadata/{id}"),
    ("delete", "/api/v5/metadata/{id}"),
    ("get", "/api/v5/importlist"),
    ("post", "/api/v5/importlist"),
    ("put", "/api/v5/importlist/bulk"),
    ("delete", "/api/v5/importlist/bulk"),
    ("get", "/api/v5/importlist/schema"),
    ("post", "/api/v5/importlist/test"),
    ("post", "/api/v5/importlist/testall"),
    ("post", "/api/v5/importlist/action/{name}"),
    ("get", "/api/v5/importlist/{id}"),
    ("put", "/api/v5/importlist/{id}"),
    ("delete", "/api/v5/importlist/{id}"),
    ("get", "/api/v5/indexer"),
    ("post", "/api/v5/indexer"),
    ("put", "/api/v5/indexer/bulk"),
    ("delete", "/api/v5/indexer/bulk"),
    ("get", "/api/v5/indexer/schema"),
    ("post", "/api/v5/indexer/test"),
    ("post", "/api/v5/indexer/testall"),
    ("post", "/api/v5/indexer/action/{name}"),
    ("get", "/api/v5/indexer/{id}"),
    ("put", "/api/v5/indexer/{id}"),
    ("delete", "/api/v5/indexer/{id}"),
    ("get", "/api/v5/release"),
    ("post", "/api/v5/release/push"),
    ("post", "/api/v5/release"),
    ("get", "/api/v5/history"),
    ("get", "/api/v5/history/since"),
    ("get", "/api/v5/history/series"),
    ("get", "/api/v5/history/season"),
    ("get", "/api/v5/history/episode"),
    ("get", "/api/v5/queue"),
    ("delete", "/api/v5/queue/bulk"),
    ("get", "/api/v5/queue/details"),
    ("get", "/api/v5/queue/status"),
    ("delete", "/api/v5/queue/{id}"),
    ("get", "/api/v5/log"),
    ("get", "/api/v5/autotagging"),
    ("post", "/api/v5/autotagging"),
    ("get", "/api/v5/autotagging/schema"),
    ("get", "/api/v5/autotagging/{id}"),
    ("put", "/api/v5/autotagging/{id}"),
    ("delete", "/api/v5/autotagging/{id}"),
    ("get", "/api/v5/customformat"),
    ("post", "/api/v5/customformat"),
    ("get", "/api/v5/customformat/{id}"),
    ("put", "/api/v5/customformat/{id}"),
    ("delete", "/api/v5/customformat/{id}"),
    ("put", "/api/v5/customformat/bulk"),
    ("delete", "/api/v5/customformat/bulk"),
    ("get", "/api/v5/customformat/schema"),
    ("get", "/api/v5/blocklist"),
    ("get", "/api/v5/log/file"),
    ("get", "/api/v5/log/file/{filename}"),
    ("get", "/feed/v5/calendar/sonarr.ics"),
    ("get", "/api/v5/calendar"),
    ("get", "/api/v5/calendar/{id}"),
    ("get", "/api/v5/health"),
    ("get", "/api/v5/system/backup"),
    ("delete", "/api/v5/system/backup/{id}"),
    ("post", "/api/v5/system/backup/restore/{id}"),
    ("post", "/api/v5/system/backup/restore/upload"),
    ("post", "/api/v5/system/restart"),
    ("post", "/api/v5/system/shutdown"),
    ("get", "/api/v5/system/status"),
    ("get", "/api/v5/system/task"),
    ("get", "/api/v5/system/task/{id}"),
    ("get", "/api/v5/wanted/missing"),
    ("get", "/api/v5/wanted/missing/{id}"),
    ("get", "/api/v5/wanted/cutoff"),
    ("get", "/api/v5/wanted/cutoff/{id}"),
    ("delete", "/api/v5/blocklist/{id}"),
    ("delete", "/api/v5/blocklist/bulk"),
    ("post", "/api/v5/history/failed/{id}"),
    ("get", "/api/v5/qualitydefinition"),
    ("put", "/api/v5/qualitydefinition"),
    ("get", "/api/v5/qualitydefinition/{id}"),
    ("put", "/api/v5/qualitydefinition/{id}"),
    ("get", "/api/v5/qualityprofile"),
    ("post", "/api/v5/qualityprofile"),
    ("get", "/api/v5/qualityprofile/schema"),
    ("get", "/api/v5/qualityprofile/{id}"),
    ("put", "/api/v5/qualityprofile/{id}"),
    ("delete", "/api/v5/qualityprofile/{id}"),
    ("get", "/api/v5/delayprofile"),
    ("post", "/api/v5/delayprofile"),
    ("get", "/api/v5/delayprofile/{id}"),
    ("put", "/api/v5/delayprofile/{id}"),
    ("delete", "/api/v5/delayprofile/{id}"),
    ("put", "/api/v5/delayprofile/reorder/{id}"),
    ("get", "/api/v5/rename"),
    ("get", "/api/v5/rename/bulk"),
    ("put", "/api/v5/series/editor"),
    ("delete", "/api/v5/series/editor"),
    ("post", "/api/v5/queue/grab/{id}"),
    ("post", "/api/v5/queue/grab/bulk"),
    ("get", "/api/v5/episodefile"),
    ("put", "/api/v5/episodefile/bulk"),
    ("delete", "/api/v5/episodefile/bulk"),
    ("get", "/api/v5/episodefile/{id}"),
    ("put", "/api/v5/episodefile/{id}"),
    ("delete", "/api/v5/episodefile/{id}"),
    ("get", "/api/v5/settings/mediamanagement"),
    ("get", "/api/v5/settings/mediamanagement/{id}"),
    ("put", "/api/v5/settings/mediamanagement/{id}"),
    ("get", "/api/v5/settings/general"),
    ("get", "/api/v5/settings/general/{id}"),
    ("put", "/api/v5/settings/general/{id}"),
    ("get", "/api/v5/mediacover/{seriesId}/{filename}"),
    ("get", "/api/v5/manualimport"),
    ("post", "/api/v5/manualimport"),
    ("get", "/api/v5/language"),
    ("get", "/api/v5/language/{id}"),
    ("get", "/api/v5/diskspace"),
    ("get", "/api/v5/filesystem"),
    ("get", "/api/v5/filesystem/type"),
    ("get", "/api/v5/filesystem/mediafiles"),
    ("get", "/api/v5/settings/ui"),
    ("get", "/api/v5/settings/ui/{id}"),
    ("put", "/api/v5/settings/ui/{id}"),
    ("get", "/api/v5/settings/indexer"),
    ("get", "/api/v5/settings/indexer/{id}"),
    ("put", "/api/v5/settings/indexer/{id}"),
    ("get", "/api/v5/settings/downloadclient"),
    ("get", "/api/v5/settings/downloadclient/{id}"),
    ("put", "/api/v5/settings/downloadclient/{id}"),
    ("get", "/api/v5/settings/importlist"),
    ("get", "/api/v5/settings/importlist/{id}"),
    ("put", "/api/v5/settings/importlist/{id}"),
    ("get", "/api/v5/settings/naming"),
    ("get", "/api/v5/settings/naming/{id}"),
    ("put", "/api/v5/settings/naming/{id}"),
    ("get", "/api/v5/settings/naming/examples"),
    ("get", "/api/v5/remotepathmapping"),
    ("post", "/api/v5/remotepathmapping"),
    ("get", "/api/v5/remotepathmapping/{id}"),
    ("put", "/api/v5/remotepathmapping/{id}"),
    ("delete", "/api/v5/remotepathmapping/{id}"),
    ("get", "/api/v5/releaseprofile"),
    ("post", "/api/v5/releaseprofile"),
    ("get", "/api/v5/releaseprofile/{id}"),
    ("put", "/api/v5/releaseprofile/{id}"),
    ("delete", "/api/v5/releaseprofile/{id}"),
    ("get", "/api/v5/customfilter"),
    ("post", "/api/v5/customfilter"),
    ("get", "/api/v5/customfilter/{id}"),
    ("put", "/api/v5/customfilter/{id}"),
    ("delete", "/api/v5/customfilter/{id}"),
    ("post", "/api/v5/seasonpass"),
    ("get", "/api/v5/tag"),
    ("post", "/api/v5/tag"),
    ("get", "/api/v5/tag/{id}"),
    ("put", "/api/v5/tag/{id}"),
    ("delete", "/api/v5/tag/{id}"),
    ("get", "/api/v5/tag/detail"),
    ("get", "/api/v5/tag/detail/{id}"),
];

/// The spec's operations that `ROUTES` leaves out but a route of the
/// API router answers, each with that route; checked by
/// `every_operation_served_is_listed`.
const UNLISTED_BUT_ROUTED: &[(&str, &str, &str)] = &[
    // Upstream's update logs aren't kept here: `update` is taken as the
    // name of a log file.
    (
        "get",
        "/api/v5/log/file/update",
        "/api/v5/log/file/{filename}",
    ),
];

/// Sonarr's spec, prepared once per test binary (D208).
static SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        denkeeper_api::OPENAPI_V5,
        Statuses::AsDocumented,
        |components| {
            // Exclusions carry `tmdbId` beside upstream's `tvdbId` (D46).
            components["schemas"]["ImportListExclusionResource"]["properties"]["tmdbId"] =
                json!({"type": "integer", "format": "int32"});
        },
    )
});

#[test]
fn every_route_served_exists_in_the_spec() {
    let spec: &Spec = &SPEC;
    for (method, path) in ROUTES {
        assert!(
            spec.has_operation(method, path),
            "{method} {path} is not in Sonarr's v5 spec"
        );
    }
}

/// The other half of `every_route_served_exists_in_the_spec`: every
/// operation of Sonarr's spec that `ROUTES` leaves out reaches no route
/// of the API router, unless [`UNLISTED_BUT_ROUTED`] names the route it
/// reaches. One request per operation, with the API key and `1` for each
/// path parameter. `/ping`, the login pages and the UI's files are served
/// outside the API router, so they pass as unrouted here.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn every_operation_served_is_listed(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = api_router_alone(pool);
    let mut wrong = Vec::new();
    for (path, item) in spec.document()["paths"].as_object().unwrap() {
        let path = path.as_str();
        for method in item.as_object().unwrap().keys() {
            let method = method.as_str();
            let listed = ROUTES.iter().any(|&(listed_method, listed_path)| {
                listed_method == method && listed_path == path
            });
            if listed || !matches!(method, "get" | "put" | "post" | "delete" | "patch" | "head") {
                continue;
            }
            let uri = path
                .split('/')
                .map(|segment| {
                    if segment.starts_with('{') {
                        "1"
                    } else {
                        segment
                    }
                })
                .collect::<Vec<&str>>()
                .join("/");
            let request = Request::builder()
                .method(method.to_uppercase().as_str())
                .uri(&uri)
                .header("X-Api-Key", KEY)
                .body(Body::empty())
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let matched = response
                .headers()
                .get(MATCHED_ROUTE)
                .map(|route| route.to_str().unwrap().to_owned());
            let expected = UNLISTED_BUT_ROUTED
                .iter()
                .find(|&&(known_method, known_path, _)| {
                    known_method == method && known_path == path
                })
                .map(|&(_, _, route)| route);
            if let Some(route) = expected {
                if status == StatusCode::IM_A_TEAPOT || matched.as_deref() != Some(route) {
                    wrong.push(format!(
                        "{method} {path} no longer reaches {route} ({uri}: {status}, route {matched:?}): update UNLISTED_BUT_ROUTED"
                    ));
                }
            } else if status != StatusCode::IM_A_TEAPOT {
                wrong.push(format!(
                    "{method} {path} is served ({uri}: {status}, route {matched:?}) but not in ROUTES"
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "ROUTES and the API router disagree:\n{}",
        wrong.join("\n")
    );
}

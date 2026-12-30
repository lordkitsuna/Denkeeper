//! Sonarr's API v3 under `/sonarr/api/v3` (D230) against a real
//! PostgreSQL 19, every response checked against Sonarr's vendored v3
//! spec (`crates/denkeeper-api/openapi/sonarr-v3.json`), whose paths are
//! served under the `/sonarr` prefix.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test api_sonarr_v3
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

mod flows;

use std::sync::LazyLock;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use denkeeper_test_support::app::{KEY, MATCHED_ROUTE, api_router_alone};
use denkeeper_test_support::spec::{Spec, Statuses};
use sqlx::PgPool;
use tower::ServiceExt;

/// The spec's operations this build serves, as the spec names them (each
/// is served under `/sonarr`); each must exist in the spec, and each of
/// the spec's operations the API router serves must be here.
const ROUTES: &[(&str, &str)] = &[
    ("get", "/api"),
    ("post", "/api/v3/autotagging"),
    ("get", "/api/v3/autotagging"),
    ("put", "/api/v3/autotagging/{id}"),
    ("delete", "/api/v3/autotagging/{id}"),
    ("get", "/api/v3/autotagging/{id}"),
    ("get", "/api/v3/autotagging/schema"),
    ("get", "/api/v3/system/backup"),
    ("delete", "/api/v3/system/backup/{id}"),
    ("post", "/api/v3/system/backup/restore/{id}"),
    ("post", "/api/v3/system/backup/restore/upload"),
    ("get", "/api/v3/blocklist"),
    ("delete", "/api/v3/blocklist/{id}"),
    ("delete", "/api/v3/blocklist/bulk"),
    ("get", "/api/v3/calendar"),
    ("get", "/api/v3/calendar/{id}"),
    ("get", "/feed/v3/calendar/sonarr.ics"),
    ("post", "/api/v3/command"),
    ("get", "/api/v3/command"),
    ("delete", "/api/v3/command/{id}"),
    ("get", "/api/v3/command/{id}"),
    ("get", "/api/v3/customfilter"),
    ("post", "/api/v3/customfilter"),
    ("put", "/api/v3/customfilter/{id}"),
    ("delete", "/api/v3/customfilter/{id}"),
    ("get", "/api/v3/customfilter/{id}"),
    ("get", "/api/v3/customformat"),
    ("post", "/api/v3/customformat"),
    ("put", "/api/v3/customformat/{id}"),
    ("delete", "/api/v3/customformat/{id}"),
    ("get", "/api/v3/customformat/{id}"),
    ("put", "/api/v3/customformat/bulk"),
    ("delete", "/api/v3/customformat/bulk"),
    ("get", "/api/v3/customformat/schema"),
    ("get", "/api/v3/wanted/cutoff"),
    ("get", "/api/v3/wanted/cutoff/{id}"),
    ("post", "/api/v3/delayprofile"),
    ("get", "/api/v3/delayprofile"),
    ("delete", "/api/v3/delayprofile/{id}"),
    ("put", "/api/v3/delayprofile/{id}"),
    ("get", "/api/v3/delayprofile/{id}"),
    ("put", "/api/v3/delayprofile/reorder/{id}"),
    ("get", "/api/v3/diskspace"),
    ("get", "/api/v3/downloadclient"),
    ("post", "/api/v3/downloadclient"),
    ("put", "/api/v3/downloadclient/{id}"),
    ("delete", "/api/v3/downloadclient/{id}"),
    ("get", "/api/v3/downloadclient/{id}"),
    ("put", "/api/v3/downloadclient/bulk"),
    ("delete", "/api/v3/downloadclient/bulk"),
    ("get", "/api/v3/downloadclient/schema"),
    ("post", "/api/v3/downloadclient/test"),
    ("post", "/api/v3/downloadclient/testall"),
    ("post", "/api/v3/downloadclient/action/{name}"),
    ("get", "/api/v3/config/downloadclient"),
    ("put", "/api/v3/config/downloadclient/{id}"),
    ("get", "/api/v3/config/downloadclient/{id}"),
    ("get", "/api/v3/episode"),
    ("put", "/api/v3/episode/{id}"),
    ("get", "/api/v3/episode/{id}"),
    ("put", "/api/v3/episode/monitor"),
    ("get", "/api/v3/episodefile"),
    ("put", "/api/v3/episodefile/{id}"),
    ("delete", "/api/v3/episodefile/{id}"),
    ("get", "/api/v3/episodefile/{id}"),
    ("delete", "/api/v3/episodefile/bulk"),
    ("put", "/api/v3/episodefile/bulk"),
    ("get", "/api/v3/filesystem"),
    ("get", "/api/v3/filesystem/type"),
    ("get", "/api/v3/filesystem/mediafiles"),
    ("get", "/api/v3/health"),
    ("get", "/api/v3/history"),
    ("get", "/api/v3/history/since"),
    ("get", "/api/v3/history/series"),
    ("post", "/api/v3/history/failed/{id}"),
    ("get", "/api/v3/config/host"),
    ("put", "/api/v3/config/host/{id}"),
    ("get", "/api/v3/config/host/{id}"),
    ("get", "/api/v3/importlist"),
    ("post", "/api/v3/importlist"),
    ("put", "/api/v3/importlist/{id}"),
    ("delete", "/api/v3/importlist/{id}"),
    ("get", "/api/v3/importlist/{id}"),
    ("put", "/api/v3/importlist/bulk"),
    ("delete", "/api/v3/importlist/bulk"),
    ("get", "/api/v3/importlist/schema"),
    ("post", "/api/v3/importlist/test"),
    ("post", "/api/v3/importlist/testall"),
    ("post", "/api/v3/importlist/action/{name}"),
    ("get", "/api/v3/config/importlist"),
    ("put", "/api/v3/config/importlist/{id}"),
    ("get", "/api/v3/config/importlist/{id}"),
    ("get", "/api/v3/importlistexclusion"),
    ("post", "/api/v3/importlistexclusion"),
    ("put", "/api/v3/importlistexclusion/{id}"),
    ("delete", "/api/v3/importlistexclusion/{id}"),
    ("get", "/api/v3/importlistexclusion/{id}"),
    ("delete", "/api/v3/importlistexclusion/bulk"),
    ("get", "/api/v3/indexer"),
    ("post", "/api/v3/indexer"),
    ("put", "/api/v3/indexer/{id}"),
    ("delete", "/api/v3/indexer/{id}"),
    ("get", "/api/v3/indexer/{id}"),
    ("put", "/api/v3/indexer/bulk"),
    ("delete", "/api/v3/indexer/bulk"),
    ("get", "/api/v3/indexer/schema"),
    ("post", "/api/v3/indexer/test"),
    ("post", "/api/v3/indexer/testall"),
    ("post", "/api/v3/indexer/action/{name}"),
    ("get", "/api/v3/config/indexer"),
    ("put", "/api/v3/config/indexer/{id}"),
    ("get", "/api/v3/config/indexer/{id}"),
    ("get", "/api/v3/language"),
    ("get", "/api/v3/language/{id}"),
    ("get", "/api/v3/log"),
    ("get", "/api/v3/log/file"),
    ("get", "/api/v3/log/file/{filename}"),
    ("get", "/api/v3/manualimport"),
    ("post", "/api/v3/manualimport"),
    ("get", "/api/v3/mediacover/{seriesId}/{filename}"),
    ("get", "/api/v3/config/mediamanagement"),
    ("put", "/api/v3/config/mediamanagement/{id}"),
    ("get", "/api/v3/config/mediamanagement/{id}"),
    ("get", "/api/v3/metadata"),
    ("post", "/api/v3/metadata"),
    ("put", "/api/v3/metadata/{id}"),
    ("delete", "/api/v3/metadata/{id}"),
    ("get", "/api/v3/metadata/{id}"),
    ("get", "/api/v3/metadata/schema"),
    ("post", "/api/v3/metadata/test"),
    ("post", "/api/v3/metadata/testall"),
    ("post", "/api/v3/metadata/action/{name}"),
    ("get", "/api/v3/wanted/missing"),
    ("get", "/api/v3/wanted/missing/{id}"),
    ("get", "/api/v3/config/naming"),
    ("put", "/api/v3/config/naming/{id}"),
    ("get", "/api/v3/config/naming/{id}"),
    ("get", "/api/v3/config/naming/examples"),
    ("get", "/api/v3/notification"),
    ("post", "/api/v3/notification"),
    ("put", "/api/v3/notification/{id}"),
    ("delete", "/api/v3/notification/{id}"),
    ("get", "/api/v3/notification/{id}"),
    ("get", "/api/v3/notification/schema"),
    ("post", "/api/v3/notification/test"),
    ("post", "/api/v3/notification/testall"),
    ("post", "/api/v3/notification/action/{name}"),
    ("get", "/api/v3/parse"),
    ("put", "/api/v3/qualitydefinition/{id}"),
    ("get", "/api/v3/qualitydefinition/{id}"),
    ("get", "/api/v3/qualitydefinition"),
    ("post", "/api/v3/qualityprofile"),
    ("get", "/api/v3/qualityprofile"),
    ("delete", "/api/v3/qualityprofile/{id}"),
    ("put", "/api/v3/qualityprofile/{id}"),
    ("get", "/api/v3/qualityprofile/{id}"),
    ("get", "/api/v3/qualityprofile/schema"),
    ("delete", "/api/v3/queue/{id}"),
    ("delete", "/api/v3/queue/bulk"),
    ("get", "/api/v3/queue"),
    ("post", "/api/v3/queue/grab/{id}"),
    ("post", "/api/v3/queue/grab/bulk"),
    ("get", "/api/v3/queue/details"),
    ("get", "/api/v3/queue/status"),
    ("post", "/api/v3/release"),
    ("get", "/api/v3/release"),
    ("post", "/api/v3/releaseprofile"),
    ("get", "/api/v3/releaseprofile"),
    ("delete", "/api/v3/releaseprofile/{id}"),
    ("put", "/api/v3/releaseprofile/{id}"),
    ("get", "/api/v3/releaseprofile/{id}"),
    ("post", "/api/v3/release/push"),
    ("post", "/api/v3/remotepathmapping"),
    ("get", "/api/v3/remotepathmapping"),
    ("delete", "/api/v3/remotepathmapping/{id}"),
    ("put", "/api/v3/remotepathmapping/{id}"),
    ("get", "/api/v3/remotepathmapping/{id}"),
    ("get", "/api/v3/rename"),
    ("get", "/api/v3/rename/bulk"),
    ("post", "/api/v3/rootfolder"),
    ("get", "/api/v3/rootfolder"),
    ("delete", "/api/v3/rootfolder/{id}"),
    ("get", "/api/v3/rootfolder/{id}"),
    ("post", "/api/v3/seasonpass"),
    ("get", "/api/v3/series"),
    ("post", "/api/v3/series"),
    ("get", "/api/v3/series/{id}"),
    ("put", "/api/v3/series/{id}"),
    ("delete", "/api/v3/series/{id}"),
    ("put", "/api/v3/series/editor"),
    ("delete", "/api/v3/series/editor"),
    ("get", "/api/v3/series/{id}/folder"),
    ("post", "/api/v3/series/import"),
    ("get", "/api/v3/series/lookup"),
    ("get", "/api/v3/system/status"),
    ("post", "/api/v3/system/shutdown"),
    ("post", "/api/v3/system/restart"),
    ("get", "/api/v3/tag"),
    ("post", "/api/v3/tag"),
    ("put", "/api/v3/tag/{id}"),
    ("delete", "/api/v3/tag/{id}"),
    ("get", "/api/v3/tag/{id}"),
    ("get", "/api/v3/tag/detail"),
    ("get", "/api/v3/tag/detail/{id}"),
    ("get", "/api/v3/system/task"),
    ("get", "/api/v3/system/task/{id}"),
    ("put", "/api/v3/config/ui/{id}"),
    ("get", "/api/v3/config/ui/{id}"),
    ("get", "/api/v3/config/ui"),
    ("put", "/api/v3/qualitydefinition/update"),
    ("put", "/api/v3/episodefile/editor"),
    ("get", "/api/v3/importlistexclusion/paged"),
    ("get", "/api/v3/languageprofile"),
    ("post", "/api/v3/languageprofile"),
    ("get", "/api/v3/languageprofile/schema"),
    ("get", "/api/v3/languageprofile/{id}"),
    ("put", "/api/v3/languageprofile/{id}"),
    ("delete", "/api/v3/languageprofile/{id}"),
    ("get", "/api/v3/qualitydefinition/limits"),
];

/// The spec's operations that `ROUTES` leaves out but a route answers,
/// each with that route, as in the v5 suite.
const UNLISTED_BUT_ROUTED: &[(&str, &str, &str)] = &[(
    "get",
    "/api/v3/log/file/update",
    "/sonarr/api/v3/log/file/{filename}",
)];

/// Sonarr's v3 spec, prepared once per test binary (D208).
pub(crate) static SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        denkeeper_api::OPENAPI_SONARR_V3,
        // The spec documents creates as 200; upstream answers 201.
        Statuses::CreatedAndAcceptedAs200,
        |components| {
            // Exclusions carry `tmdbId` beside upstream's `tvdbId` (D46).
            components["schemas"]["ImportListExclusionResource"]["properties"]["tmdbId"] =
                serde_json::json!({"type": "integer", "format": "int32"});
        },
    )
});

/// The path a spec path is served at.
pub(crate) fn served(path: &str) -> String {
    format!("/sonarr{path}")
}

#[test]
fn every_route_served_exists_in_the_spec() {
    let spec: &Spec = &SPEC;
    for (method, path) in ROUTES {
        assert!(
            spec.has_operation(method, path),
            "{method} {path} is not in Sonarr's v3 spec"
        );
    }
}

/// Every operation of the spec that `ROUTES` leaves out reaches no route
/// under `/sonarr`, unless [`UNLISTED_BUT_ROUTED`] names the route.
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
            let uri = served(
                &path
                    .split('/')
                    .map(|segment| {
                        if segment.starts_with('{') {
                            "1"
                        } else {
                            segment
                        }
                    })
                    .collect::<Vec<&str>>()
                    .join("/"),
            );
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
                        "{method} {path} no longer reaches {route} ({uri}: {status}, route {matched:?})"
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

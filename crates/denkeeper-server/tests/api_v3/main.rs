//! The movie API (`/api/v3`, Radarr's; D98, D101) against a real
//! PostgreSQL 19, every response checked against Radarr's vendored OpenAPI
//! spec (`crates/denkeeper-api/openapi/radarr-v3.json`).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test api_v3
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

mod calendar;
mod collections;
mod downloads_import;
mod files;
mod import_lists;
mod manual_import;
mod metadata;
mod movies;
mod profiles;
mod providers;
mod search;
mod settings;
mod system;

use std::sync::{Arc, LazyLock};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_server::folders::Folders;
use denkeeper_test_support::app::{KEY, MATCHED_ROUTE, TestApp, api_router_alone};
use denkeeper_test_support::fixtures::{self, MOVIE};
use denkeeper_test_support::spec::{Spec, Statuses};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

/// The routes this build serves under `/api/v3`; each must exist in
/// Radarr's spec, and each of the spec's operations the API router
/// serves must be here (`every_operation_served_is_listed`).
const ROUTES: &[(&str, &str)] = &[
    ("get", "/api/v3/system/status"),
    ("get", "/api/v3/health"),
    ("get", "/api/v3/log"),
    ("get", "/api/v3/log/file"),
    ("get", "/api/v3/log/file/{filename}"),
    ("get", "/api/v3/system/backup"),
    ("delete", "/api/v3/system/backup/{id}"),
    ("post", "/api/v3/system/backup/restore/{id}"),
    ("post", "/api/v3/system/backup/restore/upload"),
    ("post", "/api/v3/system/restart"),
    ("post", "/api/v3/system/shutdown"),
    ("get", "/api/v3/system/task"),
    ("get", "/api/v3/system/task/{id}"),
    ("post", "/api/v3/movie/import"),
    ("get", "/api/v3/movie/{id}/folder"),
    ("get", "/api/v3/parse"),
    ("get", "/api/v3/autotagging"),
    ("post", "/api/v3/autotagging"),
    ("get", "/api/v3/autotagging/schema"),
    ("get", "/api/v3/autotagging/{id}"),
    ("put", "/api/v3/autotagging/{id}"),
    ("delete", "/api/v3/autotagging/{id}"),
    ("get", "/api/v3/customfilter"),
    ("post", "/api/v3/customfilter"),
    ("get", "/api/v3/customfilter/{id}"),
    ("put", "/api/v3/customfilter/{id}"),
    ("delete", "/api/v3/customfilter/{id}"),
    ("get", "/api/v3/config/mediamanagement"),
    ("get", "/api/v3/config/mediamanagement/{id}"),
    ("put", "/api/v3/config/mediamanagement/{id}"),
    ("get", "/api/v3/config/ui"),
    ("get", "/api/v3/config/ui/{id}"),
    ("put", "/api/v3/config/ui/{id}"),
    ("get", "/api/v3/config/host"),
    ("get", "/api/v3/config/host/{id}"),
    ("put", "/api/v3/config/host/{id}"),
    ("get", "/api/v3/language"),
    ("get", "/api/v3/language/{id}"),
    ("get", "/api/v3/indexerflag"),
    ("get", "/api/v3/diskspace"),
    ("get", "/api/v3/filesystem"),
    ("get", "/api/v3/filesystem/type"),
    ("get", "/api/v3/filesystem/mediafiles"),
    ("get", "/api/v3/config/downloadclient"),
    ("get", "/api/v3/config/downloadclient/{id}"),
    ("put", "/api/v3/config/downloadclient/{id}"),
    ("get", "/api/v3/remotepathmapping"),
    ("post", "/api/v3/remotepathmapping"),
    ("get", "/api/v3/remotepathmapping/{id}"),
    ("put", "/api/v3/remotepathmapping/{id}"),
    ("delete", "/api/v3/remotepathmapping/{id}"),
    ("get", "/api/v3/command"),
    ("post", "/api/v3/command"),
    ("get", "/api/v3/command/{id}"),
    ("delete", "/api/v3/command/{id}"),
    ("get", "/api/v3/movie"),
    ("post", "/api/v3/movie"),
    ("get", "/api/v3/movie/{id}"),
    ("put", "/api/v3/movie/{id}"),
    ("delete", "/api/v3/movie/{id}"),
    ("put", "/api/v3/movie/editor"),
    ("get", "/api/v3/calendar"),
    ("get", "/api/v3/alttitle"),
    ("get", "/api/v3/collection"),
    ("get", "/api/v3/exclusions"),
    ("post", "/api/v3/exclusions"),
    ("get", "/api/v3/exclusions/paged"),
    ("post", "/api/v3/exclusions/bulk"),
    ("delete", "/api/v3/exclusions/bulk"),
    ("get", "/api/v3/exclusions/{id}"),
    ("put", "/api/v3/exclusions/{id}"),
    ("delete", "/api/v3/exclusions/{id}"),
    ("put", "/api/v3/collection"),
    ("get", "/api/v3/collection/{id}"),
    ("put", "/api/v3/collection/{id}"),
    ("get", "/api/v3/alttitle/{id}"),
    ("get", "/api/v3/config/metadata"),
    ("get", "/api/v3/config/metadata/{id}"),
    ("put", "/api/v3/config/metadata/{id}"),
    ("get", "/feed/v3/calendar/radarr.ics"),
    ("get", "/api/v3/wanted/missing"),
    ("get", "/api/v3/wanted/cutoff"),
    ("delete", "/api/v3/movie/editor"),
    ("get", "/api/v3/movie/lookup"),
    ("get", "/api/v3/movie/lookup/tmdb"),
    ("get", "/api/v3/movie/lookup/imdb"),
    ("get", "/api/v3/rootfolder"),
    ("post", "/api/v3/rootfolder"),
    ("get", "/api/v3/rootfolder/{id}"),
    ("delete", "/api/v3/rootfolder/{id}"),
    ("get", "/api/v3/tag"),
    ("post", "/api/v3/tag"),
    ("get", "/api/v3/tag/{id}"),
    ("put", "/api/v3/tag/{id}"),
    ("delete", "/api/v3/tag/{id}"),
    ("get", "/api/v3/tag/detail"),
    ("get", "/api/v3/tag/detail/{id}"),
    ("get", "/api/v3/qualitydefinition"),
    ("get", "/api/v3/qualitydefinition/{id}"),
    ("get", "/api/v3/qualityprofile"),
    ("get", "/api/v3/qualityprofile/{id}"),
    ("put", "/api/v3/qualitydefinition/{id}"),
    ("put", "/api/v3/qualitydefinition/update"),
    ("get", "/api/v3/qualitydefinition/limits"),
    ("post", "/api/v3/qualityprofile"),
    ("put", "/api/v3/qualityprofile/{id}"),
    ("delete", "/api/v3/qualityprofile/{id}"),
    ("get", "/api/v3/qualityprofile/schema"),
    ("get", "/api/v3/config/indexer"),
    ("get", "/api/v3/release"),
    ("post", "/api/v3/release"),
    ("post", "/api/v3/release/push"),
    ("get", "/api/v3/queue"),
    ("delete", "/api/v3/queue/{id}"),
    ("delete", "/api/v3/queue/bulk"),
    ("post", "/api/v3/queue/grab/{id}"),
    ("post", "/api/v3/queue/grab/bulk"),
    ("post", "/api/v3/history/failed/{id}"),
    ("get", "/api/v3/queue/details"),
    ("get", "/api/v3/queue/status"),
    ("get", "/api/v3/history"),
    ("get", "/api/v3/history/since"),
    ("get", "/api/v3/history/movie"),
    ("get", "/api/v3/blocklist"),
    ("get", "/api/v3/blocklist/movie"),
    ("delete", "/api/v3/blocklist/{id}"),
    ("delete", "/api/v3/blocklist/bulk"),
    ("get", "/api/v3/config/indexer/{id}"),
    ("put", "/api/v3/config/indexer/{id}"),
    ("get", "/api/v3/config/naming"),
    ("get", "/api/v3/config/naming/{id}"),
    ("put", "/api/v3/config/naming/{id}"),
    ("get", "/api/v3/config/naming/examples"),
    ("get", "/api/v3/extrafile"),
    ("get", "/api/v3/credit"),
    ("get", "/api/v3/credit/{id}"),
    ("get", "/api/v3/mediacover/{movieId}/{filename}"),
    ("get", "/api/v3/manualimport"),
    ("post", "/api/v3/manualimport"),
    ("get", "/api/v3/moviefile"),
    ("get", "/api/v3/rename"),
    ("get", "/api/v3/moviefile/{id}"),
    ("put", "/api/v3/moviefile/{id}"),
    ("delete", "/api/v3/moviefile/{id}"),
    ("put", "/api/v3/moviefile/editor"),
    ("put", "/api/v3/moviefile/bulk"),
    ("delete", "/api/v3/moviefile/bulk"),
    ("get", "/api/v3/customformat"),
    ("post", "/api/v3/customformat"),
    ("get", "/api/v3/customformat/{id}"),
    ("put", "/api/v3/customformat/{id}"),
    ("delete", "/api/v3/customformat/{id}"),
    ("put", "/api/v3/customformat/bulk"),
    ("delete", "/api/v3/customformat/bulk"),
    ("get", "/api/v3/customformat/schema"),
    ("get", "/api/v3/delayprofile"),
    ("post", "/api/v3/delayprofile"),
    ("get", "/api/v3/delayprofile/{id}"),
    ("put", "/api/v3/delayprofile/{id}"),
    ("delete", "/api/v3/delayprofile/{id}"),
    ("put", "/api/v3/delayprofile/reorder/{id}"),
    ("get", "/api/v3/releaseprofile"),
    ("post", "/api/v3/releaseprofile"),
    ("get", "/api/v3/releaseprofile/{id}"),
    ("put", "/api/v3/releaseprofile/{id}"),
    ("delete", "/api/v3/releaseprofile/{id}"),
    ("get", "/api/v3/indexer"),
    ("post", "/api/v3/indexer"),
    ("get", "/api/v3/indexer/{id}"),
    ("put", "/api/v3/indexer/{id}"),
    ("delete", "/api/v3/indexer/{id}"),
    ("put", "/api/v3/indexer/bulk"),
    ("delete", "/api/v3/indexer/bulk"),
    ("get", "/api/v3/indexer/schema"),
    ("post", "/api/v3/indexer/test"),
    ("post", "/api/v3/indexer/testall"),
    ("post", "/api/v3/indexer/action/{name}"),
    ("get", "/api/v3/downloadclient"),
    ("post", "/api/v3/downloadclient"),
    ("get", "/api/v3/downloadclient/{id}"),
    ("put", "/api/v3/downloadclient/{id}"),
    ("delete", "/api/v3/downloadclient/{id}"),
    ("put", "/api/v3/downloadclient/bulk"),
    ("delete", "/api/v3/downloadclient/bulk"),
    ("get", "/api/v3/downloadclient/schema"),
    ("post", "/api/v3/downloadclient/test"),
    ("post", "/api/v3/downloadclient/testall"),
    ("post", "/api/v3/downloadclient/action/{name}"),
    ("get", "/api/v3/notification"),
    ("post", "/api/v3/notification"),
    ("get", "/api/v3/notification/{id}"),
    ("put", "/api/v3/notification/{id}"),
    ("delete", "/api/v3/notification/{id}"),
    ("get", "/api/v3/notification/schema"),
    ("post", "/api/v3/notification/test"),
    ("post", "/api/v3/notification/testall"),
    ("post", "/api/v3/notification/action/{name}"),
    ("get", "/api/v3/metadata"),
    ("post", "/api/v3/metadata"),
    ("get", "/api/v3/metadata/{id}"),
    ("put", "/api/v3/metadata/{id}"),
    ("delete", "/api/v3/metadata/{id}"),
    ("get", "/api/v3/metadata/schema"),
    ("post", "/api/v3/metadata/test"),
    ("post", "/api/v3/metadata/testall"),
    ("post", "/api/v3/metadata/action/{name}"),
    ("get", "/api/v3/importlist"),
    ("post", "/api/v3/importlist"),
    ("get", "/api/v3/importlist/{id}"),
    ("put", "/api/v3/importlist/{id}"),
    ("delete", "/api/v3/importlist/{id}"),
    ("put", "/api/v3/importlist/bulk"),
    ("delete", "/api/v3/importlist/bulk"),
    ("get", "/api/v3/importlist/schema"),
    ("post", "/api/v3/importlist/test"),
    ("post", "/api/v3/importlist/testall"),
    ("post", "/api/v3/importlist/action/{name}"),
    ("get", "/api/v3/importlist/movie"),
    ("post", "/api/v3/importlist/movie"),
    ("get", "/api/v3/config/importlist"),
    ("get", "/api/v3/config/importlist/{id}"),
    ("put", "/api/v3/config/importlist/{id}"),
];

/// The spec's operations that `ROUTES` leaves out but a route of the
/// API router answers, each with that route; checked by
/// `every_operation_served_is_listed`.
const UNLISTED_BUT_ROUTED: &[(&str, &str, &str)] = &[
    // One route answers `/api` for the three APIs; api_v5's ROUTES lists it.
    ("get", "/api", "/api"),
    // Upstream's update logs aren't kept here: `update` is taken as the
    // name of a log file.
    (
        "get",
        "/api/v3/log/file/update",
        "/api/v3/log/file/{filename}",
    ),
];

/// Radarr's spec, prepared once per test binary (D208).
pub(crate) static SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        denkeeper_api::OPENAPI_RADARR_V3,
        Statuses::AsDocumented,
        |_| {},
    )
});

/// The commands the tests queue here, with handlers that do nothing.
const STUB_COMMANDS: &[&str] = &[
    "RefreshMovie",
    "RefreshCollections",
    "MoveMovie",
    "ImportListSync",
];

pub(crate) fn app(pool: PgPool, tmdb: Option<Arc<TmdbClient>>) -> Router {
    TestApp::new(pool)
        .with_stub_commands(STUB_COMMANDS)
        .with_tmdb(tmdb)
        .router()
}

/// [`app`] keeping covers in `folders`, the test's, which it also gives
/// the commands it runs itself: they write what the routes serve.
pub(crate) fn app_with_folders(
    pool: PgPool,
    tmdb: Option<Arc<TmdbClient>>,
    folders: &Folders,
) -> Router {
    TestApp::new(pool)
        .with_stub_commands(STUB_COMMANDS)
        .with_tmdb(tmdb)
        .with_folders(folders.clone())
        .router()
}

pub(crate) fn movie_details() -> Value {
    json!({
        "id": MOVIE, "imdb_id": "tt9100010", "title": "Possible Heist",
        "original_title": "Possible Heist", "original_language": "en",
        "overview": "A crew plans one last job.", "release_date": "2021-03-05",
        "runtime": 118, "popularity": 3.5, "vote_average": 6.8, "vote_count": 210,
        "poster_path": "/poster.jpg", "genres": [{"id": 80, "name": "Crime"}],
        "belongs_to_collection": {"id": 920_001, "name": "Possible Heist Collection"},
        "alternative_titles": {"titles": [{"iso_3166_1": "DE", "title": "Der letzte Coup"}]},
        "release_dates": {"results": [{"iso_3166_1": "US", "release_dates": [
            {"type": 3, "release_date": "2021-03-05T00:00:00.000Z", "certification": "PG-13"},
            {"type": 4, "release_date": "2021-04-20T00:00:00.000Z", "certification": ""}
        ]}]}
    })
}

/// The value of the field `name` in a provider resource.
pub(crate) fn field(resource: &Value, name: &str) -> Value {
    resource["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == name)
        .map_or(Value::Null, |field| field["value"].clone())
}

/// A command as the worker hands it to a handler, long-running and not
/// updating a scheduled task.
pub(crate) fn command(name: &str, body: Value) -> denkeeper_db::commands::Command {
    denkeeper_db::commands::Command {
        is_long_running: true,
        update_scheduled_task: false,
        ..fixtures::command(name, body)
    }
}

#[test]
fn every_route_served_exists_in_the_spec() {
    let spec: &Spec = &SPEC;
    for (method, path) in ROUTES {
        assert!(
            spec.has_operation(method, path),
            "{method} {path} is not in Radarr's v3 spec"
        );
    }
}

/// The other half of `every_route_served_exists_in_the_spec`: every
/// operation of Radarr's spec that `ROUTES` leaves out reaches no route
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

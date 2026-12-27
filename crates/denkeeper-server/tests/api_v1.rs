//! The music API (`/api/v1`, Lidarr's; D177) against a real PostgreSQL
//! 19, every response checked against Lidarr's vendored OpenAPI spec
//! (`crates/denkeeper-api/openapi/lidarr-v1.json`).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test api_v1
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

// The fake MusicBrainz lives with the metadata crate's tests.
#[path = "../../denkeeper-indexers/tests/support/mod.rs"]
mod indexer_support;
#[path = "../../denkeeper-metadata/tests/support/music_brainz.rs"]
mod music_brainz;
// The fake webhook receiver lives with the notification crate's tests.
#[path = "../../denkeeper-notifications/tests/support/mod.rs"]
#[allow(
    dead_code,
    reason = "shared with denkeeper-notifications' tests, which use more of it"
)]
mod receiver_support;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{self, Body};
use axum::extract::MatchedPath;
use axum::http::{HeaderValue, Request, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use denkeeper_db::Secret;
use denkeeper_db::commands::Registry;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_server::api::ApiState;
use denkeeper_server::api::limited_key::LimitedKey;
use denkeeper_server::app_state::AppState;
use denkeeper_server::config::Config;
use denkeeper_server::lifecycle::Lifecycle;
use denkeeper_server::ping::FixedHealth;
use denkeeper_server::ui::ui_state::UiState;
use music_brainz::FakeMusicBrainz;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const KEY: &str = "0123456789abcdef0123456789abcdef";

/// The routes this build serves under `/api/v1`; each must exist in
/// Lidarr's spec, and each of the spec's operations the API router
/// serves must be here (`every_operation_served_is_listed`).
const ROUTES: &[(&str, &str)] = &[
    ("get", "/api/v1/system/status"),
    ("get", "/api/v1/artist"),
    ("post", "/api/v1/artist"),
    ("get", "/api/v1/artist/lookup"),
    ("get", "/api/v1/artist/{id}"),
    ("put", "/api/v1/artist/{id}"),
    ("delete", "/api/v1/artist/{id}"),
    ("get", "/api/v1/album"),
    ("post", "/api/v1/album"),
    ("get", "/api/v1/album/lookup"),
    ("put", "/api/v1/album/monitor"),
    ("get", "/api/v1/album/{id}"),
    ("put", "/api/v1/album/{id}"),
    ("delete", "/api/v1/album/{id}"),
    ("get", "/api/v1/search"),
    ("get", "/api/v1/release"),
    ("post", "/api/v1/release"),
    ("post", "/api/v1/release/push"),
    ("get", "/api/v1/manualimport"),
    ("post", "/api/v1/manualimport"),
    ("get", "/api/v1/rename"),
    ("get", "/api/v1/retag"),
    ("get", "/api/v1/wanted/missing"),
    ("get", "/api/v1/wanted/missing/{id}"),
    ("get", "/api/v1/wanted/cutoff"),
    ("get", "/api/v1/wanted/cutoff/{id}"),
    ("get", "/api/v1/queue"),
    ("delete", "/api/v1/queue/{id}"),
    ("delete", "/api/v1/queue/bulk"),
    ("post", "/api/v1/queue/grab/{id}"),
    ("post", "/api/v1/queue/grab/bulk"),
    ("post", "/api/v1/history/failed/{id}"),
    ("get", "/api/v1/queue/status"),
    ("get", "/api/v1/queue/details"),
    ("get", "/api/v1/history"),
    ("get", "/api/v1/history/since"),
    ("get", "/api/v1/history/artist"),
    ("get", "/api/v1/blocklist"),
    ("delete", "/api/v1/blocklist/{id}"),
    ("delete", "/api/v1/blocklist/bulk"),
    ("get", "/api/v1/track"),
    ("get", "/api/v1/track/{id}"),
    ("get", "/api/v1/config/host"),
    ("get", "/api/v1/config/host/{id}"),
    ("put", "/api/v1/config/host/{id}"),
    ("get", "/api/v1/config/mediamanagement"),
    ("get", "/api/v1/config/mediamanagement/{id}"),
    ("put", "/api/v1/config/mediamanagement/{id}"),
    ("get", "/api/v1/config/metadataprovider"),
    ("get", "/api/v1/config/metadataprovider/{id}"),
    ("put", "/api/v1/config/metadataprovider/{id}"),
    ("get", "/api/v1/config/ui"),
    ("get", "/api/v1/config/ui/{id}"),
    ("put", "/api/v1/config/ui/{id}"),
    ("get", "/api/v1/calendar"),
    ("get", "/api/v1/calendar/{id}"),
    ("get", "/feed/v1/calendar/lidarr.ics"),
    ("put", "/api/v1/artist/editor"),
    ("delete", "/api/v1/artist/editor"),
    ("post", "/api/v1/albumstudio"),
    ("get", "/api/v1/log"),
    ("get", "/api/v1/log/file"),
    ("get", "/api/v1/log/file/{filename}"),
    ("get", "/api/v1/system/backup"),
    ("delete", "/api/v1/system/backup/{id}"),
    ("post", "/api/v1/system/backup/restore/{id}"),
    ("post", "/api/v1/system/backup/restore/upload"),
    ("post", "/api/v1/system/restart"),
    ("post", "/api/v1/system/shutdown"),
    ("get", "/api/v1/system/task"),
    ("get", "/api/v1/system/task/{id}"),
    ("get", "/api/v1/diskspace"),
    ("get", "/api/v1/filesystem"),
    ("get", "/api/v1/filesystem/type"),
    ("get", "/api/v1/filesystem/mediafiles"),
    ("get", "/api/v1/customfilter"),
    ("post", "/api/v1/customfilter"),
    ("get", "/api/v1/customfilter/{id}"),
    ("put", "/api/v1/customfilter/{id}"),
    ("delete", "/api/v1/customfilter/{id}"),
    ("get", "/api/v1/language"),
    ("get", "/api/v1/language/{id}"),
    ("get", "/api/v1/parse"),
    ("get", "/api/v1/health"),
    ("get", "/api/v1/autotagging"),
    ("post", "/api/v1/autotagging"),
    ("get", "/api/v1/autotagging/schema"),
    ("get", "/api/v1/autotagging/{id}"),
    ("put", "/api/v1/autotagging/{id}"),
    ("delete", "/api/v1/autotagging/{id}"),
    ("get", "/api/v1/importlist"),
    ("post", "/api/v1/importlist"),
    ("get", "/api/v1/importlist/{id}"),
    ("put", "/api/v1/importlist/{id}"),
    ("delete", "/api/v1/importlist/{id}"),
    ("put", "/api/v1/importlist/bulk"),
    ("delete", "/api/v1/importlist/bulk"),
    ("get", "/api/v1/importlist/schema"),
    ("post", "/api/v1/importlist/test"),
    ("post", "/api/v1/importlist/testall"),
    ("post", "/api/v1/importlist/action/{name}"),
    ("get", "/api/v1/importlistexclusion"),
    ("post", "/api/v1/importlistexclusion"),
    ("get", "/api/v1/importlistexclusion/{id}"),
    ("put", "/api/v1/importlistexclusion/{id}"),
    ("delete", "/api/v1/importlistexclusion/{id}"),
    ("get", "/api/v1/config/naming"),
    ("get", "/api/v1/config/naming/{id}"),
    ("put", "/api/v1/config/naming/{id}"),
    ("get", "/api/v1/config/naming/examples"),
    ("get", "/api/v1/trackfile"),
    ("get", "/api/v1/trackfile/{id}"),
    ("put", "/api/v1/trackfile/{id}"),
    ("delete", "/api/v1/trackfile/{id}"),
    ("put", "/api/v1/trackfile/editor"),
    ("delete", "/api/v1/trackfile/bulk"),
    ("get", "/api/v1/mediacover/artist/{artistId}/{filename}"),
    ("get", "/api/v1/mediacover/album/{albumId}/{filename}"),
    ("get", "/api/v1/command"),
    ("post", "/api/v1/command"),
    ("get", "/api/v1/command/{id}"),
    ("delete", "/api/v1/command/{id}"),
    ("get", "/api/v1/tag"),
    ("post", "/api/v1/tag"),
    ("get", "/api/v1/tag/detail"),
    ("get", "/api/v1/tag/detail/{id}"),
    ("get", "/api/v1/tag/{id}"),
    ("put", "/api/v1/tag/{id}"),
    ("delete", "/api/v1/tag/{id}"),
    ("get", "/api/v1/rootfolder"),
    ("post", "/api/v1/rootfolder"),
    ("get", "/api/v1/rootfolder/{id}"),
    ("put", "/api/v1/rootfolder/{id}"),
    ("delete", "/api/v1/rootfolder/{id}"),
    ("get", "/api/v1/qualitydefinition"),
    ("get", "/api/v1/qualitydefinition/{id}"),
    ("get", "/api/v1/qualityprofile"),
    ("get", "/api/v1/qualityprofile/{id}"),
    ("get", "/api/v1/metadataprofile"),
    ("get", "/api/v1/metadataprofile/{id}"),
    ("put", "/api/v1/qualitydefinition/{id}"),
    ("put", "/api/v1/qualitydefinition/update"),
    ("post", "/api/v1/qualityprofile"),
    ("put", "/api/v1/qualityprofile/{id}"),
    ("delete", "/api/v1/qualityprofile/{id}"),
    ("get", "/api/v1/qualityprofile/schema"),
    ("post", "/api/v1/metadataprofile"),
    ("put", "/api/v1/metadataprofile/{id}"),
    ("delete", "/api/v1/metadataprofile/{id}"),
    ("get", "/api/v1/metadataprofile/schema"),
    ("get", "/api/v1/customformat"),
    ("post", "/api/v1/customformat"),
    ("get", "/api/v1/customformat/{id}"),
    ("put", "/api/v1/customformat/{id}"),
    ("delete", "/api/v1/customformat/{id}"),
    ("get", "/api/v1/customformat/schema"),
    ("put", "/api/v1/customformat/bulk"),
    ("delete", "/api/v1/customformat/bulk"),
    ("get", "/api/v1/delayprofile"),
    ("post", "/api/v1/delayprofile"),
    ("get", "/api/v1/delayprofile/{id}"),
    ("put", "/api/v1/delayprofile/{id}"),
    ("delete", "/api/v1/delayprofile/{id}"),
    ("put", "/api/v1/delayprofile/reorder/{id}"),
    ("get", "/api/v1/releaseprofile"),
    ("post", "/api/v1/releaseprofile"),
    ("get", "/api/v1/releaseprofile/{id}"),
    ("put", "/api/v1/releaseprofile/{id}"),
    ("delete", "/api/v1/releaseprofile/{id}"),
    ("get", "/api/v1/indexer"),
    ("post", "/api/v1/indexer"),
    ("get", "/api/v1/indexer/{id}"),
    ("put", "/api/v1/indexer/{id}"),
    ("delete", "/api/v1/indexer/{id}"),
    ("put", "/api/v1/indexer/bulk"),
    ("delete", "/api/v1/indexer/bulk"),
    ("get", "/api/v1/indexer/schema"),
    ("post", "/api/v1/indexer/test"),
    ("post", "/api/v1/indexer/testall"),
    ("post", "/api/v1/indexer/action/{name}"),
    ("get", "/api/v1/indexerflag"),
    ("get", "/api/v1/config/indexer"),
    ("get", "/api/v1/config/indexer/{id}"),
    ("put", "/api/v1/config/indexer/{id}"),
    ("get", "/api/v1/downloadclient"),
    ("post", "/api/v1/downloadclient"),
    ("get", "/api/v1/downloadclient/{id}"),
    ("put", "/api/v1/downloadclient/{id}"),
    ("delete", "/api/v1/downloadclient/{id}"),
    ("put", "/api/v1/downloadclient/bulk"),
    ("delete", "/api/v1/downloadclient/bulk"),
    ("get", "/api/v1/downloadclient/schema"),
    ("post", "/api/v1/downloadclient/test"),
    ("post", "/api/v1/downloadclient/testall"),
    ("post", "/api/v1/downloadclient/action/{name}"),
    ("get", "/api/v1/config/downloadclient"),
    ("get", "/api/v1/config/downloadclient/{id}"),
    ("put", "/api/v1/config/downloadclient/{id}"),
    ("get", "/api/v1/remotepathmapping"),
    ("post", "/api/v1/remotepathmapping"),
    ("get", "/api/v1/remotepathmapping/{id}"),
    ("put", "/api/v1/remotepathmapping/{id}"),
    ("delete", "/api/v1/remotepathmapping/{id}"),
    ("get", "/api/v1/notification"),
    ("post", "/api/v1/notification"),
    ("get", "/api/v1/notification/{id}"),
    ("put", "/api/v1/notification/{id}"),
    ("delete", "/api/v1/notification/{id}"),
    ("get", "/api/v1/notification/schema"),
    ("post", "/api/v1/notification/test"),
    ("post", "/api/v1/notification/testall"),
    ("post", "/api/v1/notification/action/{name}"),
    ("get", "/api/v1/metadata"),
    ("post", "/api/v1/metadata"),
    ("get", "/api/v1/metadata/{id}"),
    ("put", "/api/v1/metadata/{id}"),
    ("delete", "/api/v1/metadata/{id}"),
    ("get", "/api/v1/metadata/schema"),
    ("post", "/api/v1/metadata/test"),
    ("post", "/api/v1/metadata/testall"),
    ("post", "/api/v1/metadata/action/{name}"),
];

/// The spec's operations that `ROUTES` leaves out but a route of the
/// API router answers, each with that route; checked by
/// `every_operation_served_is_listed`.
const UNLISTED_BUT_ROUTED: &[(&str, &str, &str)] = &[
    // One route answers `/api` for the three APIs; api_v5.rs lists it.
    ("get", "/api", "/api"),
    // Upstream's update logs aren't kept here: `update` is taken as the
    // name of a log file.
    (
        "get",
        "/api/v1/log/file/update",
        "/api/v1/log/file/{filename}",
    ),
];

/// The header in which [`api_router_alone`] names the route that
/// answered.
const MATCHED_ROUTE: &str = "x-matched-route";

/// The API router alone (`denkeeper_server::api::router`, without `/ping`
/// or the UI), with fallbacks that answer 418, which no handler does, for
/// a path no route takes and for a method its route doesn't serve. Every
/// routed answer names its route in [`MATCHED_ROUTE`].
fn api_router_alone(pool: PgPool) -> Router {
    async fn unrouted() -> StatusCode {
        StatusCode::IM_A_TEAPOT
    }
    async fn name_the_route(request: Request<Body>, next: Next) -> Response {
        let matched = request
            .extensions()
            .get::<MatchedPath>()
            .map(|route| HeaderValue::from_str(route.as_str()).unwrap());
        let mut response = next.run(request).await;
        if let Some(matched) = matched {
            response.headers_mut().insert(MATCHED_ROUTE, matched);
        }
        response
    }
    denkeeper_server::api::router(ApiState {
        api_key: Arc::new(Secret::new(KEY.to_owned())),
        limited_key: LimitedKey::default(),
        pool,
        registry: Arc::new(Registry::new()),
        url_base: "".into(),
        tmdb: None,
        musicbrainz: None,
        releases: Arc::default(),
        log_files: None,
        lifecycle: Lifecycle::default(),
    })
    .method_not_allowed_fallback(unrouted)
    .fallback(unrouted)
    .route_layer(middleware::from_fn(name_the_route))
}

/// Lidarr's spec, parsed once per test binary ([`SPEC`]), with each response's
/// JSON Schema validator compiled the first time a test needs it.
struct Spec {
    document: Value,
    /// The spec's `components` as JSON Schema, with the patches [`SPEC`]
    /// makes; every validator's `$ref`s point into them.
    components: Value,
    /// Compiled validators, by what they check (`method path status` for
    /// a response).
    validators: Mutex<HashMap<String, Arc<jsonschema::Validator>>>,
}

/// Parsing the spec and converting its components takes a while, and the
/// tests check hundreds of responses: it is done once.
static SPEC: LazyLock<Spec> = LazyLock::new(|| {
    let document: Value = serde_json::from_str(denkeeper_api::OPENAPI_LIDARR_V1).unwrap();
    let mut components = document["components"].clone();
    to_json_schema(&mut components);
    // Upstream's spec lists only the base properties of `Command`, but real
    // command bodies carry the command's own arguments too.
    components["schemas"]["Command"]["additionalProperties"] = Value::Bool(true);
    Spec {
        document,
        components,
        validators: Mutex::default(),
    }
});

impl Spec {
    fn load() -> &'static Self {
        &SPEC
    }

    fn has_operation(&self, method: &str, path: &str) -> bool {
        self.document["paths"][path][method].is_object()
    }

    /// Checks `body` against the spec's JSON schema for this response.
    /// Lidarr's spec lists only 200 where its controllers answer
    /// `Created` (201) or `Accepted` (202); those are checked against
    /// the 200 schema.
    fn check(&self, method: &str, path: &str, status: StatusCode, body: &Value) {
        let responses = &self.document["paths"][path][method]["responses"];
        let documented = if responses[status.as_str()].is_object()
            || !matches!(status, StatusCode::CREATED | StatusCode::ACCEPTED)
        {
            status.as_str()
        } else {
            "200"
        };
        let response = &responses[documented];
        assert!(
            response.is_object(),
            "spec has no {status} response for {method} {path}"
        );
        let Some(schema) = response["content"]["application/json"]["schema"].as_object() else {
            assert!(
                body.is_null(),
                "{method} {path} {status}: spec says no body, got {body}"
            );
            return;
        };
        let validator = self.validator(&format!("{method} {path} {documented}"), schema);
        let errors: Vec<String> = validator
            .iter_errors(body)
            .map(|error| format!("{error} at {}", error.instance_path()))
            .collect();
        assert!(
            errors.is_empty(),
            "{method} {path} {status} breaks the spec:\n{}\nbody: {body}",
            errors.join("\n")
        );
    }

    /// The validator for `schema`, its `$ref`s resolved against the
    /// prepared components; compiled on the first call with `key`, and
    /// the same one returned for that key afterwards. The lock isn't held
    /// while compiling: two tests may both compile one, and the first
    /// kept wins.
    fn validator(&self, key: &str, schema: &Map<String, Value>) -> Arc<jsonschema::Validator> {
        let cached = self.validators.lock().unwrap().get(key).cloned();
        if let Some(validator) = cached {
            return validator;
        }
        let mut root = schema.clone();
        root.insert("components".to_owned(), self.components.clone());
        let mut root = Value::Object(root);
        to_json_schema(&mut root);
        let compiled = Arc::new(jsonschema::draft202012::new(&root).unwrap());
        let mut validators = self.validators.lock().unwrap();
        Arc::clone(validators.entry(key.to_owned()).or_insert(compiled))
    }
}

/// OpenAPI 3.0 `nullable: true` → JSON Schema's `null` type, everywhere.
fn to_json_schema(value: &mut Value) {
    match value {
        Value::Object(object) => {
            for child in object.values_mut() {
                to_json_schema(child);
            }
            if object.remove("nullable") != Some(Value::Bool(true)) {
                return;
            }
            if let Some(Value::String(kind)) = object.get("type").cloned() {
                object.insert("type".to_owned(), json!([kind, "null"]));
            } else {
                let inner = Value::Object(std::mem::take(object));
                let mut either = Map::new();
                either.insert("anyOf".to_owned(), json!([inner, {"type": "null"}]));
                *object = either;
            }
        }
        Value::Array(items) => {
            for item in items {
                to_json_schema(item);
            }
        }
        _ => {}
    }
}

fn app(pool: PgPool) -> Router {
    app_with(pool, None)
}

fn app_with(pool: PgPool, musicbrainz: Option<Arc<MusicBrainzClient>>) -> Router {
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        musicbrainz.clone(),
        None,
    );
    denkeeper_server::commands::register_import_list_sync(
        &mut registry,
        pool.clone(),
        None,
        musicbrainz.clone(),
    );
    registry.register(
        "MoveArtist",
        denkeeper_db::commands::CommandFlags::default(),
        |_| async { Ok(None) },
    );
    let config = Config::from_sources(None, |_| None).unwrap();
    denkeeper_server::app::router(
        &config.server,
        AppState {
            health: Arc::new(FixedHealth::Healthy),
            ui: UiState::new(pool.clone()),
            api: ApiState {
                api_key: Arc::new(Secret::new(KEY.to_owned())),
                limited_key: Default::default(),
                pool,
                registry: Arc::new(registry),
                url_base: "".into(),
                tmdb: None,
                musicbrainz,
                releases: Arc::default(),
                log_files: None,
                lifecycle: Lifecycle::default(),
            },
        },
    )
}

struct Reply {
    status: StatusCode,
    location: Option<String>,
    body: Value,
}

async fn send(app: &Router, method: &str, uri: &str, body: Option<Value>) -> Reply {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Api-Key", KEY);
    let body = match body {
        Some(json) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let location = response
        .headers()
        .get(header::LOCATION)
        .map(|value| value.to_str().unwrap().to_owned());
    let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    Reply {
        status,
        location,
        body,
    }
}

fn names(body: &Value) -> Vec<&str> {
    body.as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect()
}

#[test]
fn every_route_served_exists_in_the_spec() {
    let spec = Spec::load();
    for (method, path) in ROUTES {
        assert!(
            spec.has_operation(method, path),
            "{method} {path} is not in Lidarr's v1 spec"
        );
    }
}

/// The other half of `every_route_served_exists_in_the_spec`: every
/// operation of Lidarr's spec that `ROUTES` leaves out reaches no route
/// of the API router, unless [`UNLISTED_BUT_ROUTED`] names the route it
/// reaches. One request per operation, with the API key and `1` for each
/// path parameter. `/ping`, the login pages and the UI's files are served
/// outside the API router, so they pass as unrouted here.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn every_operation_served_is_listed(pool: PgPool) {
    let spec = Spec::load();
    let app = api_router_alone(pool);
    let mut wrong = Vec::new();
    for (path, item) in spec.document["paths"].as_object().unwrap() {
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

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn status_says_lidarr_and_the_profiles_are_lidarrs(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let status = send(&app, "GET", "/api/v1/system/status", None).await;
    spec.check("get", "/api/v1/system/status", status.status, &status.body);
    assert_eq!(status.body["appName"], "Lidarr");
    assert_eq!(status.body["version"], "4.0.0.0");
    let movies = send(&app, "GET", "/api/v3/system/status", None).await;
    assert_eq!(
        movies.body["appName"], "Radarr",
        "the movies' API is untouched"
    );

    let definitions = send(&app, "GET", "/api/v1/qualitydefinition", None).await;
    spec.check(
        "get",
        "/api/v1/qualitydefinition",
        definitions.status,
        &definitions.body,
    );
    let list = definitions.body.as_array().unwrap();
    assert_eq!(list.len(), 39, "Lidarr's 38 and DSD (D191)");
    assert_eq!(list[0]["quality"]["name"], "Unknown");
    assert_eq!(list[38]["quality"], json!({"id": 38, "name": "DSD"}));
    let first = list[1]["id"].as_i64().unwrap();
    let one = send(
        &app,
        "GET",
        &format!("/api/v1/qualitydefinition/{first}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/qualitydefinition/{id}",
        one.status,
        &one.body,
    );
    assert_eq!(one.body["title"], list[1]["title"]);

    let profiles = send(&app, "GET", "/api/v1/qualityprofile", None).await;
    spec.check(
        "get",
        "/api/v1/qualityprofile",
        profiles.status,
        &profiles.body,
    );
    assert_eq!(names(&profiles.body), ["Any", "Lossless", "Standard"]);
    let id = profiles.body[2]["id"].as_i64().unwrap();
    let standard = send(&app, "GET", &format!("/api/v1/qualityprofile/{id}"), None).await;
    spec.check(
        "get",
        "/api/v1/qualityprofile/{id}",
        standard.status,
        &standard.body,
    );
    assert_eq!(standard.body["cutoff"], 1002);
    assert_eq!(
        send(&app, "GET", "/api/v1/qualityprofile/99", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None).await;
    spec.check(
        "get",
        "/api/v1/metadataprofile",
        metadata.status,
        &metadata.body,
    );
    // Lidarr's two, then Denkeeper's for Library Import (D198).
    assert_eq!(names(&metadata.body), ["Standard", "None", "Everything"]);
    let id = metadata.body[0]["id"].as_i64().unwrap();
    let standard = send(&app, "GET", &format!("/api/v1/metadataprofile/{id}"), None).await;
    spec.check(
        "get",
        "/api/v1/metadataprofile/{id}",
        standard.status,
        &standard.body,
    );
    let allowed = |field: &str, kind: &str| -> Vec<String> {
        standard.body[field]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["allowed"] == true)
            .map(|item| item[kind]["name"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(allowed("primaryAlbumTypes", "albumType"), ["Album"]);
    assert_eq!(allowed("secondaryAlbumTypes", "albumType"), ["Studio"]);
    assert_eq!(
        allowed("releaseStatuses", "releaseStatus"),
        ["Unknown", "Official"],
        "Unknown as Official, in Lidarr's order by name descending (D191)"
    );
    assert_eq!(
        standard.body["primaryAlbumTypes"][0]["albumType"]["name"], "Single",
        "Lidarr's order: by name descending"
    );
}

fn messages(body: &Value) -> Vec<&str> {
    body.as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect()
}

/// Allows the item holding `quality` (a quality or its group, with the
/// group's members) and returns the id a cutoff names it by.
fn allow(profile: &mut Value, quality: &str) -> i64 {
    for item in profile["items"].as_array_mut().unwrap() {
        let holds = item["quality"]["name"] == quality
            || item["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|member| member["quality"]["name"] == quality);
        if holds {
            item["allowed"] = json!(true);
            for member in item["items"].as_array_mut().unwrap() {
                member["allowed"] = json!(true);
            }
            return item["quality"]["id"]
                .as_i64()
                .unwrap_or_else(|| item["id"].as_i64().unwrap());
        }
    }
    panic!("no {quality}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn profiles_and_definitions_are_edited_as_lidarrs(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);

    // Definitions: Lidarr checks no sizes; an empty title keeps the old.
    let definitions = send(&app, "GET", "/api/v1/qualitydefinition", None).await;
    let mut sent = definitions.body.clone();
    sent[0]["title"] = json!("Mystery");
    sent[1]["title"] = json!("");
    sent[1]["maxSize"] = json!(500.0);
    let updated = send(&app, "PUT", "/api/v1/qualitydefinition/update", Some(sent)).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    // The spec has no body here; Lidarr's `UpdateMany` returns them all.
    assert_eq!(updated.body[0]["title"], "Mystery");
    assert_eq!(updated.body[1]["title"], definitions.body[1]["title"]);
    assert_eq!(updated.body[1]["maxSize"], 500.0);
    let id = definitions.body[2]["id"].clone();
    let mut one = definitions.body[2].clone();
    one["minSize"] = json!(10.0);
    let single = send(
        &app,
        "PUT",
        &format!("/api/v1/qualitydefinition/{id}"),
        Some(one),
    )
    .await;
    assert_eq!(single.status, StatusCode::ACCEPTED);
    spec.check(
        "put",
        "/api/v1/qualitydefinition/{id}",
        single.status,
        &single.body,
    );
    assert_eq!(single.body["minSize"], 10.0);
    let missing = send(
        &app,
        "PUT",
        "/api/v1/qualitydefinition/9999",
        Some(json!({"title": "x"})),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // Quality profiles: Lidarr's validators, then a lossless profile.
    let schema = send(&app, "GET", "/api/v1/qualityprofile/schema", None).await;
    spec.check(
        "get",
        "/api/v1/qualityprofile/schema",
        schema.status,
        &schema.body,
    );
    let refused = send(
        &app,
        "POST",
        "/api/v1/qualityprofile",
        Some(schema.body.clone()),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        messages(&refused.body),
        [
            "'Name' must not be empty.",
            "Must contain at least one allowed quality",
            "Cutoff must be an allowed quality or group",
        ]
    );
    let mut profile = schema.body.clone();
    profile["name"] = json!("Lossless");
    profile["cutoff"] = json!(allow(&mut profile, "FLAC"));
    let created = send(
        &app,
        "POST",
        "/api/v1/qualityprofile",
        Some(profile.clone()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v1/qualityprofile",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/qualityprofile/{id}").as_str())
    );
    profile["name"] = json!("Lossless Only");
    profile["upgradeAllowed"] = json!(true);
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/qualityprofile/{id}"),
        Some(profile),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/qualityprofile/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(edited.body["name"], "Lossless Only");
    assert_eq!(edited.body["upgradeAllowed"], true);
    // A Lidarr client lists its 38 qualities, not DSD: added, not
    // allowed, ranked highest as the defaults rank it (D192).
    let mut lidarrs = schema.body.clone();
    lidarrs["name"] = json!("From Lidarr");
    lidarrs["cutoff"] = json!(allow(&mut lidarrs, "FLAC"));
    lidarrs["items"]
        .as_array_mut()
        .unwrap()
        .retain(|item| item["quality"]["name"] != "DSD");
    let from_lidarr = send(&app, "POST", "/api/v1/qualityprofile", Some(lidarrs)).await;
    assert_eq!(
        from_lidarr.status,
        StatusCode::CREATED,
        "{}",
        from_lidarr.body
    );
    let items = from_lidarr.body["items"].as_array().unwrap();
    let last = items.last().unwrap();
    assert_eq!(
        (&last["quality"]["name"], &last["allowed"]),
        (&json!("DSD"), &json!(false))
    );

    // Metadata profiles.
    let schema = send(&app, "GET", "/api/v1/metadataprofile/schema", None).await;
    spec.check(
        "get",
        "/api/v1/metadataprofile/schema",
        schema.status,
        &schema.body,
    );
    assert_eq!(
        schema.body["primaryAlbumTypes"][0]["albumType"]["name"],
        "Other"
    );
    let mut metadata = schema.body.clone();
    metadata["name"] = json!("None");
    let refused = send(
        &app,
        "POST",
        "/api/v1/metadataprofile",
        Some(metadata.clone()),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        messages(&refused.body),
        [
            "'None' is a reserved profile name",
            "Must have at least one allowed primary type",
            "Must have at least one allowed secondary type",
            "Must have at least one allowed release status",
        ]
    );
    metadata["name"] = json!("Albums and EPs");
    for (list, kind, names) in [
        ("primaryAlbumTypes", "albumType", &["Album", "EP"][..]),
        ("secondaryAlbumTypes", "albumType", &["Studio"][..]),
        ("releaseStatuses", "releaseStatus", &["Official"][..]),
    ] {
        for item in metadata[list].as_array_mut().unwrap() {
            let wanted = names.contains(&item[kind]["name"].as_str().unwrap());
            item["allowed"] = json!(wanted);
        }
    }
    let created = send(
        &app,
        "POST",
        "/api/v1/metadataprofile",
        Some(metadata.clone()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v1/metadataprofile",
        created.status,
        &created.body,
    );
    let metadata_id = created.body["id"].as_i64().unwrap();
    let twice = send(
        &app,
        "POST",
        "/api/v1/metadataprofile",
        Some(metadata.clone()),
    )
    .await;
    assert_eq!(messages(&twice.body), ["'Name' must be unique."]);
    metadata["name"] = json!("EPs too");
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/metadataprofile/{metadata_id}"),
        Some(metadata.clone()),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/metadataprofile/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(edited.body["name"], "EPs too");
    let all = send(&app, "GET", "/api/v1/metadataprofile", None).await;
    let none = all
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["name"] == "None")
        .unwrap()["id"]
        .clone();
    let altered = send(
        &app,
        "PUT",
        &format!("/api/v1/metadataprofile/{none}"),
        Some(metadata),
    )
    .await;
    assert_eq!(altered.status, StatusCode::BAD_REQUEST);
    let kept = send(
        &app,
        "DELETE",
        &format!("/api/v1/metadataprofile/{none}"),
        None,
    )
    .await;
    assert_eq!(kept.status, StatusCode::BAD_REQUEST);
    assert_eq!(kept.body["message"], "Metadata profile [None] is in use.");

    // Profiles a root folder uses stay until it goes.
    let folder = tempfile::tempdir().unwrap();
    let root = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": folder.path().to_str().unwrap(),
                    "defaultMetadataProfileId": metadata_id, "defaultQualityProfileId": id}),
        ),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let in_use = send(
        &app,
        "DELETE",
        &format!("/api/v1/qualityprofile/{id}"),
        None,
    )
    .await;
    assert_eq!(in_use.status, StatusCode::BAD_REQUEST);
    assert_eq!(in_use.body["message"], "Profile [Lossless Only] is in use.");
    let in_use = send(
        &app,
        "DELETE",
        &format!("/api/v1/metadataprofile/{metadata_id}"),
        None,
    )
    .await;
    assert_eq!(
        in_use.body["message"],
        "Metadata profile [EPs too] is in use."
    );
    let root = root.body["id"].clone();
    send(&app, "DELETE", &format!("/api/v1/rootfolder/{root}"), None).await;
    for path in [
        format!("/api/v1/qualityprofile/{id}"),
        format!("/api/v1/metadataprofile/{metadata_id}"),
    ] {
        assert_eq!(
            send(&app, "DELETE", &path, None).await.status,
            StatusCode::OK
        );
        assert_eq!(
            send(&app, "GET", &path, None).await.status,
            StatusCode::NOT_FOUND
        );
    }
}

fn scene_format(name: &str, flag: i64) -> Value {
    json!({
        "name": name, "includeCustomFormatWhenRenaming": false,
        "specifications": [{"name": "Scene", "implementation": "IndexerFlagSpecification",
                            "negate": false, "required": false,
                            "fields": [{"name": "value", "value": flag}]}],
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_custom_formats_are_lidarrs_and_scored_by_music_profiles(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let schema = send(&app, "GET", "/api/v1/customformat/schema", None).await;
    // The spec has no body here: Lidarr's `GetTemplates` returns `object`.
    let kinds: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| kind["implementationName"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["Release Title", "Indexer Flag", "Size", "Release Group"]
    );
    assert_eq!(names(&schema.body[0]["presets"]), ["Preferred Words"]);
    let flags = schema.body[1]["fields"][0]["selectOptions"]
        .as_array()
        .unwrap();
    assert_eq!(flags.len(), 7, "Lidarr's flags");

    let refused = send(
        &app,
        "POST",
        "/api/v1/customformat",
        Some(scene_format("Nuked", 128)),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        messages(&refused.body),
        ["Invalid indexer flag condition value: 128"]
    );
    let created = send(
        &app,
        "POST",
        "/api/v1/customformat",
        Some(scene_format("Scene", 16)),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v1/customformat",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/customformat/{id}").as_str())
    );
    let twice = send(
        &app,
        "POST",
        "/api/v1/customformat",
        Some(scene_format("Scene", 16)),
    )
    .await;
    assert_eq!(messages(&twice.body), ["Must be unique."]);
    let shows = send(&app, "GET", "/api/v5/customformat", None).await;
    assert_eq!(shows.body, json!([]), "the shows' formats are their own");
    let list = send(&app, "GET", "/api/v1/customformat", None).await;
    spec.check("get", "/api/v1/customformat", list.status, &list.body);
    assert_eq!(names(&list.body), ["Scene"]);

    let mut edited = scene_format("Scene Release", 16);
    edited["id"] = json!(id);
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/customformat/{id}"),
        Some(edited),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/customformat/{id}",
        edited.status,
        &edited.body,
    );
    let got = send(&app, "GET", &format!("/api/v1/customformat/{id}"), None).await;
    spec.check("get", "/api/v1/customformat/{id}", got.status, &got.body);
    assert_eq!(got.body["name"], "Scene Release");
    let bulk = send(
        &app,
        "PUT",
        "/api/v1/customformat/bulk",
        Some(json!({"ids": [id], "includeCustomFormatWhenRenaming": true})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::ACCEPTED, "{}", bulk.body);
    assert_eq!(bulk.body[0]["includeCustomFormatWhenRenaming"], true);
    let schema = send(&app, "GET", "/api/v1/customformat/schema", None).await;
    assert_eq!(names(&schema.body[1]["presets"]), ["Scene Release: Scene"]);

    // A music profile scores every music format.
    let profiles = send(&app, "GET", "/api/v1/qualityprofile", None).await;
    let mut profile = profiles.body[0].clone();
    let profile_id = profile["id"].clone();
    assert_eq!(
        profile["formatItems"],
        json!([{"format": id, "name": "Scene Release", "score": 0}])
    );
    profile["formatItems"][0]["score"] = json!(25);
    let scored = send(
        &app,
        "PUT",
        &format!("/api/v1/qualityprofile/{profile_id}"),
        Some(profile.clone()),
    )
    .await;
    assert_eq!(scored.status, StatusCode::ACCEPTED, "{}", scored.body);
    assert_eq!(scored.body["formatItems"][0]["score"], 25);
    profile["formatItems"] = json!([]);
    let missing = send(
        &app,
        "PUT",
        &format!("/api/v1/qualityprofile/{profile_id}"),
        Some(profile),
    )
    .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);

    let deleted = send(&app, "DELETE", &format!("/api/v1/customformat/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    let profile = send(
        &app,
        "GET",
        &format!("/api/v1/qualityprofile/{profile_id}"),
        None,
    )
    .await;
    assert_eq!(
        profile.body["formatItems"],
        json!([]),
        "its scores went with it"
    );
    let other = send(
        &app,
        "POST",
        "/api/v1/customformat",
        Some(scene_format("Free", 1)),
    )
    .await;
    let other = other.body["id"].clone();
    let gone = send(
        &app,
        "DELETE",
        "/api/v1/customformat/bulk",
        Some(json!({"ids": [other]})),
    )
    .await;
    assert_eq!(gone.status, StatusCode::OK);
    assert_eq!(gone.body, json!({}));
    let list = send(&app, "GET", "/api/v1/customformat", None).await;
    assert_eq!(list.body, json!([]));
}

fn delay(tags: Value, usenet_delay: i64) -> Value {
    json!({
        "enableUsenet": true, "enableTorrent": true, "preferredProtocol": "torrent",
        "usenetDelay": usenet_delay, "torrentDelay": 0, "bypassIfHighestQuality": false,
        "bypassIfAboveCustomFormatScore": false, "minimumCustomFormatScore": 0, "tags": tags,
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_delay_and_release_profiles_are_the_music_librarys(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let tag = |label: &'static str| {
        let app = app.clone();
        async move {
            send(&app, "POST", "/api/v1/tag", Some(json!({"label": label})))
                .await
                .body["id"]
                .clone()
        }
    };
    let (lossless, vinyl) = (tag("lossless").await, tag("vinyl").await);

    // Delay profiles: the music library's own default, then one per tag.
    let list = send(&app, "GET", "/api/v1/delayprofile", None).await;
    spec.check("get", "/api/v1/delayprofile", list.status, &list.body);
    assert_eq!(list.body.as_array().unwrap().len(), 1);
    let untagged = send(
        &app,
        "POST",
        "/api/v1/delayprofile",
        Some(delay(json!([]), 60)),
    )
    .await;
    assert_eq!(untagged.status, StatusCode::BAD_REQUEST);
    let created = send(
        &app,
        "POST",
        "/api/v1/delayprofile",
        Some(delay(json!([lossless]), 60)),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v1/delayprofile",
        created.status,
        &created.body,
    );
    let first = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/delayprofile/{first}").as_str())
    );
    let taken = send(
        &app,
        "POST",
        "/api/v1/delayprofile",
        Some(delay(json!([lossless]), 30)),
    )
    .await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST, "one profile a tag");
    let movies = send(
        &app,
        "POST",
        "/api/v3/delayprofile",
        Some(delay(json!([lossless]), 30)),
    )
    .await;
    assert_eq!(movies.status, StatusCode::CREATED, "the movies' are apart");
    let second = send(
        &app,
        "POST",
        "/api/v1/delayprofile",
        Some(delay(json!([vinyl]), 120)),
    )
    .await
    .body["id"]
        .as_i64()
        .unwrap();
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/delayprofile/{first}"),
        Some(delay(json!([lossless]), 90)),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/delayprofile/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(edited.body["usenetDelay"], 90);
    let got = send(&app, "GET", &format!("/api/v1/delayprofile/{first}"), None).await;
    spec.check("get", "/api/v1/delayprofile/{id}", got.status, &got.body);
    // Lidarr's query is `afterId`; none moves to the top.
    let moved = send(
        &app,
        "PUT",
        &format!("/api/v1/delayprofile/reorder/{second}"),
        None,
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    let order = |body: &Value, id: i64| {
        body.as_array()
            .unwrap()
            .iter()
            .find(|profile| profile["id"] == id)
            .unwrap()["order"]
            .as_i64()
            .unwrap()
    };
    assert!(order(&moved.body, second) < order(&moved.body, first));
    let moved = send(
        &app,
        "PUT",
        &format!("/api/v1/delayprofile/reorder/{second}?afterId={first}"),
        None,
    )
    .await;
    assert!(order(&moved.body, second) > order(&moved.body, first));
    let default = send(&app, "DELETE", "/api/v1/delayprofile/1", None).await;
    assert_eq!(default.status, StatusCode::METHOD_NOT_ALLOWED);

    // Release profiles: Lidarr's, without a name.
    let empty = send(
        &app,
        "POST",
        "/api/v1/releaseprofile",
        Some(json!({"enabled": true, "required": [], "ignored": [], "indexerId": 0, "tags": []})),
    )
    .await;
    assert_eq!(
        messages(&empty.body),
        ["Either 'Must contain' or 'Must not contain' is required"]
    );
    let unknown = send(
        &app,
        "POST",
        "/api/v1/releaseprofile",
        Some(
            json!({"enabled": true, "required": ["flac"], "ignored": [], "indexerId": 99,
                    "tags": []}),
        ),
    )
    .await;
    assert_eq!(messages(&unknown.body), ["Indexer does not exist"]);
    let release = send(
        &app,
        "POST",
        "/api/v1/releaseprofile",
        Some(
            json!({"enabled": true, "required": ["flac"], "ignored": ["mp3"], "indexerId": 0,
                    "tags": [vinyl]}),
        ),
    )
    .await;
    assert_eq!(release.status, StatusCode::CREATED, "{}", release.body);
    spec.check(
        "post",
        "/api/v1/releaseprofile",
        release.status,
        &release.body,
    );
    let release_id = release.body["id"].as_i64().unwrap();
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/releaseprofile/{release_id}"),
        Some(
            json!({"id": release_id, "enabled": false, "required": ["flac", "24bit"],
                    "ignored": [], "indexerId": 0, "tags": [vinyl]}),
        ),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/releaseprofile/{id}",
        edited.status,
        &edited.body,
    );
    let list = send(&app, "GET", "/api/v1/releaseprofile", None).await;
    spec.check("get", "/api/v1/releaseprofile", list.status, &list.body);
    assert_eq!(list.body[0]["required"], json!(["flac", "24bit"]));
    let one = send(
        &app,
        "GET",
        &format!("/api/v1/releaseprofile/{release_id}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/releaseprofile/{id}", one.status, &one.body);
    assert_eq!(
        send(&app, "GET", "/api/v3/releaseprofile", None).await.body,
        json!([])
    );

    // Tags count them, and stay while they're used.
    let details = send(&app, "GET", &format!("/api/v1/tag/detail/{vinyl}"), None).await;
    assert_eq!(details.body["delayProfileIds"], json!([second]));
    assert_eq!(details.body["restrictionIds"], json!([release_id]));
    let kept = send(&app, "DELETE", &format!("/api/v1/tag/{vinyl}"), None).await;
    assert_eq!(kept.status, StatusCode::CONFLICT);
    for path in [
        format!("/api/v1/releaseprofile/{release_id}"),
        format!("/api/v1/delayprofile/{second}"),
    ] {
        assert_eq!(
            send(&app, "DELETE", &path, None).await.status,
            StatusCode::OK
        );
    }
    let gone = send(&app, "DELETE", &format!("/api/v1/tag/{vinyl}"), None).await;
    assert_eq!(gone.status, StatusCode::OK);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_root_folders_carry_lidarrs_settings(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let tag = send(
        &app,
        "POST",
        "/api/v1/tag",
        Some(json!({"label": "lossless"})),
    )
    .await;
    assert_eq!(tag.status, StatusCode::CREATED);
    assert!(tag.location.unwrap().contains("/api/v1/tag/"));
    let tag = tag.body["id"].clone();

    let missing = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(json!({"path": path, "defaultMetadataProfileId": 99, "defaultQualityProfileId": 0})),
    )
    .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    let fields: Vec<&str> = missing
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(
        fields,
        [
            "Name",
            "DefaultMetadataProfileId",
            "DefaultQualityProfileId"
        ]
    );

    let created = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(json!({
            "name": "Music", "path": path, "defaultMetadataProfileId": metadata,
            "defaultQualityProfileId": quality, "defaultMonitorOption": "future",
            "defaultNewItemMonitorOption": "new", "defaultTags": [tag, 999],
        })),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v1/rootfolder", created.status, &created.body);
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/rootfolder/{id}").as_str())
    );
    assert_eq!(created.body["defaultMonitorOption"], "future");
    assert_eq!(
        created.body["defaultTags"],
        json!([tag]),
        "unknown tags dropped"
    );
    assert_eq!(created.body["accessible"], true);

    // A root folder's default tag holds the tag in use, as Lidarr's
    // `TagDetails.InUse` counts root folders.
    let refused = send(&app, "DELETE", &format!("/api/v1/tag/{tag}"), None).await;
    assert_eq!(
        refused.status,
        StatusCode::CONFLICT,
        "a root folder's default tag can't be deleted: {}",
        refused.body
    );
    let kept = send(&app, "GET", &format!("/api/v1/rootfolder/{id}"), None).await;
    assert_eq!(
        kept.body["defaultTags"],
        json!([tag]),
        "the refused delete left the folder's tags"
    );

    let again = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Again", "path": path, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.body[0]["errorCode"], "RootFolderValidator");

    let list = send(&app, "GET", "/api/v1/rootfolder", None).await;
    spec.check("get", "/api/v1/rootfolder", list.status, &list.body);
    assert_eq!(names(&list.body), ["Music"]);
    let movies = send(&app, "GET", "/api/v3/rootfolder", None).await;
    assert_eq!(movies.body, json!([]), "a music folder isn't the movies'");

    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/rootfolder/{id}"),
        Some(json!({"id": id, "name": "Lossless", "path": path,
                    "defaultMetadataProfileId": metadata, "defaultQualityProfileId": quality,
                    "defaultMonitorOption": "none", "defaultTags": []})),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v1/rootfolder/{id}",
        edited.status,
        &edited.body,
    );
    let got = send(&app, "GET", &format!("/api/v1/rootfolder/{id}"), None).await;
    spec.check("get", "/api/v1/rootfolder/{id}", got.status, &got.body);
    assert_eq!(
        (
            &got.body["name"],
            &got.body["defaultMonitorOption"],
            &got.body["defaultTags"]
        ),
        (&json!("Lossless"), &json!("none"), &json!([]))
    );
    let moved = send(
        &app,
        "PUT",
        &format!("/api/v1/rootfolder/{id}"),
        Some(json!({"id": id, "name": "Lossless", "path": "/elsewhere",
                    "defaultMetadataProfileId": metadata, "defaultQualityProfileId": quality})),
    )
    .await;
    assert_eq!(moved.status, StatusCode::BAD_REQUEST);

    let details = send(&app, "GET", "/api/v1/tag/detail", None).await;
    spec.check("get", "/api/v1/tag/detail", details.status, &details.body);
    assert_eq!(details.body[0]["artistIds"], json!([]));

    let deleted = send(&app, "DELETE", &format!("/api/v1/rootfolder/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(
        send(&app, "GET", &format!("/api/v1/rootfolder/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let removed = send(&app, "DELETE", &format!("/api/v1/tag/{tag}"), None).await;
    assert_eq!(removed.status, StatusCode::OK);
}

/// A made-up artist; nothing here is real MusicBrainz data.
const ARTIST: &str = "11111111-2222-3333-4444-555555555555";

fn serve_artist(fake: &FakeMusicBrainz) {
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band", "sort-name": "Band, Made Up",
               "disambiguation": "UK", "type": "Group", "life-span": {"ended": false},
               "genres": [{"name": "rock", "count": 2}], "rating": {"value": 4.0, "votes-count": 3},
               "relations": [{"type": "official homepage", "url": {"resource": "https://band.invalid/"}}]}),
    );
    fake.serve(
        "/artist?limit=25&query=made up band",
        json!({"artists": [{"id": ARTIST, "name": "Made Up Band", "score": 100}]}),
    );
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 3, "release-groups": [
            {"id": "a1", "title": "First", "primary-type": "Album", "first-release-date": "2001"},
            {"id": "a2", "title": "A Single", "primary-type": "Single", "first-release-date": "2003"},
            {"id": "a3", "title": "Second", "primary-type": "Album", "first-release-date": "2005-06"}
        ]}),
    );
    for (group, release) in [("a1", "b1"), ("a3", "b3")] {
        fake.serve(
            &format!("/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group={group}"),
            json!({"release-count": 1, "releases": [{"id": release, "title": "Release",
                   "status": "Official", "country": "GB", "cover-art-archive": {"front": release == "b3"},
                   "media": [{"position": 1, "format": "CD", "tracks": [
                       {"id": format!("{release}-t1"), "number": "1", "title": "One", "position": 1,
                        "length": 1000, "recording": {"id": format!("{release}-r1")}},
                       {"id": format!("{release}-t2"), "number": "2", "title": "Two", "position": 2,
                        "length": 1000, "recording": {"id": format!("{release}-r2")}}
                   ]}]}]}),
        );
    }
}

fn command(name: &str, body: Value) -> denkeeper_db::commands::Command {
    use denkeeper_db::commands::{Command, CommandResult, Priority, Status, Trigger};
    Command {
        id: 1,
        name: name.to_owned(),
        body,
        priority: Priority::Normal,
        trigger: Trigger::Manual,
        status: Status::Started,
        result: CommandResult::Unknown,
        message: None,
        exception: None,
        requires_disk_access: false,
        is_exclusive: false,
        is_long_running: true,
        send_updates_to_client: true,
        update_scheduled_task: false,
        client_user_agent: None,
        queued_at: chrono::Utc::now(),
        started_at: None,
        ended_at: None,
        state_changed_at: chrono::Utc::now(),
        attempts: 1,
        max_attempts: 1,
        suppress_messages: false,
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn artists_are_looked_up_added_refreshed_edited_and_deleted(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let hook = music_hook(&app).await;
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let folder = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(folder.status, StatusCode::CREATED);

    let found = send(
        &app,
        "GET",
        "/api/v1/artist/lookup?term=Made%20Up%20Band",
        None,
    )
    .await;
    spec.check("get", "/api/v1/artist/lookup", found.status, &found.body);
    assert_eq!(found.body[0]["artistName"], "Made Up Band");
    assert_eq!(found.body[0]["folder"], "Made Up Band");
    assert_eq!(found.body[0]["id"], 0);

    let refused = send(&app, "POST", "/api/v1/artist", Some(json!({}))).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let fields: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(
        fields,
        [
            "QualityProfileId",
            "MetadataProfileId",
            "Path",
            "ArtistName",
            "ForeignArtistId"
        ]
    );

    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata, "monitored": true,
            "monitorNewItems": "new",
            // Lidarr reads names in any case and the enum by number
            // (4 is Latest).
            "addOptions": {"Monitor": 4, "searchForMissingAlbums": false},
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    spec.check("post", "/api/v1/artist", added.status, &added.body);
    let id = added.body["id"].as_i64().unwrap();
    assert_eq!(
        added.location.as_deref(),
        Some(format!("/api/v1/artist/{id}").as_str())
    );
    assert_eq!(added.body["path"], format!("{root}/Made Up Band"));
    assert_eq!(added.body["sortName"], "made up band");
    assert_eq!(added.body["cleanName"], "madeupband");
    assert_eq!(added.body["rootFolderPath"], root);
    assert_eq!(added.body["links"][0]["name"], "official homepage");
    let queued: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RefreshArtist'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(queued, [json!({"artistIds": [id], "isNewArtist": true})]);

    let again = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(
            json!({"artistName": "Made Up Band", "foreignArtistId": ARTIST,
                    "rootFolderPath": root, "qualityProfileId": quality,
                    "metadataProfileId": metadata}),
        ),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.body[0]["errorCode"], "ArtistExistsValidator");

    let refreshed = registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", queued[0].clone()))
        .await
        .unwrap();
    assert_eq!(refreshed.as_deref(), Some("Refreshed 1 artists"));
    let got = send(&app, "GET", &format!("/api/v1/artist/{id}"), None).await;
    spec.check("get", "/api/v1/artist/{id}", got.status, &got.body);
    // The new root folder is scanned whole, the new artist's folder for
    // matches (Lidarr's `RootFolderService.Add` and `RescanArtists`).
    let rescans: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RescanFolders' ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rescans,
        [
            json!({"folders": [root], "filter": "none", "addNewArtists": true,
                   "artistIds": null}),
            json!({"folders": [got.body["path"]], "filter": "matched",
                   "addNewArtists": false, "artistIds": [id]}),
        ]
    );
    assert_eq!(
        got.body["statistics"]["albumCount"], 2,
        "the single isn't wanted"
    );
    assert_eq!(got.body["statistics"]["totalTrackCount"], 4);
    assert_eq!(
        got.body["statistics"]["trackCount"], 2,
        "only the latest is monitored"
    );
    assert!(
        got.body.get("addOptions").is_none(),
        "the add options are done"
    );
    let monitored: Vec<String> =
        sqlx::query_scalar("SELECT foreign_album_id FROM albums WHERE monitored ORDER BY 1")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(monitored, ["a3"], "addOptions.monitor = latest");
    let searches: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'MissingAlbumSearch'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(searches, 0, "searchForMissingAlbums = false");

    // A later refresh (Lidarr's `AlbumRefreshedService`): an album
    // flagged on add is searched, and, the add being done, a monitored
    // album the refresh adds that came out lately.
    sqlx::query("UPDATE albums SET search_on_add = true WHERE foreign_album_id = 'a1'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE artists SET monitor_new_items = 'all'")
        .execute(&pool)
        .await
        .unwrap();
    let recent = (chrono::Utc::now() - chrono::Duration::days(10))
        .date_naive()
        .to_string();
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 3, "release-groups": [
            {"id": "a1", "title": "First", "primary-type": "Album", "first-release-date": "2001"},
            {"id": "a3", "title": "Second", "primary-type": "Album", "first-release-date": "2005-06"},
            {"id": "a4", "title": "Third", "primary-type": "Album", "first-release-date": recent}
        ]}),
    );
    fake.serve(
        "/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group=a4",
        json!({"release-count": 1, "releases": [{"id": "b4", "title": "Release",
               "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                   {"id": "b4-t1", "number": "1", "title": "One", "position": 1,
                    "length": 1000, "recording": {"id": "b4-r1"}}]}]}]}),
    );
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [id]})))
        .await
        .unwrap();
    let album_id = |foreign: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i32>("SELECT id FROM albums WHERE foreign_album_id = $1")
                .bind(foreign)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let (a1, a4) = (album_id("a1").await, album_id("a4").await);
    let searched: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'AlbumSearch'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(searched, [json!({"albumIds": [a1, a4]})]);
    let flagged: i64 = sqlx::query_scalar("SELECT count(*) FROM albums WHERE search_on_add")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(flagged, 0, "the flag is cleared");

    // Lidarr's `RefreshAlbum`: one album, and for a new one its artist's
    // folder scanned.
    fake.serve(
        "/release-group/a1?inc=artist-credits",
        json!({"id": "a1", "title": "First (Remastered)", "primary-type": "Album",
               "first-release-date": "2001",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    registry
        .get("RefreshAlbum")
        .unwrap()
        .start(command(
            "RefreshAlbum",
            json!({"albumId": a1, "isNewAlbum": true}),
        ))
        .await
        .unwrap();
    let title: String = sqlx::query_scalar("SELECT title FROM albums WHERE id = $1")
        .bind(a1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(title, "First (Remastered)");
    let rescan: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'RescanFolders' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        rescan,
        json!({"folders": [got.body["path"]], "filter": "matched",
               "addNewArtists": false, "artistIds": null})
    );

    let listed = send(&app, "GET", &format!("/api/v1/artist?mbId={ARTIST}"), None).await;
    spec.check("get", "/api/v1/artist", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 1);
    let none = send(
        &app,
        "GET",
        "/api/v1/artist?mbId=99999999-2222-3333-4444-555555555555",
        None,
    )
    .await;
    assert_eq!(none.body, json!([]));
    let found = send(
        &app,
        "GET",
        "/api/v1/artist/lookup?term=Made%20Up%20Band",
        None,
    )
    .await;
    assert_eq!(found.body[0]["id"], id, "the library's artist");

    let tag = send(&app, "POST", "/api/v1/tag", Some(json!({"label": "rock"})))
        .await
        .body["id"]
        .clone();
    let mut edit = got.body.clone();
    edit["monitored"] = json!(false);
    edit["path"] = json!(format!("{root}/Elsewhere"));
    edit["tags"] = json!([tag]);
    edit["monitorNewItems"] = json!("none");
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/artist/{id}"),
        Some(edit.clone()),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check("put", "/api/v1/artist/{id}", edited.status, &edited.body);
    assert_eq!(
        (
            &edited.body["monitored"],
            &edited.body["path"],
            &edited.body["tags"],
            &edited.body["monitorNewItems"]
        ),
        (
            &json!(false),
            &json!(format!("{root}/Elsewhere")),
            &json!([tag]),
            &json!("none")
        )
    );
    // Lidarr's enum converter takes the number too; anything else is a
    // 400 and changes nothing.
    edit["monitorNewItems"] = json!(2);
    let by_number = send(
        &app,
        "PUT",
        &format!("/api/v1/artist/{id}"),
        Some(edit.clone()),
    )
    .await;
    assert_eq!(by_number.status, StatusCode::ACCEPTED, "{}", by_number.body);
    assert_eq!(by_number.body["monitorNewItems"], "new", "2 is New");
    edit["monitorNewItems"] = json!("sometimes");
    let unknown = send(
        &app,
        "PUT",
        &format!("/api/v1/artist/{id}"),
        Some(edit.clone()),
    )
    .await;
    assert_eq!(
        unknown.status,
        StatusCode::BAD_REQUEST,
        "an unknown monitorNewItems: {}",
        unknown.body
    );
    let kept = send(&app, "GET", &format!("/api/v1/artist/{id}"), None).await;
    assert_eq!(kept.body["monitorNewItems"], "new", "not turned into all");
    edit["monitorNewItems"] = json!("NONE");
    let details = send(&app, "GET", "/api/v1/tag/detail", None).await;
    assert_eq!(details.body[0]["artistIds"], json!([id]));
    edit["qualityProfileId"] = json!(99);
    edit["path"] = json!(root);
    let bad = send(&app, "PUT", &format!("/api/v1/artist/{id}"), Some(edit)).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let codes: Vec<&str> = bad
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorCode"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        ["QualityProfileExistsValidator", "RootFolderValidator"]
    );

    let deleted = send(&app, "DELETE", &format!("/api/v1/artist/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(
        send(&app, "GET", &format!("/api/v1/artist/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let albums: i64 = sqlx::query_scalar("SELECT count(*) FROM albums")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(albums, 0, "its albums go with it");

    // The music's Webhook heard the add (after the first refresh) and
    // the delete, as Lidarr's payloads.
    let bodies = delivered(&pool, &hook).await;
    let events: Vec<&str> = bodies
        .iter()
        .map(|body| body["eventType"].as_str().unwrap())
        .collect();
    assert_eq!(events, ["ArtistAdd", "ArtistDelete"], "{bodies:?}");
    assert_eq!(bodies[0]["artist"]["id"], id);
    assert_eq!(bodies[0]["artist"]["mbId"], ARTIST);
    assert_eq!(bodies[0]["instanceName"], "Denkeeper");
    assert_eq!(bodies[1]["deletedFiles"], false);
}

/// Lidarr's `AlbumDeletedEvent` for an album a refresh removes (its
/// `RefreshAlbumService.DeleteEntity`, `DeleteAlbum(id, true)`): the
/// music's connections hear `AlbumDelete`, queued with the delete.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_album_a_refresh_removes_is_told_as_lidarrs(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    // Lidarr's WebhookBase sends the configured Application URL.
    sqlx::query(
        r#"UPDATE general_config SET settings = '{"applicationUrl": "https://music.example"}'"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let hook = music_hook(&app).await;
    assert_eq!(
        hook.received()[0].body["applicationUrl"],
        "https://music.example",
        "the save test's payload, as Lidarr's BuildTestPayload"
    );
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let folder = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(folder.status, StatusCode::CREATED, "{}", folder.body);
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let id = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [id], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    // MusicBrainz no longer lists Second (a3).
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 1, "release-groups": [
            {"id": "a1", "title": "First", "primary-type": "Album", "first-release-date": "2001"}
        ]}),
    );
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [id]})))
        .await
        .unwrap();
    let left: Vec<String> = sqlx::query_scalar("SELECT foreign_album_id FROM albums ORDER BY 1")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(left, ["a1"], "a3 is removed");
    let bodies = delivered(&pool, &hook).await;
    let deleted: Vec<&Value> = bodies
        .iter()
        .filter(|body| body["eventType"] == "AlbumDelete")
        .collect();
    assert_eq!(deleted.len(), 1, "one AlbumDelete: {bodies:?}");
    assert_eq!(deleted[0]["album"]["title"], "Second", "{}", deleted[0]);
    assert_eq!(deleted[0]["artist"]["id"], id, "{}", deleted[0]);
    assert_eq!(
        deleted[0]["deletedFiles"], true,
        "Lidarr's DeleteAlbum(id, true)"
    );
    assert_eq!(
        deleted[0]["applicationUrl"], "https://music.example",
        "{}",
        deleted[0]
    );
}

/// A music Webhook hearing every Lidarr event, posting to a fake
/// receiver; its save test is the receiver's first request.
async fn music_hook(app: &Router) -> receiver_support::FakeReceiver {
    let receiver = receiver_support::FakeReceiver::start().await;
    let events = [
        "onGrab",
        "onReleaseImport",
        "onUpgrade",
        "onRename",
        "onArtistAdd",
        "onArtistDelete",
        "onAlbumDelete",
        "onDownloadFailure",
        "onImportFailure",
        "onTrackRetag",
    ];
    let mut body = json!({
        "name": "Hook",
        "implementation": "Webhook",
        "configContract": "WebhookSettings",
        "tags": [],
        "fields": [
            {"name": "url", "value": receiver.url("/hook")},
            {"name": "method", "value": 1}
        ]
    });
    for event in events {
        body[event] = json!(true);
    }
    let created = send(app, "POST", "/api/v1/notification", Some(body)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    receiver
}

/// The payloads the music hook got, past its save test, after the
/// outbox is delivered.
async fn delivered(pool: &PgPool, receiver: &receiver_support::FakeReceiver) -> Vec<Value> {
    denkeeper_server::notifications::delivery::deliver_due(pool)
        .await
        .unwrap();
    receiver
        .received()
        .into_iter()
        .skip(1)
        .map(|received| received.body)
        .collect()
}

/// A FLAC file of one second (44.1 kHz, 16 bits, stereo: the marker and
/// a STREAMINFO block, no frames) with Vorbis comments.
/// A WAV of three seconds' tone without tags: 16-bit mono, its pitch by
/// `track`.
fn untagged_wav(path: &std::path::Path, track: u32) {
    let rate = 44_100u32;
    let frames = rate * 3;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + frames * 2).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2).to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend((frames * 2).to_le_bytes());
    for frame in 0..frames {
        let time = f64::from(frame) / f64::from(rate);
        let pitch = 220.0 * f64::from(track) * (1.0 + (time * 2.0).floor() / 8.0);
        let value = (8000.0 * (std::f64::consts::TAU * pitch * time).sin()) as i16;
        bytes.extend(value.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

/// A fake AcoustID answering every lookup with `answer`; the bodies it
/// was sent.
async fn fake_acoustid(
    answer: Value,
) -> (
    denkeeper_metadata::acoustid::AcoustIdClient,
    Arc<std::sync::Mutex<Vec<String>>>,
) {
    let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&bodies);
    let app = Router::new().route(
        "/v2/lookup",
        axum::routing::post(move |body: String| {
            let answer = answer.clone();
            let seen = Arc::clone(&seen);
            async move {
                seen.lock().unwrap().push(body);
                axum::Json(answer)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let client = denkeeper_metadata::acoustid::AcoustIdClient::with_base_url(
        format!("http://127.0.0.1:{port}/v2"),
        "test-key",
        std::time::Duration::ZERO,
    )
    .unwrap();
    (client, bodies)
}

fn tagged_flac(path: &std::path::Path, artist: &str, album: &str, title: &str, track: u32) {
    use lofty::config::WriteOptions;
    use lofty::prelude::{Accessor, ItemKey, TagExt};
    use lofty::tag::{Tag, TagType};
    let mut bytes = b"fLaC".to_vec();
    bytes.extend([0x80, 0, 0, 34]);
    bytes.extend(4096u16.to_be_bytes());
    bytes.extend(4096u16.to_be_bytes());
    bytes.extend([0; 6]);
    let packed: u64 = (44_100 << 44) | (1 << 41) | (15 << 36) | 44_100;
    bytes.extend(packed.to_be_bytes());
    bytes.extend([0; 16]);
    std::fs::write(path, bytes).unwrap();
    let mut tag = Tag::new(TagType::VorbisComments);
    tag.set_title(title.to_owned());
    tag.set_artist(artist.to_owned());
    tag.insert_text(ItemKey::AlbumArtist, artist.to_owned());
    tag.set_album(album.to_owned());
    tag.set_track(track);
    tag.set_disk(1);
    tag.insert_text(ItemKey::RecordingDate, "2001".to_owned());
    tag.save_to_path(path, WriteOptions::default()).unwrap();
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn albums_are_added_as_lidarrs(pool: PgPool) {
    const OTHER: &str = "77777777-2222-3333-4444-555555555555";
    let spec = Spec::load();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let credited = |group: &str, title: &str, artist: &str| {
        json!({"id": group, "title": title, "primary-type": "Single",
               "first-release-date": "2003",
               "artist-credit": [{"artist": {"id": artist, "name": "Someone"}}]})
    };
    fake.serve(
        "/release-group/a2?inc=artist-credits",
        credited("a2", "A Single", ARTIST),
    );
    fake.serve(
        "/release-group/f1?inc=artist-credits",
        credited("f1", "Guest Single", OTHER),
    );
    fake.serve(
        &format!("/artist/{OTHER}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": OTHER, "name": "Other Band", "sort-name": "Band, Other"}),
    );
    for (group, release) in [("a2", "b2"), ("f1", "e1")] {
        fake.serve(
            &format!("/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group={group}"),
            json!({"release-count": 1, "releases": [{"id": release, "title": "Release",
                   "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                       {"id": format!("{release}-t1"), "number": "1", "title": "One",
                        "position": 1, "length": 1000,
                        "recording": {"id": format!("{release}-r1")}}]}]}]}),
        );
    }
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let artist_body = |foreign: &str| {
        json!({"foreignArtistId": foreign, "rootFolderPath": root, "qualityProfileId": quality,
               "metadataProfileId": metadata, "monitored": true,
               "addOptions": {"monitor": "all", "searchForMissingAlbums": false}})
    };
    let mut added = artist_body(ARTIST);
    added["artistName"] = json!("Made Up Band");
    let artist = send(&app, "POST", "/api/v1/artist", Some(added)).await.body["id"]
        .as_i64()
        .unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    sqlx::query("DELETE FROM commands")
        .execute(&pool)
        .await
        .unwrap();

    // Lidarr's validators: the album's id, the artist's fields.
    let invalid = send(&app, "POST", "/api/v1/album", Some(json!({}))).await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let properties: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(properties, ["ForeignAlbumId", "Artist"]);
    let mut bad_artist = artist_body(ARTIST);
    bad_artist["qualityProfileId"] = json!(0);
    bad_artist["rootFolderPath"] = json!("/nowhere");
    let invalid = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "a2", "artist": bad_artist})),
    )
    .await;
    let properties: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(
        properties,
        ["Artist.QualityProfileId", "Artist.RootFolderPath"]
    );

    // The single the metadata profile leaves out, added by hand to the
    // library's artist: stored with its release, refreshed by itself.
    send(
        &app,
        "POST",
        "/api/v1/importlistexclusion",
        Some(json!({"foreignId": "a2", "artistName": "Made Up Band - A Single"})),
    )
    .await;
    let single = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "a2", "monitored": true,
                    "addOptions": {"searchForNewAlbum": true}, "artist": artist_body(ARTIST)})),
    )
    .await;
    assert_eq!(single.status, StatusCode::CREATED, "{}", single.body);
    spec.check("post", "/api/v1/album", single.status, &single.body);
    assert_eq!(single.body["title"], "A Single");
    assert_eq!(single.body["artistId"], artist);
    assert_eq!(single.body["monitored"], true);
    assert_eq!(single.body["releases"].as_array().unwrap().len(), 1);
    let single_id = single.body["id"].as_i64().unwrap();
    let exclusions = send(&app, "GET", "/api/v1/importlistexclusion", None).await;
    assert_eq!(exclusions.body, json!([]), "the album's exclusion is gone");
    let (add_type, search): (String, bool) =
        sqlx::query_as("SELECT add_type, search_on_add FROM albums WHERE id = $1")
            .bind(i32::try_from(single_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((add_type.as_str(), search), ("manual", true));
    let queued: Vec<(String, Value)> = sqlx::query_as("SELECT name, body FROM commands")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        queued,
        [(
            "RefreshAlbum".to_owned(),
            json!({"albumId": single_id, "isNewAlbum": true})
        )],
        "the artist was refreshed just now"
    );
    let again = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "a2", "artist": artist_body(ARTIST)})),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.body[0]["errorCode"], "AlbumExistsValidator");
    // The artist's refresh keeps it and searches it, as asked.
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let kept = send(&app, "GET", &format!("/api/v1/album/{single_id}"), None).await;
    assert_eq!(kept.status, StatusCode::OK);
    let searched: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'AlbumSearch'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(searched, [json!({"albumIds": [single_id]})]);

    // Another artist's album: the artist is added with it and refreshed.
    sqlx::query("DELETE FROM commands")
        .execute(&pool)
        .await
        .unwrap();
    let guest = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "f1", "monitored": true, "artist": artist_body(OTHER)})),
    )
    .await;
    assert_eq!(guest.status, StatusCode::CREATED, "{}", guest.body);
    let other: i64 = sqlx::query_scalar(
        "SELECT a.id::bigint FROM artists a JOIN artist_metadata m ON m.id = a.artist_metadata_id
         WHERE m.foreign_artist_id = $1",
    )
    .bind(OTHER)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(guest.body["artistId"], other);
    assert_eq!(guest.body["artist"]["artistName"], "Other Band");
    let queued: Vec<(String, Value)> = sqlx::query_as("SELECT name, body FROM commands")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        queued,
        [(
            "RefreshArtist".to_owned(),
            json!({"artistIds": [other], "isNewArtist": true})
        )]
    );

    let unknown = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "zz", "artist": artist_body(ARTIST)})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        unknown.body[0]["errorMessage"],
        "An album with this ID was not found"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn albums_are_listed_edited_monitored_and_searched(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let other = "99999999-8888-7777-6666-555555555555";
    fake.serve(
        "/release-group?limit=25&query=second",
        json!({"release-groups": [
            {"id": "a3", "title": "Second", "primary-type": "Album", "score": 100,
             "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]},
            {"id": "c9", "title": "Second", "primary-type": "EP", "score": 80,
             "first-release-date": "2010-02-03",
             "artist-credit": [{"artist": {"id": other, "name": "Other Band"}}]}
        ]}),
    );
    fake.serve(
        "/release-group?limit=25&query=made up band",
        json!({"release-groups": [
            {"id": "c9", "title": "Made Up Band Covers", "primary-type": "Album", "score": 90,
             "artist-credit": [{"artist": {"id": other, "name": "Other Band"}}]}
        ]}),
    );
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    // Images: the album's cover from the "archive", the artist's from
    // "fanart.tv"; covers kept in a folder of this binary's own.
    let images = fake.root_url();
    fake.serve_bytes("/caa/release-group/a3/front-500?", b"album jpeg");
    fake.serve(
        &format!("/fanart/music/{ARTIST}?api_key=fanart-test"),
        json!({"artistthumb": [{"url": format!("{images}/img/thumb.jpg")}],
               "hdmusiclogo": [{"url": format!("{images}/img/logo.png")}]}),
    );
    fake.serve_bytes("/img/thumb.jpg?", b"thumb jpeg");
    fake.serve_bytes("/img/logo.png?", b"logo png");
    let cover_root = tempfile::tempdir().unwrap().keep();
    denkeeper_server::media_cover::use_root(cover_root);
    let covers = Arc::new(
        denkeeper_metadata::cover_art::CoverArtClient::with_bases(
            format!("{images}/caa"),
            format!("{images}/fanart"),
            Some(Secret::new("fanart-test".to_owned())),
        )
        .unwrap(),
    );
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        Some(covers),
    );
    let app = app_with(pool.clone(), Some(client));
    let hook = music_hook(&app).await;
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();

    let albums = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/album", albums.status, &albums.body);
    let titles: Vec<&str> = albums
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|album| album["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["First", "Second"]);
    let first = &albums.body[0];
    assert_eq!(first["releaseDate"], "2001-01-01T00:00:00Z");
    assert_eq!(first["releases"][0]["format"], "CD");
    // MusicBrainz's code, shown by name as Lidarr's.
    assert_eq!(first["releases"][0]["country"], json!(["United Kingdom"]));
    assert_eq!(first["mediumCount"], 1);
    assert_eq!(first["duration"], 2000);
    assert_eq!(first["statistics"]["totalTrackCount"], 2);
    assert!(first.get("artist").is_none());
    let first_id = first["id"].as_i64().unwrap();
    let second_id = albums.body[1]["id"].as_i64().unwrap();

    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    spec.check("get", "/api/v1/artist/{id}", got.status, &got.body);
    assert_eq!(got.body["lastAlbum"]["title"], "Second");
    assert!(got.body.get("nextAlbum").is_none(), "nothing announced");

    let poster = &got.body["images"][0];
    assert_eq!(poster["coverType"], "poster");
    assert_eq!(poster["remoteUrl"], format!("{images}/img/thumb.jpg"));
    assert_eq!(poster["extension"], ".jpg");
    let local = poster["url"].as_str().unwrap();
    assert!(
        local.starts_with(&format!(
            "/MediaCover/Artists/{artist}/poster.jpg?lastWrite="
        )),
        "{local}"
    );
    assert_eq!(got.body["images"][1]["coverType"], "clearlogo");
    assert_eq!(got.body["images"][1]["extension"], ".png");
    let cover = &albums.body[1]["images"][0];
    assert_eq!(cover["coverType"], "cover");
    assert_eq!(
        cover["remoteUrl"],
        "https://coverartarchive.org/release-group/a3/front"
    );
    assert!(cover["url"].as_str().unwrap().starts_with(&format!(
        "/MediaCover/Albums/{second_id}/cover.jpg?lastWrite="
    )));
    assert_eq!(first["images"], json!([]), "no front cover in the archive");
    let image = |uri: String| {
        app.clone().oneshot(
            Request::get(uri)
                .header("X-Api-Key", KEY)
                .body(Body::empty())
                .unwrap(),
        )
    };
    let served = image(format!(
        "/api/v1/mediacover/album/{second_id}/cover-250.jpg"
    ))
    .await
    .unwrap();
    assert_eq!(served.status(), StatusCode::OK);
    assert_eq!(served.headers()[header::CONTENT_TYPE], "image/jpeg");
    let bytes = body::to_bytes(served.into_body(), 1024).await.unwrap();
    assert_eq!(&bytes[..], b"album jpeg", "the full size stands in for 250");
    let logo = image(format!("/api/v1/mediacover/artist/{artist}/clearlogo.png"))
        .await
        .unwrap();
    assert_eq!(logo.headers()[header::CONTENT_TYPE], "image/png");
    let missing = image(format!("/api/v1/mediacover/album/{first_id}/cover.jpg"))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    // Tracks: the album's monitored release's, a release's, by id.
    let none = send(&app, "GET", "/api/v1/track", None).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let tracks = send(
        &app,
        "GET",
        &format!("/api/v1/track?albumId={first_id}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/track", tracks.status, &tracks.body);
    let titles: Vec<&str> = tracks
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|track| track["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["One", "Two"]);
    assert_eq!(tracks.body[0]["artistId"], artist);
    assert_eq!(tracks.body[0]["foreignTrackId"], "b1-t1");
    let all = send(
        &app,
        "GET",
        &format!("/api/v1/track?artistId={artist}"),
        None,
    )
    .await;
    assert_eq!(all.body.as_array().unwrap().len(), 4);
    let release = albums.body[0]["releases"][0]["id"].clone();
    let by_release = send(
        &app,
        "GET",
        &format!("/api/v1/track?albumReleaseId={release}"),
        None,
    )
    .await;
    assert_eq!(by_release.body.as_array().unwrap().len(), 2);
    let id = tracks.body[1]["id"].clone();
    let one = send(&app, "GET", &format!("/api/v1/track/{id}"), None).await;
    spec.check("get", "/api/v1/track/{id}", one.status, &one.body);
    assert_eq!(one.body["title"], "Two");
    let by_ids = send(&app, "GET", &format!("/api/v1/track?trackIds={id}"), None).await;
    assert_eq!(by_ids.body.as_array().unwrap().len(), 1);

    let album = send(&app, "GET", &format!("/api/v1/album/{first_id}"), None).await;
    spec.check("get", "/api/v1/album/{id}", album.status, &album.body);
    assert_eq!(album.body["artist"]["id"], artist);

    let monitored = send(
        &app,
        "PUT",
        "/api/v1/album/monitor",
        Some(json!({"albumIds": [second_id, 9999], "monitored": false})),
    )
    .await;
    assert_eq!(monitored.status, StatusCode::ACCEPTED);
    // The spec gives this no body; Lidarr's controller answers the albums.
    assert_eq!(monitored.body.as_array().unwrap().len(), 1);
    assert_eq!(monitored.body[0]["monitored"], false);
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    assert_eq!(
        got.body["lastAlbum"]["title"], "First",
        "only monitored albums count"
    );

    let mut edit = album.body.clone();
    edit["anyReleaseOk"] = json!(false);
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/album/{first_id}"),
        Some(edit),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check("put", "/api/v1/album/{id}", edited.status, &edited.body);
    assert_eq!(edited.body["anyReleaseOk"], false);

    let one = send(&app, "GET", "/api/v1/album?foreignAlbumId=a1", None).await;
    assert_eq!(one.body.as_array().unwrap().len(), 1);
    let all = send(
        &app,
        "GET",
        "/api/v1/album?foreignAlbumId=a1&includeAllArtistAlbums=true",
        None,
    )
    .await;
    assert_eq!(all.body.as_array().unwrap().len(), 2);

    let found = send(&app, "GET", "/api/v1/album/lookup?term=Second", None).await;
    spec.check("get", "/api/v1/album/lookup", found.status, &found.body);
    assert_eq!(found.body[0]["id"], second_id, "the library's album");
    assert_eq!(found.body[0]["artist"]["id"], artist);
    assert_eq!(found.body[1]["id"], 0);
    assert_eq!(found.body[1]["albumType"], "EP");
    assert_eq!(found.body[1]["releaseDate"], "2010-02-03T00:00:00Z");
    assert_eq!(found.body[1]["artist"]["artistName"], "Other Band");
    assert_eq!(found.body[1]["artist"]["folder"], "Other Band");

    let searched = send(&app, "GET", "/api/v1/search?term=Made%20Up%20Band", None).await;
    spec.check("get", "/api/v1/search", searched.status, &searched.body);
    assert_eq!(searched.body[0]["id"], 1);
    assert_eq!(searched.body[0]["foreignId"], ARTIST);
    assert_eq!(
        searched.body[0]["artist"]["id"], artist,
        "by score, the library's artist"
    );
    assert_eq!(searched.body[1]["id"], 2);
    assert_eq!(searched.body[1]["album"]["title"], "Made Up Band Covers");

    // Identification (19h4b): files tagged as First's tracks, as the
    // release their tags name, with no fitting artist, and under
    // overrides.
    use denkeeper_matching::music_distance::{FileTrackInfo, LocalTrack};
    use denkeeper_server::music_import::identification::{
        IdentificationConfig, IdentificationOverrides, identify,
    };
    let tagged = |artist: &str, album: &str, release: Option<&str>| -> Vec<LocalTrack> {
        ["One", "Two"]
            .iter()
            .zip(1..)
            .map(|(title, number)| LocalTrack {
                path: format!("/incoming/{album}/{number:02} {title}.flac"),
                info: FileTrackInfo {
                    clean_title: Some((*title).to_owned()),
                    artist_title: Some(artist.to_owned()),
                    album_title: Some(album.to_owned()),
                    track_numbers: vec![number],
                    disc_number: 1,
                    disc_count: 1,
                    year: 2001,
                    release_mb_id: release.map(str::to_owned),
                    duration: 1.0,
                    ..FileTrackInfo::default()
                },
                ..LocalTrack::default()
            })
            .collect()
    };
    let none = IdentificationOverrides::default();
    let config = IdentificationConfig::default();
    let found = identify(
        &pool,
        tagged("Made Up Band", "First", None),
        none,
        config,
        2026,
    )
    .await
    .unwrap();
    assert_eq!(found.len(), 1);
    let release = found[0].release.as_ref().unwrap();
    assert_eq!(release.release.foreign_release_id, "b1");
    assert_eq!(i64::from(release.album_id), first_id);
    assert!(
        found[0].distance.normalized_distance() < 0.15,
        "{:?}",
        found[0].distance
    );
    let mapped: Vec<i32> = found[0]
        .files
        .iter()
        .map(|file| file.mapped.as_ref().unwrap().0)
        .collect();
    assert_eq!(mapped, release.track_ids, "One to One, Two to Two");

    // Fingerprints (19k3): files without tags are found by the
    // recordings AcoustID gives for them, when fingerprinting is allowed.
    use denkeeper_server::music_import::identification::identify_with;
    let (acoustid, bodies) = fake_acoustid(json!({"status": "ok", "fingerprints": [
        {"index": 0, "results": [{"id": "x", "score": 0.9, "recordings": [{"id": "b1-r1"}]}]},
        {"index": 1, "results": [{"id": "y", "score": 0.8, "recordings": [{"id": "b1-r2"}]}]}
    ]}))
    .await;
    let untagged_folder = tempfile::tempdir().unwrap();
    let untagged: Vec<LocalTrack> = (1..=2)
        .map(|track| {
            let path = untagged_folder.path().join(format!("{track}.wav"));
            untagged_wav(&path, track);
            LocalTrack {
                path: path.to_string_lossy().into_owned(),
                ..LocalTrack::default()
            }
        })
        .collect();
    let by_tags = identify(&pool, untagged.clone(), none, config, 2026)
        .await
        .unwrap();
    assert!(by_tags[0].release.is_none(), "no tags, no candidate");
    assert!(bodies.lock().unwrap().is_empty());
    let by_prints = identify_with(&pool, untagged, none, config, 2026, Some(&acoustid))
        .await
        .unwrap();
    let printed = by_prints[0].release.as_ref().unwrap();
    assert_eq!(printed.release.foreign_release_id, "b1");
    let mapped: Vec<i32> = by_prints[0]
        .files
        .iter()
        .map(|file| file.mapped.as_ref().unwrap().0)
        .collect();
    assert_eq!(mapped, printed.track_ids, "each file to its recording");
    let sent = bodies.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "one lookup for both files: {sent:?}");
    assert!(
        sent[0].starts_with(
            "client=test-key&format=json&meta=recordingids&batch=1&duration.0=3&fingerprint.0=AQAA"
        ),
        "{}",
        sent[0]
    );
    let by_tag = identify(
        &pool,
        tagged("Made Up Band", "First", Some("b3")),
        none,
        config,
        2026,
    )
    .await
    .unwrap();
    assert_eq!(
        by_tag[0]
            .release
            .as_ref()
            .unwrap()
            .release
            .foreign_release_id,
        "b3",
        "the release the tags name"
    );
    let nobody = identify(&pool, tagged("Nobody", "Nothing", None), none, config, 2026)
        .await
        .unwrap();
    assert!(nobody[0].release.is_none());
    let second_album = IdentificationOverrides {
        album_id: Some(i32::try_from(second_id).unwrap()),
        ..IdentificationOverrides::default()
    };
    let chosen = identify(
        &pool,
        tagged("Made Up Band", "First", None),
        second_album,
        config,
        2026,
    )
    .await
    .unwrap();
    assert_eq!(
        chosen[0]
            .release
            .as_ref()
            .unwrap()
            .release
            .foreign_release_id,
        "b3",
        "the album chosen"
    );
    let artist_only = IdentificationOverrides {
        artist_id: Some(i32::try_from(artist).unwrap()),
        ..IdentificationOverrides::default()
    };
    let unknown_album = identify(
        &pool,
        tagged("Made Up Band", "Nothing", None),
        artist_only,
        config,
        2026,
    )
    .await
    .unwrap();
    assert!(unknown_album[0].release.is_none());
    assert_eq!(
        unknown_album[0].overrides, artist_only,
        "the overrides as given"
    );

    // Import decisions (19h5b): a download of First's two tracks is
    // approved, one track alone misses the other, a file that is gone
    // can't be read, and files in the library may miss tracks.
    use denkeeper_profiles::upgradable::ProperDownloadTypes;
    use denkeeper_server::music_import::music_import_decision::{
        DownloadSource, MusicImportRequest, MusicImportSettings, music_import_decisions,
    };
    let download = tempfile::tempdir().unwrap();
    let paths: Vec<std::path::PathBuf> = ["One", "Two"]
        .iter()
        .zip(1..)
        .map(|(title, number)| {
            let path = download.path().join(format!("0{number} - {title}.flac"));
            tagged_flac(&path, "Made Up Band", "First", title, number);
            path
        })
        .collect();
    let request = MusicImportRequest {
        download: Some(DownloadSource {
            title: "Made Up Band - First (2001) [FLAC]-GRP".to_owned(),
            download_id: "hash".to_owned(),
        }),
        new_download: true,
        scene_source: true,
        ..MusicImportRequest::default()
    };
    let settings = MusicImportSettings {
        propers: ProperDownloadTypes::PreferAndUpgrade,
        minimum_free_space: None,
        working_folders: Vec::new(),
        fingerprinting: None,
    };
    let decisions = music_import_decisions(&pool, paths.clone(), &request, &settings, 2026)
        .await
        .unwrap();
    let first_tracks = release.track_ids.clone();
    type Summary<'a> = (Option<i64>, Vec<i32>, Vec<String>, &'a str);
    let summary: Vec<Summary<'_>> = decisions
        .iter()
        .map(|decision| {
            (
                decision.album_id.map(i64::from),
                decision.track_ids.clone(),
                decision.rejections.clone(),
                decision.file.quality.quality.name,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (Some(first_id), vec![first_tracks[0]], Vec::new(), "FLAC"),
            (Some(first_id), vec![first_tracks[1]], Vec::new(), "FLAC"),
        ]
    );
    assert_eq!(decisions[0].file.release_group.as_deref(), Some("GRP"));
    assert_eq!(
        decisions[0].file.scene_name.as_deref(),
        Some("Made Up Band - First (2001) [FLAC]-GRP")
    );
    let gone = download.path().join("03 - Gone.flac");
    let alone = music_import_decisions(
        &pool,
        vec![paths[0].clone(), gone],
        &MusicImportRequest {
            new_download: true,
            ..MusicImportRequest::default()
        },
        &settings,
        2026,
    )
    .await
    .unwrap();
    assert_eq!(alone[0].rejections, ["Unexpected error processing file"]);
    assert!(
        alone[1]
            .rejections
            .contains(&"Has missing tracks".to_owned()),
        "{:?}",
        alone[1].rejections
    );
    let rescan = music_import_decisions(
        &pool,
        vec![paths[0].clone()],
        &MusicImportRequest::default(),
        &settings,
        2026,
    )
    .await
    .unwrap();
    assert_eq!(
        rescan[0].rejections,
        Vec::<String>::new(),
        "files in the library may miss tracks"
    );

    // Track files (19h3): First's two tracks, each in a file under the
    // artist's folder, and an unmapped file.
    let artist_path = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None)
        .await
        .body["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let folder = std::path::Path::new(&artist_path).join("First (2001)");
    std::fs::create_dir_all(&folder).unwrap();
    let track_ids: Vec<i32> = sqlx::query_scalar(
        "SELECT t.id FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
         WHERE r.album_id = $1 AND r.monitored ORDER BY t.absolute_track_number",
    )
    .bind(i32::try_from(first_id).unwrap())
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut file_ids = Vec::new();
    for (index, track) in track_ids.iter().enumerate() {
        let path = folder.join(format!("0{} - Song.flac", index + 1));
        std::fs::write(&path, vec![0u8; 1000]).unwrap();
        let id: i32 = sqlx::query_scalar(
            r#"INSERT INTO track_files (album_id, path, size, modified, quality_id,
                                        release_group, media_info)
               VALUES ($1, $2, 1000, now(), 6, 'GRP',
                       '{"audioFormat": "Flac Audio", "audioBitrate": 900,
                         "audioChannels": 2, "audioBits": 16, "audioSampleRate": 44100}')
               RETURNING id"#,
        )
        .bind(i32::try_from(first_id).unwrap())
        .bind(path.to_str().unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE tracks SET track_file_id = $1 WHERE id = $2")
            .bind(id)
            .bind(track)
            .execute(&pool)
            .await
            .unwrap();
        file_ids.push(id);
    }
    let elsewhere = tempfile::tempdir().unwrap();
    let unmapped_path = elsewhere.path().join("Stray.mp3");
    std::fs::write(&unmapped_path, b"not audio").unwrap();
    let unmapped: i32 = sqlx::query_scalar(
        "INSERT INTO track_files (path, size, modified, quality_id)
         VALUES ($1, 9, now(), 4) RETURNING id",
    )
    .bind(unmapped_path.to_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();

    // With the library's files of First counting, one new file is
    // identified with the two already there.
    let with_existing = identify(
        &pool,
        tagged("Made Up Band", "First", None)[..1].to_vec(),
        none,
        IdentificationConfig {
            include_existing: true,
            ..IdentificationConfig::default()
        },
        2026,
    )
    .await
    .unwrap();
    let existing: Vec<bool> = with_existing[0]
        .files
        .iter()
        .map(|file| file.existing)
        .collect();
    assert_eq!(existing, [false, true, true]);

    let none = send(&app, "GET", "/api/v1/trackfile", None).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let unknown = send(&app, "GET", "/api/v1/trackfile?artistId=9999", None).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/trackfile", files.status, &files.body);
    assert_eq!(files.body.as_array().unwrap().len(), 2);
    let file = &files.body[0];
    assert_eq!(file["artistId"], artist);
    assert_eq!(file["albumId"], first_id);
    assert_eq!(file["quality"]["quality"]["name"], "FLAC");
    assert_eq!(file["qualityWeight"], 23, "FLAC's weight and version 1");
    assert_eq!(file["releaseGroup"], "GRP");
    assert_eq!(file["customFormats"], json!([]));
    assert_eq!(file["mediaInfo"]["audioCodec"], "FLAC");
    assert_eq!(file["mediaInfo"]["audioBitRate"], "900 kbps");
    assert_eq!(file["mediaInfo"]["audioBits"], "16bit");
    assert_eq!(file["mediaInfo"]["audioSampleRate"], "44.1kHz");
    let by_albums = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?albumId={second_id}&albumId={first_id}"),
        None,
    )
    .await;
    assert_eq!(by_albums.body.as_array().unwrap().len(), 2);
    let stray = send(&app, "GET", "/api/v1/trackfile?unmapped=true", None).await;
    assert_eq!(stray.body.as_array().unwrap().len(), 1);
    assert_eq!(stray.body[0]["artistId"], 0);
    assert_eq!(stray.body[0]["albumId"], 0);
    assert!(stray.body[0].get("customFormats").is_none());
    let one = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile/{}", file_ids[0]),
        None,
    )
    .await;
    spec.check("get", "/api/v1/trackfile/{id}", one.status, &one.body);
    assert_eq!(
        one.body["audioTags"]["quality"]["quality"]["name"], "FLAC",
        "not audio: the quality from the name"
    );
    assert_eq!(one.body["audioTags"]["trackNumbers"], json!([]));

    let tracks = send(
        &app,
        "GET",
        &format!("/api/v1/track?albumId={first_id}"),
        None,
    )
    .await;
    assert_eq!(tracks.body[0]["hasFile"], true);
    assert_eq!(tracks.body[0]["trackFileId"], file_ids[0]);
    let album = send(&app, "GET", &format!("/api/v1/album/{first_id}"), None).await;
    assert_eq!(album.body["statistics"]["trackFileCount"], 2);
    assert_eq!(album.body["statistics"]["sizeOnDisk"], 2000);
    assert_eq!(album.body["statistics"]["percentOfTracks"], 100.0);
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    assert_eq!(got.body["statistics"]["trackFileCount"], 2);
    assert_eq!(got.body["statistics"]["sizeOnDisk"], 2000);

    let mut edit = file.clone();
    edit["quality"] = json!({"quality": {"id": 4}, "revision": {"version": 2}});
    edit["releaseGroup"] = json!("NEW");
    edit["sceneName"] = json!("Made.Up.Band-First-2001-NEW");
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/trackfile/{}", file_ids[0]),
        Some(edit),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check("put", "/api/v1/trackfile/{id}", edited.status, &edited.body);
    assert_eq!(edited.body["quality"]["quality"]["name"], "MP3-320");
    assert_eq!(edited.body["quality"]["revision"]["version"], 2);
    assert_eq!(edited.body["releaseGroup"], "NEW");
    assert!(
        edited.body.get("sceneName").is_none(),
        "Lidarr never takes a scene name"
    );
    let editor = send(
        &app,
        "PUT",
        "/api/v1/trackfile/editor",
        Some(json!({"trackFileIds": file_ids, "quality": {"quality": {"id": 6}}})),
    )
    .await;
    assert_eq!(editor.status, StatusCode::ACCEPTED);
    assert_eq!(editor.body.as_array().unwrap().len(), 2);
    assert_eq!(editor.body[0]["quality"]["quality"]["name"], "FLAC");
    assert_eq!(editor.body[0]["releaseGroup"], "NEW", "kept");

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/trackfile/{}", file_ids[0]),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert!(!folder.join("01 - Song.flac").exists());
    let history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM music_history
         WHERE event_type = 'trackFileDeleted' AND track_id = $1 AND data->>'reason' = 'Manual'",
    )
    .bind(track_ids[0])
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(history, 1);
    let gone = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile/{}", file_ids[0]),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let tracks = send(
        &app,
        "GET",
        &format!("/api/v1/track?albumId={first_id}"),
        None,
    )
    .await;
    assert_eq!(tracks.body[0]["hasFile"], false);
    let bulk = send(
        &app,
        "DELETE",
        "/api/v1/trackfile/bulk",
        Some(json!({"trackFileIds": [unmapped]})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK);
    assert_eq!(bulk.body, json!({}));
    assert!(!unmapped_path.exists());

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/album/{first_id}?deleteFiles=true"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert!(
        !folder.join("02 - Song.flac").exists(),
        "the album's files go with it"
    );
    let again = send(&app, "DELETE", &format!("/api/v1/album/{first_id}"), None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    let left = send(&app, "GET", "/api/v1/album", None).await;
    assert_eq!(left.body.as_array().unwrap().len(), 1);

    // The music's Webhook heard the album deletes.
    let bodies = delivered(&pool, &hook).await;
    let deleted = bodies
        .iter()
        .find(|body| body["eventType"] == "AlbumDelete")
        .unwrap_or_else(|| panic!("{bodies:?}"));
    assert!(deleted["album"]["title"].is_string(), "{deleted}");
    assert!(deleted["artist"]["mbId"].is_string(), "{deleted}");
}

fn field(resource: &Value, name: &str) -> Value {
    resource["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == name)
        .map_or(Value::Null, |field| field["value"].clone())
}

/// A disabled Torznab indexer (so saving doesn't test it) on a closed port.
fn torznab(name: &str, categories: Value) -> Value {
    json!({
        "name": name, "implementation": "Torznab", "configContract": "TorznabSettings",
        "enableRss": false, "enableAutomaticSearch": false, "enableInteractiveSearch": false,
        "priority": 25, "downloadClientId": 0, "tags": [],
        "fields": [
            {"name": "baseUrl", "value": "http://127.0.0.1:1/7/"},
            {"name": "apiPath", "value": "/api"},
            {"name": "apiKey", "value": "abc123"},
            {"name": "categories", "value": categories},
        ]
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_indexers_are_lidarrs_and_linked_to_the_other_copies(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);

    // Lidarr's fields, presets and info link.
    let schema = send(&app, "GET", "/api/v1/indexer/schema", None).await;
    spec.check("get", "/api/v1/indexer/schema", schema.status, &schema.body);
    let template = |implementation: &str| {
        schema
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|template| template["implementation"] == implementation)
            .unwrap()
            .clone()
    };
    let newznab = template("Newznab");
    assert_eq!(
        newznab["infoLink"],
        "https://wiki.servarr.com/lidarr/supported#newznab"
    );
    assert_eq!(
        field(&newznab, "categories"),
        json!([3000, 3010, 3030, 3040])
    );
    let names: Vec<&str> = newznab["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "baseUrl",
            "apiPath",
            "apiKey",
            "categories",
            "earlyReleaseLimit",
            "additionalParameters"
        ]
    );
    assert_eq!(newznab.get("seasonSearchMaximumSingleEpisodeAge"), None);
    assert_eq!(newznab["presets"].as_array().unwrap().len(), 10);
    assert_eq!(newznab["presets"][9]["name"], "VeryCouch LazyMuch");
    let torznab_template = template("Torznab");
    assert_eq!(
        field(&torznab_template, "seedCriteria.discographySeedTime"),
        Value::Null
    );
    assert!(
        torznab_template["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field["name"] == "seedCriteria.discographySeedTime")
    );
    let flags = send(&app, "GET", "/api/v1/indexerflag", None).await;
    spec.check("get", "/api/v1/indexerflag", flags.status, &flags.body);
    assert_eq!(flags.body.as_array().unwrap().len(), 7);
    assert_eq!(
        flags.body[3],
        json!({"id": 8, "name": "Internal", "nameLower": "internal"})
    );

    // A music indexer is the music's only.
    let mut body = torznab("Tracker", json!([3000]));
    body["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "earlyReleaseLimit", "value": 7}));
    let music = send(&app, "POST", "/api/v1/indexer", Some(body)).await;
    assert_eq!(music.status, StatusCode::CREATED, "{}", music.body);
    spec.check("post", "/api/v1/indexer", music.status, &music.body);
    let music_id = music.body["id"].as_i64().unwrap();
    assert_eq!(
        music.location.as_deref(),
        Some(format!("/api/v1/indexer/{music_id}").as_str())
    );
    assert_eq!(field(&music.body, "earlyReleaseLimit"), 7);
    assert_eq!(
        send(&app, "GET", "/api/v5/indexer", None).await.body,
        json!([])
    );
    assert_eq!(
        send(&app, "GET", "/api/v3/indexer", None).await.body,
        json!([])
    );
    let wrong = send(&app, "GET", &format!("/api/v3/indexer/{music_id}"), None).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);

    // The same indexer added to the shows and the movies links to it.
    let mut show_body = torznab("Tracker", json!([5030]));
    show_body["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "failDownloads", "value": [0, 1, 2]}));
    let show = send(&app, "POST", "/api/v5/indexer", Some(show_body)).await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();
    let movie = send(
        &app,
        "POST",
        "/api/v3/indexer",
        Some(torznab("Tracker", json!([2000]))),
    )
    .await;
    assert_eq!(movie.status, StatusCode::CREATED, "{}", movie.body);
    let movie_id = movie.body["id"].as_i64().unwrap();

    // A change through Lidarr's API reaches both; categories, the early
    // limit and the shows' fail downloads (the music has none) stay.
    let mut edited = music.body.clone();
    edited["name"] = json!("Tracker 2");
    edited["priority"] = json!(10);
    for field in edited["fields"].as_array_mut().unwrap() {
        match field["name"].as_str().unwrap() {
            "baseUrl" => field["value"] = json!("http://127.0.0.1:1/8/"),
            "categories" => field["value"] = json!([3000, 3010]),
            _ => {}
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/indexer/{music_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v1/indexer/{id}", saved.status, &saved.body);
    for path in [
        format!("/api/v5/indexer/{show_id}"),
        format!("/api/v3/indexer/{movie_id}"),
    ] {
        let other = send(&app, "GET", &path, None).await;
        assert_eq!(other.body["name"], "Tracker 2", "{path}");
        assert_eq!(other.body["priority"], 10, "{path}");
        assert_eq!(field(&other.body, "baseUrl"), "http://127.0.0.1:1/8/");
    }
    let show = send(&app, "GET", &format!("/api/v5/indexer/{show_id}"), None).await;
    assert_eq!(field(&show.body, "categories"), json!([5030]));
    assert_eq!(field(&show.body, "failDownloads"), json!([0, 1, 2]));

    // A change through Sonarr's API reaches the music's copy.
    let mut back = show.body.clone();
    back["priority"] = json!(30);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/indexer/{show_id}"),
        Some(back),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let music = send(&app, "GET", &format!("/api/v1/indexer/{music_id}"), None).await;
    spec.check("get", "/api/v1/indexer/{id}", music.status, &music.body);
    assert_eq!(music.body["priority"], 30);
    assert_eq!(field(&music.body, "categories"), json!([3000, 3010]));
    assert_eq!(field(&music.body, "earlyReleaseLimit"), 7);

    // Lidarr's validator: categories required; the discography seed time's
    // warning, which forceTest lets through.
    let mut empty = torznab("Other", json!([]));
    empty["enableRss"] = json!(true);
    let refused = send(&app, "POST", "/api/v1/indexer/test", Some(empty)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["errorMessage"],
        "'Categories' must be provided"
    );
    let mut warned = torznab("Other", json!([3000]));
    warned["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "seedCriteria.discographySeedTime", "value": 0}));
    let refused = send(&app, "POST", "/api/v1/indexer/test", Some(warned.clone())).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["propertyName"],
        "SeedCriteria.DiscographySeedTime"
    );
    assert_eq!(refused.body[0]["severity"], "warning");
    let forced = send(
        &app,
        "POST",
        "/api/v1/indexer/test?forceTest=true",
        Some(warned),
    )
    .await;
    assert_eq!(forced.status, StatusCode::BAD_REQUEST);
    assert_ne!(
        forced.body[0]["propertyName"], "SeedCriteria.DiscographySeedTime",
        "{}",
        forced.body
    );

    // Bulk edits answer 202, as Lidarr's controller.
    let bulk = send(
        &app,
        "PUT",
        "/api/v1/indexer/bulk",
        Some(json!({"ids": [music_id], "priority": 40})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::ACCEPTED, "{}", bulk.body);
    assert_eq!(bulk.body[0]["priority"], 40);

    // The indexer settings are the shared row.
    let config = send(&app, "GET", "/api/v1/config/indexer", None).await;
    spec.check("get", "/api/v1/config/indexer", config.status, &config.body);
    let mut changed = config.body.clone();
    changed["retention"] = json!(1200);
    let saved = send(&app, "PUT", "/api/v1/config/indexer/1", Some(changed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/config/indexer/{id}",
        saved.status,
        &saved.body,
    );
    let shows = send(&app, "GET", "/api/v5/settings/indexer", None).await;
    assert_eq!(shows.body["retention"], 1200);

    // Deleting a copy leaves the others; v1 answers 200 `{}`.
    let deleted = send(&app, "DELETE", &format!("/api/v1/indexer/{music_id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    let none = send(&app, "GET", "/api/v1/indexer", None).await;
    spec.check("get", "/api/v1/indexer", none.status, &none.body);
    assert_eq!(none.body, json!([]));
    assert_eq!(
        send(&app, "GET", "/api/v5/indexer", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// A disabled Transmission (so saving doesn't test it) on a closed port.
fn transmission(name: &str, category: (&str, &str)) -> Value {
    json!({
        "name": name, "implementation": "Transmission", "configContract": "TransmissionSettings",
        "enable": false, "priority": 1, "removeCompletedDownloads": true,
        "removeFailedDownloads": true, "tags": [],
        "fields": [
            {"name": "host", "value": "127.0.0.1"},
            {"name": "port", "value": 1},
            {"name": category.0, "value": category.1},
        ]
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_download_clients_are_lidarrs_and_linked_to_the_other_copies(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);

    // Lidarr's names, defaults and help texts.
    let schema = send(&app, "GET", "/api/v1/downloadclient/schema", None).await;
    spec.check(
        "get",
        "/api/v1/downloadclient/schema",
        schema.status,
        &schema.body,
    );
    let template = |name: &str| {
        schema
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|template| template["implementation"] == name)
            .unwrap()
            .clone()
    };
    let qbittorrent = template("QBittorrent");
    assert_eq!(
        qbittorrent["infoLink"],
        "https://wiki.servarr.com/lidarr/supported#qbittorrent"
    );
    assert_eq!(field(&qbittorrent, "musicCategory"), "lidarr");
    assert_eq!(field(&template("Sabnzbd"), "musicCategory"), "music");
    assert_eq!(field(&template("Nzbget"), "musicCategory"), "Music");
    let names: Vec<&str> = qbittorrent["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"recentMusicPriority"));
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("tv") || *name == "addSeriesTags")
    );

    // A music client, linked to the shows' and the movies' copies; each
    // keeps its own category.
    let music = send(
        &app,
        "POST",
        "/api/v1/downloadclient",
        Some(transmission("Box", ("musicCategory", "lidarr"))),
    )
    .await;
    assert_eq!(music.status, StatusCode::CREATED, "{}", music.body);
    spec.check("post", "/api/v1/downloadclient", music.status, &music.body);
    let music_id = music.body["id"].as_i64().unwrap();
    assert_eq!(
        music.location.as_deref(),
        Some(format!("/api/v1/downloadclient/{music_id}").as_str())
    );
    let show = send(
        &app,
        "POST",
        "/api/v5/downloadclient",
        Some(transmission("Box", ("tvCategory", "sonarr"))),
    )
    .await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();
    let movie = send(
        &app,
        "POST",
        "/api/v3/downloadclient",
        Some(transmission("Box", ("movieCategory", "radarr"))),
    )
    .await;
    assert_eq!(movie.status, StatusCode::CREATED, "{}", movie.body);
    let movie_id = movie.body["id"].as_i64().unwrap();
    let mut edited = music.body.clone();
    edited["priority"] = json!(5);
    for field in edited["fields"].as_array_mut().unwrap() {
        match field["name"].as_str().unwrap() {
            "port" => field["value"] = json!(2),
            "musicCategory" => field["value"] = json!("tunes"),
            _ => {}
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/downloadclient/{music_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/downloadclient/{id}",
        saved.status,
        &saved.body,
    );
    for (path, category, value) in [
        (
            format!("/api/v5/downloadclient/{show_id}"),
            "tvCategory",
            "sonarr",
        ),
        (
            format!("/api/v3/downloadclient/{movie_id}"),
            "movieCategory",
            "radarr",
        ),
    ] {
        let other = send(&app, "GET", &path, None).await;
        assert_eq!(other.body["priority"], 5, "{path}");
        assert_eq!(field(&other.body, "port"), 2, "{path}");
        assert_eq!(field(&other.body, category), value, "{path}");
    }
    let music = send(
        &app,
        "GET",
        &format!("/api/v1/downloadclient/{music_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/downloadclient/{id}",
        music.status,
        &music.body,
    );
    assert_eq!(field(&music.body, "musicCategory"), "tunes");

    // Lidarr's validator under its names.
    let mut bad = transmission("Other", ("musicCategory", "no spaces"));
    bad["enable"] = json!(true);
    let refused = send(&app, "POST", "/api/v1/downloadclient", Some(bad)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "MusicCategory");

    // Bulk edits answer 202.
    let bulk = send(
        &app,
        "PUT",
        "/api/v1/downloadclient/bulk",
        Some(json!({"ids": [music_id], "priority": 7})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::ACCEPTED, "{}", bulk.body);
    assert_eq!(bulk.body[0]["priority"], 7);

    // The client settings and remote path mappings are the shared ones.
    let config = send(&app, "GET", "/api/v1/config/downloadclient", None).await;
    spec.check(
        "get",
        "/api/v1/config/downloadclient",
        config.status,
        &config.body,
    );
    let mut changed = config.body.clone();
    changed["autoRedownloadFailed"] = json!(false);
    let saved = send(
        &app,
        "PUT",
        "/api/v1/config/downloadclient/1",
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/config/downloadclient/{id}",
        saved.status,
        &saved.body,
    );
    let shows = send(&app, "GET", "/api/v5/settings/downloadclient", None).await;
    assert_eq!(shows.body["autoRedownloadFailed"], false);
    let folder = tempfile::tempdir().unwrap();
    let path = format!("{}/", folder.path().display());
    let created = send(
        &app,
        "POST",
        "/api/v1/remotepathmapping",
        Some(json!({"host": "seedbox", "remotePath": "/downloads", "localPath": path})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v1/remotepathmapping",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/remotepathmapping/{id}").as_str())
    );
    let mut moved = created.body.clone();
    moved["remotePath"] = json!("/data");
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v1/remotepathmapping/{id}"),
        Some(moved),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    let shows = send(&app, "GET", "/api/v5/remotepathmapping", None).await;
    assert_eq!(shows.body[0]["remotePath"], "/data/");
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/remotepathmapping/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);

    // Deleting the music's copy leaves the others.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/downloadclient/{music_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    let none = send(&app, "GET", "/api/v1/downloadclient", None).await;
    spec.check("get", "/api/v1/downloadclient", none.status, &none.body);
    assert_eq!(none.body, json!([]));
    let shows = send(&app, "GET", "/api/v5/downloadclient", None).await;
    assert_eq!(shows.body.as_array().unwrap().len(), 1);
}

/// A Telegram connection with nothing turned on (so saving doesn't test
/// it).
fn telegram(name: &str, chat: &str) -> Value {
    json!({
        "name": name, "implementation": "Telegram", "configContract": "TelegramSettings",
        "tags": [],
        "fields": [
            {"name": "botToken", "value": "token"},
            {"name": "chatId", "value": chat},
        ]
    })
}

/// Lidarr's metadata consumers are the music's own (D177).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_metadata_consumers_are_lidarrs(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let schema = send(&app, "GET", "/api/v1/metadata/schema", None).await;
    spec.check(
        "get",
        "/api/v1/metadata/schema",
        schema.status,
        &schema.body,
    );
    let consumers: Vec<(&str, Vec<&str>)> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| {
            (
                template["implementationName"].as_str().unwrap(),
                template["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|field| field["name"].as_str().unwrap())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        consumers,
        [
            (
                "Kodi (XBMC) / Emby",
                vec![
                    "artistMetadata",
                    "albumMetadata",
                    "artistImages",
                    "albumImages"
                ]
            ),
            (
                "Roksbox",
                vec!["trackMetadata", "artistImages", "albumImages"]
            ),
            ("WDTV", vec!["trackMetadata"]),
        ]
    );
    assert_eq!(
        schema.body[0]["infoLink"],
        "https://wiki.servarr.com/lidarr/supported#xbmcmetadata"
    );
    assert_eq!(
        schema.body[1]["fields"][0]["helpText"],
        "Album\\filename.xml"
    );
    assert_eq!(schema.body[1]["fields"][1]["section"], "image");

    let listed = send(&app, "GET", "/api/v1/metadata", None).await;
    spec.check("get", "/api/v1/metadata", listed.status, &listed.body);
    let seeded = listed.body.as_array().unwrap();
    assert_eq!(seeded.len(), 3, "Lidarr's three, seeded");
    assert!(seeded.iter().all(|consumer| consumer["enable"] == false));
    let mut kodi = seeded[0].clone();
    assert_eq!(kodi["implementation"], "XbmcMetadata");
    let kodi_id = kodi["id"].as_i64().unwrap();
    kodi["enable"] = json!(true);
    kodi["fields"][3]["value"] = json!(false);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/metadata/{kodi_id}"),
        Some(kodi),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v1/metadata/{id}", saved.status, &saved.body);
    let shown = send(&app, "GET", &format!("/api/v1/metadata/{kodi_id}"), None).await;
    assert_eq!(shown.body["enable"], true);
    assert_eq!(shown.body["fields"][3]["value"], false);

    // The other libraries' consumers are apart.
    let wrong = send(&app, "GET", &format!("/api/v3/metadata/{kodi_id}"), None).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
    let shows = send(&app, "GET", "/api/v5/metadata", None).await;
    assert!(
        shows
            .body
            .as_array()
            .unwrap()
            .iter()
            .all(|consumer| consumer["enable"] == false)
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_connections_have_lidarrs_events_and_link_to_the_other_copies(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);

    // Lidarr's events, fields and links.
    let schema = send(&app, "GET", "/api/v1/notification/schema", None).await;
    spec.check(
        "get",
        "/api/v1/notification/schema",
        schema.status,
        &schema.body,
    );
    let template = |name: &str| {
        schema
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|template| template["implementation"] == name)
            .unwrap()
            .clone()
    };
    let emby = template("MediaBrowser");
    assert_eq!(emby["supportsOnReleaseImport"], true);
    assert_eq!(emby["supportsOnUpgrade"], true);
    assert_eq!(emby["supportsOnDownloadFailure"], false);
    assert_eq!(emby.get("onSeriesAdd"), None);
    assert_eq!(emby.get("onManualInteractionRequired"), None);
    assert!(
        emby["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|field| field["name"] != "mapFrom")
    );
    let telegram_template = template("Telegram");
    assert_eq!(telegram_template["supportsOnRename"], false);
    assert_eq!(telegram_template["supportsOnTrackRetag"], false);
    assert_eq!(telegram_template["supportsOnArtistAdd"], true);
    let discord = template("Discord");
    assert_eq!(
        discord["infoLink"],
        "https://wiki.servarr.com/lidarr/supported#discord"
    );
    assert_eq!(
        field(&discord, "importFields"),
        json!((0..10).collect::<Vec<i32>>())
    );
    assert_eq!(
        template("Webhook")["link"],
        "https://wiki.servarr.com/lidarr/settings#connections"
    );

    // A shows' Telegram with the instance name in its title, and the same
    // chat added to the music, linked.
    let mut show_body = telegram("Chat", "42");
    show_body["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "includeInstanceNameInTitle", "value": true}));
    let show = send(&app, "POST", "/api/v5/connection", Some(show_body)).await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();
    let music = send(
        &app,
        "POST",
        "/api/v1/notification",
        Some(telegram("Chat", "42")),
    )
    .await;
    assert_eq!(music.status, StatusCode::CREATED, "{}", music.body);
    spec.check("post", "/api/v1/notification", music.status, &music.body);
    let music_id = music.body["id"].as_i64().unwrap();
    assert_eq!(
        music.location.as_deref(),
        Some(format!("/api/v1/notification/{music_id}").as_str())
    );

    // An event turned on makes it enabled and tested; forceSave skips the
    // test on PUT. The chat reaches the shows' copy, its instance name
    // option stays.
    let mut enabled = music.body.clone();
    enabled["onReleaseImport"] = json!(true);
    enabled["onArtistAdd"] = json!(true);
    for field in enabled["fields"].as_array_mut().unwrap() {
        if field["name"] == "chatId" {
            field["value"] = json!("43");
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/notification/{music_id}?forceSave=true"),
        Some(enabled),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/notification/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["onReleaseImport"], true);
    assert_eq!(saved.body["onArtistAdd"], true);
    let show = send(&app, "GET", &format!("/api/v5/connection/{show_id}"), None).await;
    assert_eq!(field(&show.body, "chatId"), "43");
    assert_eq!(field(&show.body, "includeInstanceNameInTitle"), true);
    let music = send(
        &app,
        "GET",
        &format!("/api/v1/notification/{music_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/notification/{id}",
        music.status,
        &music.body,
    );
    assert_eq!(music.body["onArtistAdd"], true);
    assert_eq!(
        field(&music.body, "includeInstanceNameInTitle"),
        Value::Null
    );

    // Lidarr's validator.
    let mut empty = telegram("Other", "");
    empty["onGrab"] = json!(true);
    let refused = send(&app, "POST", "/api/v1/notification", Some(empty)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "ChatId");

    // Deleting the music's copy leaves the shows'.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/notification/{music_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    let none = send(&app, "GET", "/api/v1/notification", None).await;
    spec.check("get", "/api/v1/notification", none.status, &none.body);
    assert_eq!(none.body, json!([]));
    let shows = send(&app, "GET", "/api/v5/connection", None).await;
    assert_eq!(shows.body.as_array().unwrap().len(), 1);
}

const MUSIC_CAPS: &str = r#"<caps><limits max="100" default="100"/><searching>
<search available="yes" supportedParams="q"/>
<audio-search available="yes" supportedParams="q,artist,album"/>
</searching><categories><category id="3000" name="Audio"/></categories></caps>"#;

const MUSIC_FEED: &str = r#"<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>
<item><title>Made Up Band - First (2001) [MP3 320]</title><guid>first</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/first.nzb" length="60000" type="application/x-nzb"/>
<newznab:attr name="size" value="60000"/></item>
<item><title>Made Up Band - Second (2005) [FLAC]</title><guid>second</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/second.nzb" length="400000" type="application/x-nzb"/>
<newznab:attr name="size" value="400000"/></item>
<item><title>Other Band - Thing (2010) [FLAC]</title><guid>other</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/other.nzb" length="400000" type="application/x-nzb"/></item>
<item><title>random-garbage</title><guid>garbage</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/garbage.nzb" length="1000" type="application/x-nzb"/></item>
</channel></rss>"#;

/// An album's and an artist's interactive searches and the RSS feed's
/// decisions, as Lidarr's `/api/v1/release` shows them.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn album_and_artist_releases_are_searched_and_decided_as_lidarrs(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let hook = music_hook(&app).await;
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all", "searchForMissingAlbums": true},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    let albums = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist}"),
        None,
    )
    .await;
    let second = albums.body[1]["id"].as_i64().unwrap();
    // Lidarr's ArtistScannedHandler: the add asked for a missing search.
    let searches: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'MissingAlbumSearch'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(searches, [json!({"artistId": artist})]);

    let indexer = indexer_support::FakeIndexer::start().await;
    let downloads = format!("{}/download", indexer.base_url());
    indexer.with(|state| {
        state.caps = MUSIC_CAPS.to_owned();
        state.feed = MUSIC_FEED.replace("http://example.invalid", &downloads);
        for name in ["first.nzb", "second.nzb"] {
            state.files.push((
                name.to_owned(),
                br#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file subject="a"/></nzb>"#
                    .to_vec(),
            ));
        }
    });
    let settings = json!({"baseUrl": indexer.base_url(), "apiPath": "/api", "apiKey": "music-key",
                          "categories": [3000]});
    denkeeper_db::indexers::insert_indexer(
        &pool,
        denkeeper_profiles::Library::Music,
        &denkeeper_db::indexers::IndexerDefinition {
            name: "Usenet music".to_owned(),
            implementation: "Newznab".to_owned(),
            config_contract: "NewznabSettings".to_owned(),
            settings: settings.as_object().unwrap().clone(),
            enable_rss: true,
            enable_automatic_search: true,
            enable_interactive_search: true,
            protocol: "usenet".to_owned(),
            priority: 25,
            season_search_maximum_single_episode_age: 0,
            download_client_id: None,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    // Lidarr's `FreeSpaceSpecification` reads the importing switch: with
    // it on, a minimum no disk has rejects nothing.
    let mut media = send(&app, "GET", "/api/v1/config/mediamanagement", None)
        .await
        .body;
    media["skipFreeSpaceCheckWhenImporting"] = json!(true);
    media["minimumFreeSpaceWhenImporting"] = json!(2_000_000_000);
    let saved = send(&app, "PUT", "/api/v1/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let found = send(
        &app,
        "GET",
        &format!("/api/v1/release?albumId={second}"),
        None,
    )
    .await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    spec.check("get", "/api/v1/release", found.status, &found.body);
    let searches: Vec<String> = indexer
        .requests()
        .into_iter()
        .filter(|query| !query.contains("t=caps"))
        .collect();
    assert!(
        searches[0].starts_with("t=music&cat=3000&extended=1&apikey=music-key&offset=0&limit=100")
            && searches[0].ends_with("&q=&artist=Made%20Up%20Band&album=Second"),
        "{searches:?}"
    );
    let releases = found.body.as_array().unwrap();
    let titles: Vec<&str> = releases
        .iter()
        .map(|r| r["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Made Up Band - Second (2005) [FLAC]",
            "Made Up Band - First (2001) [MP3 320]",
            "Other Band - Thing (2010) [FLAC]",
            "random-garbage",
        ],
        "the artist's releases best first, then the others in order"
    );
    let best = &releases[0];
    assert_eq!(best["approved"], true, "{best}");
    assert_eq!(best["downloadAllowed"], true);
    assert_eq!(best["quality"]["quality"]["name"], "FLAC");
    assert_eq!(best["artistName"], "Made Up Band");
    assert_eq!(best["albumTitle"], "Second");
    assert_eq!(best["releaseWeight"], 0);
    assert_eq!(best["indexer"], "Usenet music");
    assert_eq!(best["protocol"], "usenet");
    assert!(best.get("artistId").is_none(), "only sent with a push");
    assert_eq!(releases[1]["rejected"], true);
    assert_eq!(
        releases[1]["rejections"],
        json!(["Album wasn't requested", "Wrong album"])
    );
    assert_eq!(releases[2]["rejections"], json!(["Unknown Artist"]));
    assert_eq!(releases[2]["downloadAllowed"], false);
    assert_eq!(
        releases[3]["rejections"],
        json!(["Unable to parse release"])
    );
    assert_eq!(releases[3]["quality"]["quality"]["name"], "Unknown");

    // With every track of Second in a FLAC file (19h3), Lidarr's disk
    // specifications read the files: no upgrade.
    let second_tracks: Vec<i32> = sqlx::query_scalar(
        "SELECT t.id FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
         WHERE r.album_id = $1 AND r.monitored",
    )
    .bind(i32::try_from(second).unwrap())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(!second_tracks.is_empty());
    for track in &second_tracks {
        sqlx::query(
            "WITH f AS (
                 INSERT INTO track_files (album_id, path, size, modified, quality_id)
                 VALUES ($1, '/nowhere/' || $2 || '.flac', 1, now(), 6) RETURNING id)
             UPDATE tracks SET track_file_id = (SELECT id FROM f) WHERE id = $2",
        )
        .bind(i32::try_from(second).unwrap())
        .bind(track)
        .execute(&pool)
        .await
        .unwrap();
    }
    let on_disk = send(
        &app,
        "GET",
        &format!("/api/v1/release?albumId={second}"),
        None,
    )
    .await;
    let flac = &on_disk.body[0];
    assert_eq!(flac["title"], "Made Up Band - Second (2005) [FLAC]");
    assert_eq!(flac["approved"], false, "{flac}");
    assert!(
        flac["rejections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason.as_str().unwrap().starts_with("Existing files")),
        "{flac}"
    );
    sqlx::query("DELETE FROM track_files WHERE album_id = $1")
        .bind(i32::try_from(second).unwrap())
        .execute(&pool)
        .await
        .unwrap();

    // Grabbing: the music's usenet blackhole takes the NZB; a history row
    // per album.
    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Music,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Music drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let posted = json!({"guid": "second", "indexerId": best["indexerId"], "title": best["title"]});
    let grabbed = send(&app, "POST", "/api/v1/release", Some(posted.clone())).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(grabbed.body, posted, "the request, echoed");
    assert!(
        nzb_folder
            .path()
            .join("Made Up Band - Second (2005) [FLAC].nzb")
            .exists()
    );
    let (event, album, quality, data): (String, Option<i32>, i32, Value) = sqlx::query_as(
        "SELECT event_type::text, album_id, quality_id, data FROM music_history WHERE artist_id = $1",
    )
    .bind(i32::try_from(artist).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (event.as_str(), album, quality),
        ("grabbed", Some(i32::try_from(second).unwrap()), 6)
    );
    assert_eq!(data["downloadClient"], "UsenetBlackhole");
    assert_eq!(data["releaseSource"], "InteractiveSearch");
    assert_eq!(data["protocol"], "UsenetDownloadProtocol");
    assert_eq!(data["downloadForced"], "False");
    assert_eq!(data["indexerFlags"], "0");
    assert_eq!(data["size"], "400000");
    // An unparsable release has no artist; an unknown artist's has the
    // searched one, as Lidarr's, for a forced grab (here, of a file the
    // indexer doesn't serve).
    let forced = send(
        &app,
        "POST",
        "/api/v1/release",
        Some(json!({"guid": "other", "indexerId": best["indexerId"]})),
    )
    .await;
    assert_eq!(forced.status, StatusCode::CONFLICT, "{}", forced.body);
    let unknown = send(
        &app,
        "POST",
        "/api/v1/release",
        Some(json!({"guid": "garbage", "indexerId": best["indexerId"]})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(
        unknown.body["message"],
        "Unable to find matching artist and albums"
    );
    let expired = send(
        &app,
        "POST",
        "/api/v1/release",
        Some(json!({"guid": "nothing", "indexerId": 1})),
    )
    .await;
    assert_eq!(expired.status, StatusCode::NOT_FOUND);
    let invalid = send(&app, "POST", "/api/v1/release", Some(json!({"guid": ""}))).await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert_eq!(invalid.body[0]["propertyName"], "IndexerId");
    assert_eq!(invalid.body[1]["errorCode"], "NotEmptyValidator");

    // A tracked grab keeps its albums in order (a blackhole gives none).
    let client: i32 = sqlx::query_scalar("SELECT id FROM download_clients LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let first = albums.body[0]["id"].as_i64().unwrap();
    let tracked = denkeeper_db::downloads::record_music_grab(
        &mut connection,
        &denkeeper_db::downloads::MusicGrab {
            download_client_id: client,
            download_id: "SABnzbd_nzo_1".to_owned(),
            protocol: denkeeper_profiles::DownloadProtocol::Usenet,
            title: "Made Up Band - Discography".to_owned(),
            indexer: "Usenet music".to_owned(),
            artist_id: i32::try_from(artist).unwrap(),
            album_ids: vec![
                i32::try_from(second).unwrap(),
                i32::try_from(first).unwrap(),
            ],
        },
    )
    .await
    .unwrap();
    let held: Vec<i32> = sqlx::query_scalar(
        "SELECT album_id FROM tracked_download_albums WHERE tracked_download_id = $1 ORDER BY position",
    )
    .bind(tracked)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(held, [second, first].map(|id| i32::try_from(id).unwrap()));
    drop(connection);

    // The grab in the history, Lidarr's shape.
    let history = send(
        &app,
        "GET",
        "/api/v1/history?includeArtist=true&includeAlbum=true&sortKey=albums.title",
        None,
    )
    .await;
    assert_eq!(history.status, StatusCode::OK, "{}", history.body);
    spec.check("get", "/api/v1/history", history.status, &history.body);
    assert_eq!(history.body["totalRecords"], 1);
    assert_eq!(history.body["sortKey"], "albums.title");
    let row = &history.body["records"][0];
    assert_eq!(row["eventType"], "grabbed");
    assert_eq!(row["albumId"], second);
    assert_eq!(row["trackId"], 0);
    assert_eq!(row["quality"]["quality"]["name"], "FLAC");
    assert_eq!(row["artist"]["id"], artist);
    assert_eq!(row["album"]["title"], "Second");
    assert!(row.get("track").is_none(), "not asked for");
    assert!(row.get("downloadId").is_none(), "a blackhole gives none");
    let failures = send(&app, "GET", "/api/v1/history?eventType=4", None).await;
    assert_eq!(failures.body["totalRecords"], 0);
    let by_quality = send(
        &app,
        "GET",
        &format!("/api/v1/history?quality=6&artistIds={artist}"),
        None,
    )
    .await;
    assert_eq!(by_quality.body["totalRecords"], 1);
    let since = send(
        &app,
        "GET",
        "/api/v1/history/since?date=2020-01-01T00:00:00Z&eventType=grabbed",
        None,
    )
    .await;
    assert_eq!(since.status, StatusCode::OK, "{}", since.body);
    spec.check("get", "/api/v1/history/since", since.status, &since.body);
    assert_eq!(since.body.as_array().unwrap().len(), 1);
    let of_album = send(
        &app,
        "GET",
        &format!("/api/v1/history/artist?artistId={artist}&albumId={second}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/history/artist",
        of_album.status,
        &of_album.body,
    );
    assert_eq!(of_album.body.as_array().unwrap().len(), 1);
    let of_first = send(
        &app,
        "GET",
        &format!(
            "/api/v1/history/artist?artistId={artist}&albumId={}",
            albums.body[0]["id"]
        ),
        None,
    )
    .await;
    assert_eq!(of_first.body, json!([]));
    let no_artist = send(&app, "GET", "/api/v1/history/artist?artistId=999", None).await;
    assert_eq!(no_artist.status, StatusCode::NOT_FOUND);

    // The blocklist: paged with each row's artist, removed one at a time
    // or in bulk.
    let mut connection = pool.acquire().await.unwrap();
    let mut blocked = Vec::new();
    for title in [
        "Made Up Band - First (2001) [MP3 320]",
        "Made Up Band - Second (2005) [FLAC]",
    ] {
        blocked.push(
            denkeeper_db::music::NewMusicBlocklist {
                artist_id: i32::try_from(artist).unwrap(),
                album_ids: vec![i32::try_from(second).unwrap()],
                source_title: title.to_owned(),
                quality_id: 6,
                revision_version: 1,
                revision_real: 0,
                revision_is_repack: false,
                published_date: None,
                size: Some(400_000),
                protocol: "usenet".to_owned(),
                indexer: Some("Usenet music".to_owned()),
                indexer_flags: 0,
                message: Some("Download failed".to_owned()),
                torrent_info_hash: None,
            }
            .insert(&mut connection)
            .await
            .unwrap(),
        );
    }
    drop(connection);
    let listed = send(
        &app,
        "GET",
        "/api/v1/blocklist?sortKey=sourceTitle&sortDirection=ascending",
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    spec.check("get", "/api/v1/blocklist", listed.status, &listed.body);
    assert_eq!(listed.body["totalRecords"], 2);
    let first_blocked = &listed.body["records"][0];
    assert_eq!(
        first_blocked["sourceTitle"],
        "Made Up Band - First (2001) [MP3 320]"
    );
    assert_eq!(first_blocked["albumIds"], json!([second]));
    assert_eq!(first_blocked["protocol"], "usenet");
    assert_eq!(first_blocked["artist"]["artistName"], "Made Up Band");
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v1/blocklist/{}", blocked[0]),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK);
    let bulk = send(
        &app,
        "DELETE",
        "/api/v1/blocklist/bulk",
        Some(json!({"ids": [blocked[1], 999]})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    let emptied = send(&app, "GET", "/api/v1/blocklist", None).await;
    assert_eq!(emptied.body["totalRecords"], 0);

    // The music client's poll: downloads in the watch folder are matched
    // to the artist and its album by their titles.
    for name in [
        "Made Up Band - Second (2005) [FLAC]",
        "Nobody Here - Nothing (2010) [FLAC]",
    ] {
        let folder = watch_folder.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("01 - One.flac"), b"audio").unwrap();
    }
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let tracked: Vec<(String, Option<i32>, String)> = sqlx::query_as(
        "SELECT title, artist_id, state FROM tracked_downloads WHERE artist_id IS NOT NULL
            OR title LIKE 'Nobody%' ORDER BY title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let artist_id = i32::try_from(artist).unwrap();
    assert_eq!(
        tracked,
        [
            (
                "Made Up Band - Discography".to_owned(),
                Some(artist_id),
                "downloading".to_owned()
            ),
            (
                "Made Up Band - Second (2005) [FLAC]".to_owned(),
                Some(artist_id),
                "downloading".to_owned()
            ),
            (
                "Nobody Here - Nothing (2010) [FLAC]".to_owned(),
                None,
                "downloading".to_owned()
            ),
        ]
    );
    let polled = denkeeper_db::downloads::music_queue_downloads(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.view.title.starts_with("Made Up Band - Second"))
        .unwrap();
    assert_eq!(polled.album_ids, [i32::try_from(second).unwrap()]);
    let shows = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(
        shows.body["totalRecords"], 0,
        "the shows' queue has its own"
    );

    // Lidarr's queue: an item per album of a known artist's download; the
    // unknown one only when asked for.
    let queue = send(
        &app,
        "GET",
        "/api/v1/queue?includeArtist=true&includeAlbum=true",
        None,
    )
    .await;
    spec.check("get", "/api/v1/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    assert_eq!(queue.body["sortKey"], "timeleft");
    assert_eq!(queue.body["sortDirection"], "descending");
    let item = &queue.body["records"][0];
    assert_eq!(item["artistId"], artist);
    assert_eq!(item["albumId"], second);
    assert_eq!(item["title"], "Made Up Band - Second (2005) [FLAC]");
    assert_eq!(item["quality"]["quality"]["name"], "FLAC");
    assert_eq!(item["trackedDownloadState"], "downloading");
    assert_eq!(item["trackedDownloadStatus"], "ok");
    assert_eq!(item["artist"]["id"], artist);
    assert_eq!(item["album"]["id"], second);
    assert_eq!(item["downloadForced"], false);
    assert!(item["customFormats"].is_array());
    let bare = send(&app, "GET", "/api/v1/queue", None).await;
    assert!(
        bare.body["records"][0].get("artist").is_none(),
        "{}",
        bare.body
    );
    let all = send(
        &app,
        "GET",
        "/api/v1/queue?includeUnknownArtistItems=true&sortKey=artists.sortName&sortDirection=ascending",
        None,
    )
    .await;
    spec.check("get", "/api/v1/queue", all.status, &all.body);
    assert_eq!(all.body["totalRecords"], 2);
    let titles: Vec<&str> = all.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Made Up Band - Second (2005) [FLAC]",
            "Nobody Here - Nothing (2010) [FLAC]"
        ]
    );
    assert!(all.body["records"][1].get("artistId").is_none());
    let filtered = send(
        &app,
        "GET",
        "/api/v1/queue?includeUnknownArtistItems=true&protocol=TorrentDownloadProtocol",
        None,
    )
    .await;
    assert_eq!(
        filtered.body["totalRecords"], 0,
        "the blackhole is usenet's"
    );
    let by_quality = send(&app, "GET", "/api/v1/queue?quality=1", None).await;
    assert_eq!(by_quality.body["totalRecords"], 0);
    let status = send(&app, "GET", "/api/v1/queue/status", None).await;
    spec.check("get", "/api/v1/queue/status", status.status, &status.body);
    assert_eq!(
        (
            &status.body["totalCount"],
            &status.body["count"],
            &status.body["unknownCount"]
        ),
        (&json!(2), &json!(1), &json!(1))
    );
    let details = send(
        &app,
        "GET",
        &format!("/api/v1/queue/details?artistId={artist}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/queue/details",
        details.status,
        &details.body,
    );
    assert_eq!(details.body.as_array().unwrap().len(), 1);
    assert_eq!(details.body[0]["album"]["id"], second, "albums by default");
    let by_album = send(&app, "GET", "/api/v1/queue/details?albumIds=999", None).await;
    assert_eq!(by_album.body, json!([]));

    // The artist's search: by name alone, both monitored albums wanted;
    // Second's FLAC is already in the queue (Lidarr's QueueSpecification).
    let by_artist = send(
        &app,
        "GET",
        &format!("/api/v1/release?artistId={artist}"),
        None,
    )
    .await;
    assert_eq!(by_artist.status, StatusCode::OK, "{}", by_artist.body);
    let last = indexer
        .requests()
        .into_iter()
        .rfind(|query| !query.contains("t=caps"))
        .unwrap();
    assert!(last.ends_with("&q=&artist=Made%20Up%20Band"), "{last}");
    let approved: Vec<&str> = by_artist
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["approved"] == true)
        .map(|r| r["title"].as_str().unwrap())
        .collect();
    assert_eq!(approved, ["Made Up Band - First (2001) [MP3 320]"]);
    let queued = by_artist
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["title"] == "Made Up Band - Second (2005) [FLAC]")
        .unwrap();
    assert_eq!(
        queued["rejections"],
        json!(["Release in queue already meets cutoff: FLAC v1"]),
        "{queued}"
    );

    // Lidarr's AlbumSearch and ArtistSearch commands: Second's search
    // grabs nothing (queued), the artist's grabs First.
    let searched = denkeeper_server::music_search::music_search_commands::album_search(
        &pool,
        &command("AlbumSearch", json!({"albumIds": [second]})),
    )
    .await
    .unwrap();
    assert_eq!(
        searched.as_deref(),
        Some("Album search completed. 0 reports downloaded.")
    );
    let last_search: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT last_search_time FROM albums WHERE id = $1")
            .bind(i32::try_from(second).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(last_search.is_some());
    let searched = denkeeper_server::music_search::music_search_commands::artist_search(
        &pool,
        &command("ArtistSearch", json!({"artistId": artist})),
    )
    .await
    .unwrap();
    assert_eq!(
        searched.as_deref(),
        Some("Artist search completed. 1 reports downloaded.")
    );
    let grabbed: Vec<String> = sqlx::query_scalar(
        "SELECT data->>'releaseSource' FROM music_history
         WHERE source_title LIKE 'Made Up Band - First%' AND event_type = 'grabbed'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(grabbed, ["UserInvokedSearch"]);
    let missing = denkeeper_server::music_search::music_search_commands::album_search(
        &pool,
        &command("AlbumSearch", json!({"albumIds": [999]})),
    )
    .await
    .unwrap_err();
    assert_eq!(missing.message, "Album with ID 999 does not exist");

    // Lidarr's MarkAsFailed for First's grab: the release blocklisted, a
    // downloadFailed row for its album, and an AlbumSearch to replace it.
    let first = albums.body[0]["id"].as_i64().unwrap();
    let grab_id: i32 = sqlx::query_scalar(
        "SELECT id FROM music_history
         WHERE source_title LIKE 'Made Up Band - First%' AND event_type = 'grabbed'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let marked = send(
        &app,
        "POST",
        &format!("/api/v1/history/failed/{grab_id}"),
        None,
    )
    .await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);
    assert_eq!(marked.body, json!({}));
    let blocked: (Vec<i32>, String, Option<String>) = sqlx::query_as(
        "SELECT album_ids, protocol, message FROM music_blocklist
         WHERE source_title LIKE 'Made Up Band - First%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        blocked,
        (
            vec![i32::try_from(first).unwrap()],
            "usenet".to_owned(),
            Some("Manually marked as failed".to_owned())
        )
    );
    let failed_rows: Vec<(Option<i32>, String)> = sqlx::query_as(
        "SELECT album_id, data->>'message' FROM music_history WHERE event_type = 'downloadFailed'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        failed_rows,
        [(
            Some(i32::try_from(first).unwrap()),
            "Manually marked as failed".to_owned()
        )]
    );
    let redownload: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'AlbumSearch' ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(redownload.len(), 1);
    assert_eq!(redownload[0]["albumIds"], json!([first]));
    let gone = send(&app, "POST", "/api/v1/history/failed/999999", None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    // Queue removal: ignoring Second's download (not from the client),
    // removing the unknown one from the client; unknown ids are a 404
    // alone and skipped in bulk; there are no pending releases to grab.
    let all = send(
        &app,
        "GET",
        "/api/v1/queue?includeUnknownArtistItems=true",
        None,
    )
    .await;
    let id_of = |prefix: &str| {
        all.body["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["title"].as_str().unwrap().starts_with(prefix))
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    let (second_item, unknown_item) = (id_of("Made Up Band - Second"), id_of("Nobody Here"));
    let ignored = send(
        &app,
        "DELETE",
        &format!("/api/v1/queue/{second_item}?removeFromClient=false"),
        None,
    )
    .await;
    assert_eq!(ignored.status, StatusCode::OK, "{}", ignored.body);
    let ignored_rows: Vec<(Option<i32>, String)> = sqlx::query_as(
        "SELECT album_id, data->>'message' FROM music_history WHERE event_type = 'downloadIgnored'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        ignored_rows,
        [(
            Some(i32::try_from(second).unwrap()),
            "Manually ignored".to_owned()
        )]
    );
    assert!(
        watch_folder
            .path()
            .join("Made Up Band - Second (2005) [FLAC]")
            .exists(),
        "left in the client"
    );
    let removed = send(
        &app,
        "DELETE",
        "/api/v1/queue/bulk",
        Some(json!({"ids": [unknown_item, 12345]})),
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.body);
    assert_eq!(removed.body, json!({}));
    assert!(
        !watch_folder
            .path()
            .join("Nobody Here - Nothing (2010) [FLAC]")
            .exists(),
        "removed from the client"
    );
    let left = send(
        &app,
        "GET",
        "/api/v1/queue?includeUnknownArtistItems=true",
        None,
    )
    .await;
    assert_eq!(left.body["totalRecords"], 0, "{}", left.body);
    let missing = send(&app, "DELETE", "/api/v1/queue/12345", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let no_pending = send(&app, "POST", "/api/v1/queue/grab/12345", None).await;
    assert_eq!(no_pending.status, StatusCode::NOT_FOUND);
    let none = send(
        &app,
        "POST",
        "/api/v1/queue/grab/bulk",
        Some(json!({"ids": []})),
    )
    .await;
    assert_eq!(none.body, json!({}));

    // Pending releases: a long usenet delay (the release is months old)
    // holds Second's release back in an automatic search (a user's passes
    // it), as Lidarr's PendingReleaseService; shown in the queue as
    // `delay`.
    let automatic = || {
        let mut automatic = command("AlbumSearch", json!({"albumIds": [second]}));
        automatic.trigger = denkeeper_db::commands::Trigger::Unspecified;
        automatic
    };
    sqlx::query(
        "UPDATE music_delay_profiles SET usenet_delay = 1000000, bypass_if_highest_quality = false",
    )
    .execute(&pool)
    .await
    .unwrap();
    let held =
        denkeeper_server::music_search::music_search_commands::album_search(&pool, &automatic())
            .await
            .unwrap();
    assert_eq!(
        held.as_deref(),
        Some("Album search completed. 0 reports downloaded.")
    );
    let pending: Vec<(String, Vec<i32>, String)> =
        sqlx::query_as("SELECT reason, album_ids, release_source FROM music_pending_releases")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        pending,
        [(
            "delay".to_owned(),
            vec![i32::try_from(second).unwrap()],
            "Search".to_owned()
        )]
    );
    let queue = send(&app, "GET", "/api/v1/queue", None).await;
    spec.check("get", "/api/v1/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    let item = &queue.body["records"][0];
    assert_eq!(item["status"], "delay");
    assert_eq!(item["albumId"], second);
    assert_eq!(item["title"], "Made Up Band - Second (2005) [FLAC]");
    assert!(item.get("trackedDownloadState").is_none(), "{item}");
    assert!(item.get("downloadId").is_none(), "{item}");
    assert!(item["estimatedCompletionTime"].is_string());
    let status = send(&app, "GET", "/api/v1/queue/status", None).await;
    assert_eq!(
        (&status.body["totalCount"], &status.body["count"]),
        (&json!(1), &json!(1))
    );
    // Holding it again keeps one row.
    denkeeper_server::music_search::music_search_commands::album_search(&pool, &automatic())
        .await
        .unwrap();
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM music_pending_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    // Grabbed from the queue: sent to the client, no longer held.
    let pending_id = item["id"].as_i64().unwrap();
    let grabbed = send(
        &app,
        "POST",
        &format!("/api/v1/queue/grab/{pending_id}"),
        None,
    )
    .await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM music_pending_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    let sources: Vec<String> = sqlx::query_scalar(
        "SELECT data->>'releaseSource' FROM music_history
         WHERE source_title LIKE 'Made Up Band - Second%' AND event_type = 'grabbed'
         ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(sources.last().map(String::as_str), Some("Search"));
    // Held again and removed with a blocklist.
    denkeeper_server::music_search::music_search_commands::album_search(&pool, &automatic())
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v1/queue", None).await;
    let pending_id = queue.body["records"][0]["id"].as_i64().unwrap();
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v1/queue/{pending_id}?blocklist=true"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.body);
    let message: String = sqlx::query_scalar(
        "SELECT message FROM music_blocklist WHERE source_title LIKE 'Made Up Band - Second%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(message, "Pending release manually blocklisted");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM music_pending_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    sqlx::query("UPDATE music_delay_profiles SET usenet_delay = 0")
        .execute(&pool)
        .await
        .unwrap();

    // RSS sync (Lidarr's RssSyncService): with the blocklist cleared and a
    // long delay, the feed's First is held (Second's recent grab meets the
    // cutoff: Lidarr's HistorySpecification); once First's album is
    // unmonitored, the next sync drops it (RemoveRejected).
    sqlx::query("DELETE FROM music_blocklist")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE music_delay_profiles SET usenet_delay = 1000000")
        .execute(&pool)
        .await
        .unwrap();
    let synced = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(
        synced
            .as_deref()
            .unwrap()
            .ends_with("Reports grabbed: 0, Reports pending: 1"),
        "{synced:?}"
    );
    let held: Vec<(Vec<i32>, String, String)> = sqlx::query_as(
        "SELECT album_ids, reason, release_source FROM music_pending_releases ORDER BY title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        held,
        [(
            vec![i32::try_from(first).unwrap()],
            "delay".to_owned(),
            "Rss".to_owned()
        )]
    );
    sqlx::query("UPDATE albums SET monitored = false WHERE id = $1")
        .bind(i32::try_from(first).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let held: Vec<Vec<i32>> =
        sqlx::query_scalar("SELECT album_ids FROM music_pending_releases ORDER BY title")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(held.is_empty(), "{held:?}");
    sqlx::query("UPDATE albums SET monitored = true WHERE id = $1")
        .bind(i32::try_from(first).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE music_delay_profiles SET usenet_delay = 0")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM music_pending_releases")
        .execute(&pool)
        .await
        .unwrap();

    // Without a search: the RSS feed's decisions, unparsable ones left out.
    let rss = send(&app, "GET", "/api/v1/release", None).await;
    assert_eq!(rss.status, StatusCode::OK, "{}", rss.body);
    spec.check("get", "/api/v1/release", rss.status, &rss.body);
    let last = indexer
        .requests()
        .into_iter()
        .rfind(|query| !query.contains("t=caps"))
        .unwrap();
    assert!(last.starts_with("t=music&cat=3000"), "{last}");
    assert_eq!(rss.body.as_array().unwrap().len(), 3, "{}", rss.body);

    let unknown = send(&app, "GET", "/api/v1/release?albumId=999", None).await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.body["message"], "Album with ID 999 does not exist");

    // Pushed releases (Lidarr's ReleasePushController): judged as RSS,
    // held by the delay; a title that doesn't parse is a 400.
    let invalid = send(
        &app,
        "POST",
        "/api/v1/release/push",
        Some(json!({"protocol": "usenet"})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    sqlx::query("UPDATE music_delay_profiles SET usenet_delay = 1000000")
        .execute(&pool)
        .await
        .unwrap();
    let pushed = |title: &str| {
        json!({"title": title, "downloadUrl": format!("{downloads}/first.nzb"),
               "protocol": "UsenetDownloadProtocol",
               "publishDate": chrono::Utc::now().to_rfc3339(),
               "indexer": "usenet MUSIC", "size": 50_000})
    };
    let held = send(
        &app,
        "POST",
        "/api/v1/release/push",
        Some(pushed("Made Up Band - First (2001) [MP3 320]")),
    )
    .await;
    assert_eq!(held.status, StatusCode::OK, "{}", held.body);
    spec.check("post", "/api/v1/release/push", held.status, &held.body);
    assert_eq!(held.body["temporarilyRejected"], true, "{}", held.body);
    assert_eq!(
        held.body["indexerId"], best["indexerId"],
        "resolved by name"
    );
    assert_eq!(held.body["protocol"], "usenet");
    let pending: Vec<(Vec<i32>, String, String)> =
        sqlx::query_as("SELECT album_ids, reason, release_source FROM music_pending_releases")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        pending,
        [(
            vec![i32::try_from(first).unwrap()],
            "delay".to_owned(),
            "ReleasePush".to_owned()
        )]
    );
    let garbage = send(
        &app,
        "POST",
        "/api/v1/release/push",
        Some(pushed("random-garbage")),
    )
    .await;
    assert_eq!(garbage.status, StatusCode::BAD_REQUEST, "{}", garbage.body);
    assert_eq!(garbage.body[0]["errorMessage"], "Unable to parse");
    sqlx::query("UPDATE music_delay_profiles SET usenet_delay = 0")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM music_pending_releases")
        .execute(&pool)
        .await
        .unwrap();
    // Lidarr's BlockedIndexerSpecification: a push from the indexer while
    // it backs off waits.
    sqlx::query(
        "INSERT INTO indexer_status (indexer_id, escalation_level, disabled_till)
         VALUES ($1, 1, '2099-01-01T12:00:00Z')
         ON CONFLICT (indexer_id) DO UPDATE SET escalation_level = 1,
                                                disabled_till = EXCLUDED.disabled_till",
    )
    .bind(i32::try_from(best["indexerId"].as_i64().unwrap()).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let blocked = send(
        &app,
        "POST",
        "/api/v1/release/push",
        Some(pushed("Made Up Band - First (2001) [MP3 320]")),
    )
    .await;
    assert_eq!(blocked.status, StatusCode::OK, "{}", blocked.body);
    let message = "Indexer Usenet music is blocked till 1/1/2099 12:00:00 PM due to failures, \
                   cannot grab release.";
    assert!(
        blocked.body["rejections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|rejection| rejection == message),
        "{}",
        blocked.body
    );
    sqlx::query("DELETE FROM indexer_status")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM music_pending_releases")
        .execute(&pool)
        .await
        .unwrap();

    // Lidarr's MissingAlbumSearch: with the queue cleared, every missing
    // album of the artist is searched, least recently searched first;
    // what it grabs is queued, so a second run searches none.
    sqlx::query("DELETE FROM tracked_downloads")
        .execute(&pool)
        .await
        .unwrap();
    let wanted: Vec<i32> = sqlx::query_scalar(
        "SELECT al.id FROM albums al WHERE al.monitored AND al.release_date <= current_date ORDER BY al.id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let before = chrono::Utc::now();
    let searched = denkeeper_server::music_search::music_search_commands::missing_album_search(
        &pool,
        &command("MissingAlbumSearch", json!({"artistId": artist})),
    )
    .await
    .unwrap();
    let message = searched.unwrap();
    assert!(
        message.starts_with(&format!("Completed search for {} albums. ", wanted.len())),
        "{message}"
    );
    let stale: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM albums WHERE id = ANY($1) AND last_search_time < $2",
    )
    .bind(&wanted)
    .bind(before)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stale, 0);
    assert_eq!(
        message,
        format!(
            "Completed search for {n} albums. {n} reports downloaded.",
            n = wanted.len()
        )
    );
    // The blackhole's grabs reach the queue once its watch folder is
    // polled; queued albums aren't searched again.
    for name in [
        "Made Up Band - First (2001) [MP3 320]",
        "Made Up Band - Second (2005) [FLAC]",
    ] {
        let folder = watch_folder.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("01 - One.flac"), b"audio").unwrap();
    }
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let again = denkeeper_server::music_search::music_search_commands::missing_album_search(
        &pool,
        &command("MissingAlbumSearch", json!({})),
    )
    .await
    .unwrap();
    assert_eq!(
        again.as_deref(),
        Some("Completed search for 0 albums. 0 reports downloaded.")
    );

    // The music's Webhook heard the grabs, Lidarr's release with them.
    let bodies = delivered(&pool, &hook).await;
    let grab = bodies
        .iter()
        .find(|body| body["eventType"] == "Grab")
        .unwrap_or_else(|| panic!("{bodies:?}"));
    assert!(grab["release"]["releaseTitle"].is_string(), "{grab}");
    assert!(!grab["albums"].as_array().unwrap().is_empty(), "{grab}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn artists_are_moved_and_edited_in_bulk(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let app = app_with(pool.clone(), Some(client));
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    for (name, root) in [("One", &first), ("Two", &second)] {
        let made = send(
            &app,
            "POST",
            "/api/v1/rootfolder",
            Some(json!({"name": name, "path": root.path(),
                        "defaultMetadataProfileId": metadata,
                        "defaultQualityProfileId": quality})),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    }
    // The folder comes from the naming settings, in lookups and adds.
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["artistFolderFormat"] = json!("{Artist.Name}");
    let saved = send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let found = send(
        &app,
        "GET",
        "/api/v1/artist/lookup?term=Made%20Up%20Band",
        None,
    )
    .await;
    assert_eq!(found.body[0]["folder"], "Made.Up.Band");
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST,
            "rootFolderPath": first.path(), "qualityProfileId": quality,
            "metadataProfileId": metadata, "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let id = added.body["id"].as_i64().unwrap();
    let old = first.path().join("Made.Up.Band");
    assert_eq!(added.body["path"], json!(old.to_str().unwrap()));
    std::fs::create_dir_all(old.join("First")).unwrap();
    std::fs::write(old.join("First/01 One.flac"), b"flac").unwrap();
    sqlx::query(
        "INSERT INTO track_files (path, size, modified, quality_id)
         SELECT $1, 4, now(), min(quality) FROM music_quality_definitions",
    )
    .bind(old.join("First/01 One.flac").to_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let track_path = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT path FROM track_files")
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };

    // A new path with `moveFiles`: queued, the path kept until it moves.
    let mut artist = send(&app, "GET", &format!("/api/v1/artist/{id}"), None)
        .await
        .body;
    let moved = second.path().join("Moved Band");
    artist["path"] = json!(moved);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/artist/{id}?moveFiles=true"),
        Some(artist.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v1/artist/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["path"], json!(old.to_str().unwrap()));
    let body: Value = sqlx::query_scalar("SELECT body FROM commands WHERE name = 'MoveArtist'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(body["destinationPath"], json!(moved.to_str().unwrap()));
    // Another change while it is pending keeps the path.
    artist["path"] = json!(first.path().join("Elsewhere"));
    let kept = send(
        &app,
        "PUT",
        &format!("/api/v1/artist/{id}"),
        Some(artist.clone()),
    )
    .await;
    assert_eq!(kept.body["path"], json!(old.to_str().unwrap()));
    denkeeper_server::import::series_folder::move_artist(&pool, &command("MoveArtist", body))
        .await
        .unwrap();
    assert!(moved.join("First/01 One.flac").is_file());
    assert!(!old.exists());
    let got = send(&app, "GET", &format!("/api/v1/artist/{id}"), None)
        .await
        .body;
    assert_eq!(got["path"], json!(moved.to_str().unwrap()));
    assert_eq!(
        track_path().await,
        moved.join("First/01 One.flac").to_str().unwrap()
    );

    // A new path without: set, the track files' paths following.
    let mut artist = got;
    artist["path"] = json!(second.path().join("Renamed Band"));
    let saved = send(&app, "PUT", &format!("/api/v1/artist/{id}"), Some(artist)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(
        track_path().await,
        second
            .path()
            .join("Renamed Band/First/01 One.flac")
            .to_str()
            .unwrap()
    );

    // The editor: Lidarr's rules, then the changes.
    let bad = send(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [id], "rootFolderPath": "/not/a/root", "qualityProfileId": 999})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let codes: Vec<&str> = bad
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorCode"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        ["RootFolderExistsValidator", "QualityProfileExistsValidator"]
    );
    let tag = send(&app, "POST", "/api/v1/tag", Some(json!({"label": "loud"})))
        .await
        .body["id"]
        .clone();
    let edited = send(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(
            json!({"artistIds": [id, 9999], "monitored": false, "monitorNewItems": "none",
                    "rootFolderPath": first.path(), "tags": [tag], "applyTags": "add"}),
        ),
    )
    .await;
    // Lidarr's spec documents no body; its controller sends the artists.
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    assert_eq!(edited.body.as_array().unwrap().len(), 1);
    let one = &edited.body[0];
    assert_eq!(one["monitored"], false);
    assert_eq!(one["monitorNewItems"], "none");
    assert_eq!(one["tags"], json!([tag]));
    let unknown = send(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [id], "monitorNewItems": "sometimes"})),
    )
    .await;
    assert_eq!(
        unknown.status,
        StatusCode::BAD_REQUEST,
        "Lidarr's enum converter refuses it: {}",
        unknown.body
    );
    let kept = send(&app, "GET", &format!("/api/v1/artist/{id}"), None).await;
    assert_eq!(kept.body["monitorNewItems"], "none", "not turned into all");
    assert_eq!(
        one["path"],
        json!(first.path().join("Renamed Band").to_str().unwrap())
    );
    assert_eq!(
        track_path().await,
        first
            .path()
            .join("Renamed Band/First/01 One.flac")
            .to_str()
            .unwrap()
    );
    // With `moveFiles`, to the folder the naming settings give.
    let moving = send(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [id], "rootFolderPath": second.path(), "moveFiles": true})),
    )
    .await;
    assert_eq!(moving.status, StatusCode::ACCEPTED, "{}", moving.body);
    let body: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'MoveArtist' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        body["destinationPath"],
        json!(second.path().join("Made.Up.Band").to_str().unwrap())
    );
    // `{Artist SortName}` is MusicBrainz's sort name, not the search
    // name the artists' rows sort by (D192).
    denkeeper_server::import::series_folder::move_artist(&pool, &command("MoveArtist", body))
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["artistFolderFormat"] = json!("{Artist SortName}");
    let saved = send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let sorted = send(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [id], "rootFolderPath": first.path(), "moveFiles": true})),
    )
    .await;
    assert_eq!(sorted.status, StatusCode::ACCEPTED, "{}", sorted.body);
    let body: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'MoveArtist' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        body["destinationPath"],
        json!(first.path().join("Band, Made Up").to_str().unwrap())
    );

    let deleted = send(
        &app,
        "DELETE",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [id], "deleteFiles": false})),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    assert_eq!(
        send(&app, "GET", "/api/v1/artist", None).await.body,
        json!([])
    );
}

/// The artist-folder-as-root-folder rule checks the folder the format
/// gives; one by MusicBrainz's sort name isn't known before the artist
/// is fetched, so it isn't guessed from the name (D192).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_artist_folder_by_sort_name_is_not_guessed_from_the_name(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let app = app_with(pool.clone(), Some(client));
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("Made Up Band");
    std::fs::create_dir_all(&root).unwrap();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let made = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(json!({"name": "Named", "path": root,
                    "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality})),
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let add = json!({
        "artistName": "Made Up Band", "foreignArtistId": ARTIST, "sortName": "made up band",
        "rootFolderPath": root, "qualityProfileId": quality,
        "metadataProfileId": metadata, "addOptions": {"monitor": "none"},
    });
    // By name: the root folder is the artist's folder.
    let refused = send(&app, "POST", "/api/v1/artist", Some(add.clone())).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(
        refused.body[0]["errorCode"], "ArtistFolderAsRootFolderValidator",
        "{}",
        refused.body
    );
    // By sort name: `Band, Made Up`, inside it.
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["artistFolderFormat"] = json!("{Artist SortName}");
    let saved = send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let added = send(&app, "POST", "/api/v1/artist", Some(add)).await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert_eq!(
        added.body["path"],
        json!(root.join("Band, Made Up").to_str().unwrap())
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn album_studio_monitors_artists_and_albums(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    // "First" has a file, "Second" is missing.
    sqlx::query(
        "INSERT INTO track_files (album_id, path, size, modified, quality_id)
         SELECT (SELECT id FROM albums WHERE title = 'First'), '/music/one.flac', 4, now(),
                min(quality) FROM music_quality_definitions",
    )
    .execute(&pool)
    .await
    .unwrap();
    let monitored = || {
        let app = app.clone();
        async move {
            let albums = send(
                &app,
                "GET",
                &format!("/api/v1/album?artistId={artist}"),
                None,
            )
            .await;
            albums
                .body
                .as_array()
                .unwrap()
                .iter()
                .map(|album| {
                    (
                        album["title"].as_str().unwrap().to_owned(),
                        album["monitored"] == true,
                    )
                })
                .collect::<Vec<_>>()
        }
    };
    let studio = |body: Value| {
        let app = app.clone();
        async move {
            let reply = send(&app, "POST", "/api/v1/albumstudio", Some(body)).await;
            assert_eq!(reply.status, StatusCode::ACCEPTED, "{}", reply.body);
            assert_eq!(reply.body, json!({}));
        }
    };
    let owned = |pairs: [(&str, bool); 2]| pairs.map(|(title, on)| (title.to_owned(), on)).to_vec();

    studio(
        json!({"artist": [{"id": artist, "monitored": true}, {"id": 9999}],
                  "monitoringOptions": {"monitor": "existing"}, "monitorNewItems": "new"}),
    )
    .await;
    assert_eq!(
        monitored().await,
        owned([("First", true), ("Second", false)])
    );
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None)
        .await
        .body;
    assert_eq!(got["monitorNewItems"], "new");
    assert_eq!(got["monitored"], true);
    // The enum by number, as Lidarr's converter reads it; an unknown
    // value is a 400.
    studio(json!({"artist": [{"id": artist}], "monitorNewItems": 1})).await;
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None)
        .await
        .body;
    assert_eq!(got["monitorNewItems"], "none", "1 is None");
    let unknown = send(
        &app,
        "POST",
        "/api/v1/albumstudio",
        Some(json!({"artist": [{"id": artist}], "monitorNewItems": "sometimes"})),
    )
    .await;
    assert_eq!(
        unknown.status,
        StatusCode::BAD_REQUEST,
        "an unknown monitorNewItems: {}",
        unknown.body
    );

    studio(json!({"artist": [{"id": artist}], "monitoringOptions": {"monitor": "missing"}})).await;
    assert_eq!(
        monitored().await,
        owned([("First", false), ("Second", true)])
    );

    // `none` unmonitors the artist too; no options change the artist only.
    studio(json!({"artist": [{"id": artist, "monitored": true}],
                  "monitoringOptions": {"monitor": "none"}}))
    .await;
    assert_eq!(
        monitored().await,
        owned([("First", false), ("Second", false)])
    );
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None)
        .await
        .body;
    assert_eq!(got["monitored"], false);
    studio(json!({"artist": [{"id": artist, "monitored": true}]})).await;
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None)
        .await
        .body;
    assert_eq!(got["monitored"], true);
    assert_eq!(
        monitored().await,
        owned([("First", false), ("Second", false)])
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn release_titles_are_parsed_as_lidarrs(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    // A format the title matches, scored 25 by the artist's profile.
    let format = send(
        &app,
        "POST",
        "/api/v1/customformat",
        Some(json!({"name": "Lossless", "includeCustomFormatWhenRenaming": false,
                    "specifications": [{"name": "flac", "implementation": "ReleaseTitleSpecification",
                                        "negate": false, "required": true,
                                        "fields": [{"name": "value", "value": "FLAC"}]}]})),
    )
    .await;
    assert_eq!(format.status, StatusCode::CREATED, "{}", format.body);
    let mut profile = send(
        &app,
        "GET",
        &format!("/api/v1/qualityprofile/{quality}"),
        None,
    )
    .await
    .body;
    for item in profile["formatItems"].as_array_mut().unwrap() {
        if item["format"] == format.body["id"] {
            item["score"] = json!(25);
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/qualityprofile/{quality}"),
        Some(profile),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let parsed = send(
        &app,
        "GET",
        "/api/v1/parse?title=Made%20Up%20Band%20-%20Second%20(2005)%20%5BFLAC%5D",
        None,
    )
    .await;
    spec.check("get", "/api/v1/parse", parsed.status, &parsed.body);
    assert_eq!(parsed.body["title"], "Made Up Band - Second (2005) [FLAC]");
    let info = &parsed.body["parsedAlbumInfo"];
    assert_eq!(info["artistName"], "Made Up Band");
    assert_eq!(info["albumTitle"], "Second");
    assert_eq!(info["releaseDate"], "2005");
    assert_eq!(info["quality"]["quality"]["name"], "FLAC");
    assert_eq!(parsed.body["artist"]["id"], artist);
    let albums: Vec<&str> = parsed.body["albums"]
        .as_array()
        .unwrap()
        .iter()
        .map(|album| album["title"].as_str().unwrap())
        .collect();
    assert_eq!(albums, ["Second"]);
    assert_eq!(
        parsed.body["customFormats"],
        json!([{"id": format.body["id"], "name": "Lossless"}])
    );
    assert_eq!(parsed.body["customFormatScore"], 25);

    // An artist not in the library: the parse and formats, nothing mapped.
    let other = send(
        &app,
        "GET",
        "/api/v1/parse?title=Someone%20Else%20-%20Album%20(2001)%20%5BFLAC%5D",
        None,
    )
    .await;
    spec.check("get", "/api/v1/parse", other.status, &other.body);
    assert!(other.body.get("artist").is_none());
    assert_eq!(other.body["albums"], json!([]));
    assert_eq!(other.body["parsedAlbumInfo"]["artistName"], "Someone Else");
    assert_eq!(other.body["customFormatScore"], 0);
    assert_eq!(other.body["customFormats"][0]["name"], "Lossless");

    let unparsed = send(&app, "GET", "/api/v1/parse?title=nothing", None).await;
    assert_eq!(unparsed.body, json!({"id": 0, "title": "nothing"}));
    let blank = send(&app, "GET", "/api/v1/parse?title=%20", None).await;
    assert_eq!(blank.status, StatusCode::OK);
    assert_eq!(blank.body, Value::Null);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_lists_sync_as_lidarrs(pool: PgPool) {
    const SERIES: &str = "99999999-8888-7777-6666-555555555555";
    const KEPT: &str = "aaaaaaaa-0000-0000-0000-000000000001";
    const LISTED: &str = "aaaaaaaa-0000-0000-0000-000000000002";
    const EXCLUDED: &str = "aaaaaaaa-0000-0000-0000-000000000003";
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    // The artist's albums by MusicBrainz ids, as the series names them.
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 2, "release-groups": [
            {"id": KEPT, "title": "First", "primary-type": "Album", "first-release-date": "2001"},
            {"id": LISTED, "title": "Second", "primary-type": "Album", "first-release-date": "2005"}
        ]}),
    );
    for (group, release) in [(KEPT, "b1"), (LISTED, "b3")] {
        fake.serve(
            &format!("/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group={group}"),
            json!({"release-count": 1, "releases": [{"id": release, "title": "Release",
                   "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                       {"id": format!("{release}-t1"), "number": "1", "title": "One", "position": 1,
                        "length": 1000, "recording": {"id": format!("{release}-r1")}}
                   ]}]}]}),
        );
    }
    fake.serve(
        &format!("/series/{SERIES}?inc=release-group-rels"),
        json!({"id": SERIES, "relations": [
            {"type": "part of", "release_group": {"id": LISTED, "title": "Second"}},
            {"type": "part of", "release_group": {"id": EXCLUDED, "title": "Third"}}
        ]}),
    );
    for (group, title) in [(LISTED, "Second"), (EXCLUDED, "Third")] {
        fake.serve(
            &format!("/release-group/{group}?inc=artist-credits"),
            json!({"id": group, "title": title, "primary-type": "Album",
                   "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
        );
    }
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    denkeeper_server::commands::register_import_list_sync(
        &mut registry,
        pool.clone(),
        None,
        Some(client.clone()),
    );
    let app = app_with(pool.clone(), Some(client));
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let excluded = send(
        &app,
        "POST",
        "/api/v1/importlistexclusion",
        Some(json!({"foreignId": EXCLUDED, "artistName": "Made Up Band - Third"})),
    )
    .await;
    assert_eq!(excluded.status, StatusCode::CREATED);
    let list = json!({
        "name": "Best Of", "implementation": "MusicBrainzSeries",
        "configContract": "MusicBrainzSeriesSettings",
        "fields": [{"name": "seriesId", "value": SERIES}],
        "enableAutomaticAdd": true, "shouldMonitor": "specificAlbum", "shouldSearch": false,
        "rootFolderPath": root, "monitorNewItems": "none",
        "qualityProfileId": quality, "metadataProfileId": metadata, "tags": [],
    });
    let tested = send(&app, "POST", "/api/v1/importlist/test", Some(list.clone())).await;
    assert_eq!(tested.status, StatusCode::NO_CONTENT, "{}", tested.body);
    let made = send(&app, "POST", "/api/v1/importlist", Some(list.clone())).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let id = made.body["id"].as_i64().unwrap();
    // Lidarr's `ImportListUpdatedHandler`: the new list syncs now.
    let queued: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'ImportListSync' ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(queued, [json!({"musicDefinitionId": id})]);

    let sync = |body: Value| {
        let registry = &registry;
        async move {
            registry
                .get("ImportListSync")
                .unwrap()
                .start(command("ImportListSync", body))
                .await
                .unwrap()
                .unwrap()
        }
    };
    assert_eq!(
        sync(json!({"musicDefinitionId": id})).await,
        "Import List Sync Completed. Items found: 2, Artists added: 1, Albums added: 1"
    );
    let artists = send(&app, "GET", "/api/v1/artist", None).await.body;
    let artist = &artists[0];
    assert_eq!(artist["foreignArtistId"], ARTIST);
    assert_eq!(artist["monitored"], true);
    assert_eq!(artist["monitorNewItems"], "none");
    assert_eq!(artist["path"], format!("{root}/Made Up Band"));
    let artist_id = artist["id"].as_i64().unwrap();
    // The new artist's refresh monitors the listed album only.
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist_id], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    let monitored = |albums: &Value| -> Vec<(String, bool)> {
        albums
            .as_array()
            .unwrap()
            .iter()
            .map(|album| {
                (
                    album["foreignAlbumId"].as_str().unwrap().to_owned(),
                    album["monitored"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    let albums = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist_id}"),
        None,
    )
    .await;
    assert_eq!(
        monitored(&albums.body),
        [(KEPT.to_owned(), false), (LISTED.to_owned(), true)]
    );

    // An album in the library: the entire artist monitored, a search.
    let mut changed = send(&app, "GET", &format!("/api/v1/importlist/{id}"), None)
        .await
        .body;
    changed["shouldMonitor"] = json!("entireArtist");
    changed["shouldMonitorExisting"] = json!(true);
    changed["shouldSearch"] = json!(true);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/importlist/{id}"),
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(
        sync(json!({"musicDefinitionId": id})).await,
        "Import List Sync Completed. Items found: 2, Artists added: 0, Albums added: 0"
    );
    let albums = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist_id}"),
        None,
    )
    .await;
    assert_eq!(
        monitored(&albums.body),
        [(KEPT.to_owned(), true), (LISTED.to_owned(), true)]
    );
    let searches: Vec<Value> = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'MissingAlbumSearch' ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(searches, [json!({"artistId": artist_id})]);

    // A single the metadata profile leaves out, listed for the library's
    // artist: added by hand, to be searched as the list searches, the
    // artist refreshed (Lidarr's `BulkRefreshArtistCommand`).
    const SINGLE: &str = "aaaaaaaa-0000-0000-0000-000000000004";
    fake.serve(
        &format!("/series/{SERIES}?inc=release-group-rels"),
        json!({"id": SERIES, "relations": [
            {"type": "part of", "release_group": {"id": LISTED, "title": "Second"}},
            {"type": "part of", "release_group": {"id": EXCLUDED, "title": "Third"}},
            {"type": "part of", "release_group": {"id": SINGLE, "title": "A Single"}}
        ]}),
    );
    fake.serve(
        &format!("/release-group/{SINGLE}?inc=artist-credits"),
        json!({"id": SINGLE, "title": "A Single", "primary-type": "Single",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    fake.serve(
        &format!("/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group={SINGLE}"),
        json!({"release-count": 1, "releases": [{"id": "b4", "title": "Release",
               "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                   {"id": "b4-t1", "number": "1", "title": "One", "position": 1,
                    "length": 1000, "recording": {"id": "b4-r1"}}]}]}]}),
    );
    sqlx::query("DELETE FROM commands")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        sync(json!({"musicDefinitionId": id})).await,
        "Import List Sync Completed. Items found: 3, Artists added: 0, Albums added: 1"
    );
    let single: (String, bool, bool, bool) = sqlx::query_as(
        "SELECT add_type, monitored, any_release_ok, search_on_add FROM albums
         WHERE foreign_album_id = $1",
    )
    .bind(SINGLE)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(single, ("manual".to_owned(), true, true, true));
    let refreshes: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RefreshArtist'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        refreshes,
        [json!({"artistIds": [artist_id], "isNewArtist": true})]
    );

    // Every library at once: without TMDB only the music lists sync.
    assert_eq!(
        sync(json!({})).await,
        "Import List Sync Completed. Items found: 0, Artists added: 0, Albums added: 0",
        "the list isn't due again yet"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_import_lists_are_lidarrs(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let schema = send(&app, "GET", "/api/v1/importlist/schema", None).await;
    spec.check(
        "get",
        "/api/v1/importlist/schema",
        schema.status,
        &schema.body,
    );
    let kinds: Vec<(&str, &str, i64)> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| {
            (
                kind["implementation"].as_str().unwrap(),
                kind["listType"].as_str().unwrap(),
                kind["listOrder"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("CustomImport", "advanced", 4),
            ("HeadphonesImport", "other", 3),
            ("LastFmTag", "lastFm", 2),
            ("LastFmUser", "lastFm", 2),
            ("LidarrImport", "program", 0),
            ("MusicBrainzSeries", "other", 3),
        ]
    );
    let user = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|kind| kind["implementation"] == "LastFmUser")
        .unwrap()
        .clone();
    assert_eq!(user["minRefreshInterval"], "12:00:00");
    assert_eq!(user["enableAutomaticAdd"], false, "the key is missing");
    assert_eq!(
        user["infoLink"],
        "https://wiki.servarr.com/lidarr/supported#lastfmuser"
    );

    // A list over a fake custom list.
    let fake = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = axum::Router::new().route(
            "/artists",
            axum::routing::get(|| async { axum::Json(json!([{"MusicBrainzId": ARTIST}])) }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://127.0.0.1:{port}/artists")
    };
    let body = |root: &str, quality: Value, metadata: Value| {
        json!({
            "name": "Friends", "implementation": "CustomImport", "configContract": "CustomSettings",
            "fields": [{"name": "baseUrl", "value": fake}],
            "enableAutomaticAdd": true, "shouldMonitor": "entireArtist", "shouldSearch": true,
            "rootFolderPath": root, "monitorNewItems": "new",
            "qualityProfileId": quality, "metadataProfileId": metadata, "tags": [],
        })
    };
    let refused = send(
        &app,
        "POST",
        "/api/v1/importlist",
        Some(body("/nowhere", json!(0), json!(99))),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        messages(&refused.body),
        [
            "Root folder '/nowhere' does not exist",
            "'Quality Profile Id' must be greater than '0'.",
            "Metadata profile does not exist",
        ]
    );
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let tested = send(
        &app,
        "POST",
        "/api/v1/importlist/test",
        Some(body(&root, quality.clone(), metadata.clone())),
    )
    .await;
    assert_eq!(tested.status, StatusCode::NO_CONTENT, "{}", tested.body);
    let made = send(
        &app,
        "POST",
        "/api/v1/importlist",
        Some(body(&root, quality.clone(), metadata.clone())),
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let id = made.body["id"].as_i64().unwrap();
    let got = send(&app, "GET", &format!("/api/v1/importlist/{id}"), None).await;
    spec.check("get", "/api/v1/importlist/{id}", got.status, &got.body);
    for (key, value) in [
        ("shouldMonitor", json!("entireArtist")),
        ("monitorNewItems", json!("new")),
        ("shouldSearch", json!(true)),
        ("shouldMonitorExisting", json!(false)),
        ("qualityProfileId", quality.clone()),
        ("metadataProfileId", metadata.clone()),
        ("listType", json!("advanced")),
        ("minRefreshInterval", json!("06:00:00")),
    ] {
        assert_eq!(got.body[key], value, "{key}");
    }
    let mut changed = got.body.clone();
    changed["shouldMonitor"] = json!("SPECIFICALBUM");
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/importlist/{id}"),
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(saved.body["shouldMonitor"], "specificAlbum");
    let bulk = send(
        &app,
        "PUT",
        "/api/v1/importlist/bulk",
        Some(json!({"ids": [id], "enableAutomaticAdd": false})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::ACCEPTED, "{}", bulk.body);
    assert_eq!(bulk.body[0]["enableAutomaticAdd"], false);
    let tag = send(&app, "POST", "/api/v1/tag", Some(json!({"label": "lists"})))
        .await
        .body["id"]
        .clone();
    let tagged = send(
        &app,
        "PUT",
        "/api/v1/importlist/bulk",
        Some(json!({"ids": [id], "tags": [tag], "applyTags": "add"})),
    )
    .await;
    assert_eq!(tagged.body[0]["tags"], json!([tag]));
    let detail = send(&app, "GET", &format!("/api/v1/tag/detail/{tag}"), None).await;
    assert_eq!(detail.body["importListIds"], json!([id]));
    let all = send(&app, "GET", "/api/v1/importlist", None).await;
    spec.check("get", "/api/v1/importlist", all.status, &all.body);
    assert_eq!(all.body.as_array().unwrap().len(), 1);
    let shows = send(&app, "GET", "/api/v5/importlist", None).await;
    assert_eq!(shows.body, json!([]), "the shows' lists are their own");
    let gone = send(&app, "DELETE", &format!("/api/v1/importlist/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::OK);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_auto_tagging_has_lidarrs_rules(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let schema = send(&app, "GET", "/api/v1/autotagging/schema", None).await;
    // Lidarr's spec documents no body here.
    assert_eq!(schema.status, StatusCode::OK);
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "GenreSpecification",
            "MetadataProfileSpecification",
            "MonitoredSpecification",
            "QualityProfileSpecification",
            "RootFolderSpecification",
            "StatusSpecification",
            "TagSpecification",
        ]
    );
    let tag = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["implementation"] == "TagSpecification")
        .unwrap();
    assert_eq!(tag["fields"][0]["type"], "artistTag");

    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let tag_id = |label: &'static str| {
        let app = app.clone();
        async move {
            send(&app, "POST", "/api/v1/tag", Some(json!({"label": label})))
                .await
                .body["id"]
                .as_i64()
                .unwrap()
        }
    };
    let rock = tag_id("rock").await;
    let profiled = tag_id("profiled").await;
    let rule = |name: &str, implementation: &str, fields: Value, tag: i64| {
        json!({"name": name, "removeTagsAutomatically": true, "tags": [tag],
               "specifications": [{"name": "c", "implementation": implementation,
                                   "negate": false, "required": false,
                                   "fields": fields}]})
    };
    for refused in [
        rule(
            "Net",
            "NetworkSpecification",
            json!([{"name": "value", "value": ["HBO"]}]),
            rock,
        ),
        rule(
            "Zero",
            "MetadataProfileSpecification",
            json!([{"name": "value", "value": 0}]),
            rock,
        ),
    ] {
        let answer = send(&app, "POST", "/api/v1/autotagging", Some(refused)).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.body);
    }
    let created = send(
        &app,
        "POST",
        "/api/v1/autotagging",
        Some(rule(
            "Rock",
            "GenreSpecification",
            json!([{"name": "value", "value": ["Rock"]}]),
            rock,
        )),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let rock_rule = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/autotagging/{rock_rule}").as_str())
    );
    let by_profile = send(
        &app,
        "POST",
        "/api/v1/autotagging",
        Some(rule(
            "Profiled",
            "MetadataProfileSpecification",
            json!([{"name": "value", "value": metadata}]),
            profiled,
        )),
    )
    .await;
    assert_eq!(
        by_profile.status,
        StatusCode::CREATED,
        "{}",
        by_profile.body
    );
    let listed = send(&app, "GET", "/api/v1/autotagging", None).await;
    spec.check("get", "/api/v1/autotagging", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 2);
    assert_eq!(
        send(&app, "GET", "/api/v5/autotagging", None).await.body,
        json!([])
    );
    let got = send(
        &app,
        "GET",
        &format!("/api/v1/autotagging/{rock_rule}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/autotagging/{id}", got.status, &got.body);
    assert_eq!(
        send(
            &app,
            "GET",
            &format!("/api/v5/autotagging/{rock_rule}"),
            None
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    // The artist's refresh gives it the rules' tags (genre rock).
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let tagged = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    assert_eq!(tagged.body["tags"], json!([rock, profiled]));

    // A rule that no longer matches takes its tag off.
    let mut changed = got.body.clone();
    changed["specifications"][0]["fields"][0]["value"] = json!(["jazz"]);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/autotagging/{rock_rule}"),
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let tagged = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    assert_eq!(tagged.body["tags"], json!([profiled]));
    let gone = send(
        &app,
        "DELETE",
        &format!("/api/v1/autotagging/{rock_rule}"),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::OK);
    assert_eq!(
        send(&app, "GET", "/api/v1/autotagging", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_exclusions_are_lidarrs(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));

    // The API's rules.
    let bad = send(
        &app,
        "POST",
        "/api/v1/importlistexclusion",
        Some(json!({"foreignId": "not-a-guid", "artistName": ""})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        messages(&bad.body),
        [
            "String is not a valid Guid",
            "'Artist Name' must not be empty."
        ]
    );
    let other = "99999999-8888-7777-6666-555555555555";
    let made = send(
        &app,
        "POST",
        "/api/v1/importlistexclusion",
        Some(json!({"foreignId": other, "artistName": "Someone"})),
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let id = made.body["id"].as_i64().unwrap();
    assert_eq!(
        made.location.as_deref(),
        Some(format!("/api/v1/importlistexclusion/{id}").as_str())
    );
    let again = send(
        &app,
        "POST",
        "/api/v1/importlistexclusion",
        Some(json!({"foreignId": other, "artistName": "Someone"})),
    )
    .await;
    assert_eq!(
        messages(&again.body),
        ["This exclusion has already been added."]
    );
    let renamed = send(
        &app,
        "PUT",
        &format!("/api/v1/importlistexclusion/{id}"),
        Some(json!({"id": id, "foreignId": other, "artistName": "Someone Else"})),
    )
    .await;
    assert_eq!(renamed.status, StatusCode::ACCEPTED, "{}", renamed.body);
    let one = send(
        &app,
        "GET",
        &format!("/api/v1/importlistexclusion/{id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/importlistexclusion/{id}",
        one.status,
        &one.body,
    );
    assert_eq!(
        one.body,
        json!({"id": id, "foreignId": other, "artistName": "Someone Else"})
    );
    let gone = send(
        &app,
        "DELETE",
        &format!("/api/v1/importlistexclusion/{id}"),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::OK);

    // An album deleted with an exclusion stays away on refreshes.
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    let refresh = || {
        registry
            .get("RefreshArtist")
            .unwrap()
            .start(command("RefreshArtist", json!({"artistIds": [artist]})))
    };
    refresh().await.unwrap();
    let titles = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|album| album["title"].as_str().unwrap().to_owned())
            .collect()
    };
    let albums = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist}"),
        None,
    )
    .await;
    let before = titles(&albums.body);
    assert!(before.contains(&"Second".to_owned()), "{before:?}");
    let second = albums
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|album| album["title"] == "Second")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/album/{second}?addImportListExclusion=true"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    refresh().await.unwrap();
    let after = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist}"),
        None,
    )
    .await;
    assert!(
        !titles(&after.body).contains(&"Second".to_owned()),
        "excluded"
    );
    assert_eq!(titles(&after.body).len(), before.len() - 1);

    // An artist deleted with one.
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v1/artist/{artist}?addImportListExclusion=true"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK);
    let all = send(&app, "GET", "/api/v1/importlistexclusion", None).await;
    spec.check("get", "/api/v1/importlistexclusion", all.status, &all.body);
    let pairs: Vec<(String, String)> = all
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|exclusion| {
            (
                exclusion["foreignId"].as_str().unwrap().to_owned(),
                exclusion["artistName"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        [
            ("a3".to_owned(), "Made Up Band - Second".to_owned()),
            (ARTIST.to_owned(), "Made Up Band".to_owned()),
        ]
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_health_is_lidarrs(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let music = tempfile::tempdir().unwrap();
    let root = music.path().join("Music");
    std::fs::create_dir(&root).unwrap();
    let root = root.to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let healthy = send(&app, "GET", "/api/v1/health", None).await;
    spec.check("get", "/api/v1/health", healthy.status, &healthy.body);
    let sources = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|issue| issue["source"].as_str().unwrap().to_owned())
            .collect()
    };
    assert!(!sources(&healthy.body).contains(&"RootFolderCheck".to_owned()));
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    let refresh = |registry: &Registry| {
        registry
            .get("RefreshArtist")
            .unwrap()
            .start(command("RefreshArtist", json!({"artistIds": [artist]})))
    };
    refresh(&registry).await.unwrap();

    // MusicBrainz no longer has the artist: marked deleted, kept.
    let gone = FakeMusicBrainz::start().await;
    let mut later = Registry::new();
    denkeeper_server::music_artists::register(
        &mut later,
        pool.clone(),
        Some(Arc::new(
            MusicBrainzClient::with_base_url(gone.base_url.clone(), Duration::ZERO).unwrap(),
        )),
        None,
    );
    refresh(&later).await.unwrap();
    let kept = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    spec.check("get", "/api/v1/artist/{id}", kept.status, &kept.body);
    assert_eq!(kept.body["status"], "deleted");
    assert_eq!(kept.body["statistics"]["albumCount"], 2, "albums kept");

    // The root folder gone too.
    std::fs::remove_dir_all(&root).unwrap();
    let health = send(&app, "GET", "/api/v1/health", None).await;
    spec.check("get", "/api/v1/health", health.status, &health.body);
    let issue = |source: &str| {
        health
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|issue| issue["source"] == source)
            .cloned()
            .unwrap_or_else(|| panic!("no {source}: {}", health.body))
    };
    assert_eq!(
        issue("RemovedArtistCheck"),
        json!({"id": 0, "source": "RemovedArtistCheck", "type": "error",
               "message": format!("Artist Made Up Band (mbid {ARTIST}) was removed from MusicBrainz"),
               "wikiUrl": "https://wiki.servarr.com/lidarr/system#artist-removed-from-musicbrainz"})
    );
    assert_eq!(
        issue("RootFolderCheck")["message"],
        format!("Missing root folder: {root}")
    );
    let shows = send(&app, "GET", "/api/v5/health", None).await;
    assert!(
        !sources(&shows.body).contains(&"RemovedArtistCheck".to_owned()),
        "the shows' report is the shows'"
    );

    // Found again: MusicBrainz's status back.
    refresh(&registry).await.unwrap();
    let back = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    assert_ne!(back.body["status"], "deleted");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_music_calendar_is_lidarrs(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    // "First" out today, "Second" tomorrow and not monitored.
    let today = chrono::Utc::now().date_naive();
    let tomorrow = today + chrono::TimeDelta::days(1);
    sqlx::query("UPDATE albums SET release_date = $1 WHERE title = 'First'")
        .bind(today)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE albums SET release_date = $1, monitored = false WHERE title = 'Second'")
        .bind(tomorrow)
        .execute(&pool)
        .await
        .unwrap();

    let titles = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|album| album["title"].as_str().unwrap().to_owned())
            .collect()
    };
    let calendar = send(&app, "GET", "/api/v1/calendar", None).await;
    spec.check("get", "/api/v1/calendar", calendar.status, &calendar.body);
    assert_eq!(titles(&calendar.body), ["First"]);
    assert!(calendar.body[0].get("artist").is_none());
    let all = send(
        &app,
        "GET",
        "/api/v1/calendar?unmonitored=true&includeArtist=true",
        None,
    )
    .await;
    spec.check("get", "/api/v1/calendar", all.status, &all.body);
    assert_eq!(titles(&all.body), ["First", "Second"]);
    assert_eq!(all.body[1]["artist"]["artistName"], "Made Up Band");
    let later = send(
        &app,
        "GET",
        &format!("/api/v1/calendar?unmonitored=true&start={tomorrow}T00:00:00Z&end={tomorrow}"),
        None,
    )
    .await;
    assert_eq!(titles(&later.body), ["Second"]);
    // Past midnight, the day's albums are behind the start, as Lidarr's.
    let past = send(
        &app,
        "GET",
        &format!("/api/v1/calendar?start={today}T00:00:01Z"),
        None,
    )
    .await;
    assert_eq!(titles(&past.body), Vec::<String>::new());
    let tag = send(
        &app,
        "POST",
        "/api/v1/tag",
        Some(json!({"label": "elsewhere"})),
    )
    .await;
    let tagged = send(
        &app,
        "GET",
        &format!("/api/v1/calendar?tags={}", tag.body["id"]),
        None,
    )
    .await;
    assert_eq!(titles(&tagged.body), Vec::<String>::new());

    let id = calendar.body[0]["id"].as_i64().unwrap();
    let one = send(&app, "GET", &format!("/api/v1/calendar/{id}"), None).await;
    spec.check("get", "/api/v1/calendar/{id}", one.status, &one.body);
    assert_eq!(one.body["artist"]["artistName"], "Made Up Band");

    let response = app
        .clone()
        .oneshot(
            Request::get("/feed/v1/calendar/Lidarr.ics?unmonitored=true")
                .header("X-Api-Key", KEY)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let feed = String::from_utf8(bytes.to_vec()).unwrap();
    // D182: days past chrono's dates are refused, not a panic.
    let far = app
        .clone()
        .oneshot(
            Request::get("/feed/v1/calendar/Lidarr.ics?pastDays=999999999")
                .header("X-Api-Key", KEY)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(far.status(), StatusCode::BAD_REQUEST);
    assert!(
        feed.starts_with("BEGIN:VCALENDAR\r\nPRODID:-//lidarr.audio//Lidarr//EN\r\n"),
        "{feed}"
    );
    assert!(
        feed.contains("X-WR-CALNAME:Lidarr Music Schedule\r\n"),
        "{feed}"
    );
    assert!(
        feed.contains(&format!("UID:Lidarr_album_{id}\r\n")),
        "{feed}"
    );
    assert!(feed.contains("SUMMARY:Made Up Band - Second\r\n"), "{feed}");
    assert!(
        feed.contains(&format!(
            "DTSTART;VALUE=DATE:{}\r\n",
            today.format("%Y%m%d")
        )),
        "{feed}"
    );
    assert!(!feed.contains("STATUS:"), "{feed}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn lidarrs_system_routes_read_the_shared_state(pool: PgPool) {
    let spec = Spec::load();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    denkeeper_db::client_settings::save_general_settings(
        &pool,
        &json!({"backupFolder": root, "backupInterval": 7, "backupRetention": 28}),
    )
    .await
    .unwrap();
    std::fs::create_dir_all(format!("{root}/manual")).unwrap();
    let manual = "sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip";
    std::fs::write(format!("{root}/manual/{manual}"), b"zip!").unwrap();
    let app = app(pool.clone());
    sqlx::query(
        "INSERT INTO logs.events (time, level, logger, message)
         VALUES (now(), 'warn', 'denkeeper_server::search', 'indexer slow')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let log = send(&app, "GET", "/api/v1/log?page=1&pageSize=5", None).await;
    spec.check("get", "/api/v1/log", log.status, &log.body);
    assert_eq!(log.body["records"][0]["message"], "indexer slow");
    let files = send(&app, "GET", "/api/v1/log/file", None).await;
    spec.check("get", "/api/v1/log/file", files.status, &files.body);
    let backups = send(&app, "GET", "/api/v1/system/backup", None).await;
    spec.check(
        "get",
        "/api/v1/system/backup",
        backups.status,
        &backups.body,
    );
    assert_eq!(backups.body[0]["name"], manual);
    let id = backups.body[0]["id"].as_i64().unwrap();
    let deleted = send(&app, "DELETE", &format!("/api/v1/system/backup/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "Lidarr's 200");
    assert!(!std::path::Path::new(&format!("{root}/manual/{manual}")).exists());

    denkeeper_db::commands::ensure_scheduled_task(&pool, "RssSync", 15)
        .await
        .unwrap();
    let tasks = send(&app, "GET", "/api/v1/system/task", None).await;
    spec.check("get", "/api/v1/system/task", tasks.status, &tasks.body);
    assert_eq!(tasks.body[0]["lastExecution"], "0001-01-01T00:00:00Z");
    let first = tasks.body[0]["id"].as_i64().unwrap();
    let task = send(&app, "GET", &format!("/api/v1/system/task/{first}"), None).await;
    spec.check("get", "/api/v1/system/task/{id}", task.status, &task.body);
    let restart = send(&app, "POST", "/api/v1/system/restart", None).await;
    // Lidarr's spec documents no body; its controller sends this.
    assert_eq!(restart.status, StatusCode::OK);
    assert_eq!(restart.body, json!({"restarting": true}));

    // The file system; media files are audio files.
    let music = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(music.path().join("Album")).unwrap();
    std::fs::write(music.path().join("Album/01 One.flac"), b"flac").unwrap();
    std::fs::write(music.path().join("Album/clip.mkv"), b"mkv").unwrap();
    let path = music.path().to_str().unwrap();
    let listed = send(
        &app,
        "GET",
        &format!("/api/v1/filesystem?path={path}/"),
        None,
    )
    .await;
    // Lidarr's spec documents no body; its controller sends the listing.
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.body["directories"][0]["name"], "Album");
    let media = send(
        &app,
        "GET",
        &format!("/api/v1/filesystem/mediafiles?path={path}"),
        None,
    )
    .await;
    assert_eq!(media.status, StatusCode::OK);
    assert_eq!(
        media.body,
        json!([{"path": format!("{path}/Album/01 One.flac"), "name": "01 One.flac"}])
    );
    let kind = send(
        &app,
        "GET",
        &format!("/api/v1/filesystem/type?path={path}"),
        None,
    )
    .await;
    assert_eq!(kind.body["type"], "folder");
    let space = send(&app, "GET", "/api/v1/diskspace", None).await;
    spec.check("get", "/api/v1/diskspace", space.status, &space.body);

    // Custom filters are the shared ones, located under v1.
    let made = send(
        &app,
        "POST",
        "/api/v1/customfilter",
        Some(json!({"type": "artistIndex", "label": "Loud", "filters": []})),
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let id = made.body["id"].as_i64().unwrap();
    assert_eq!(
        made.location.as_deref(),
        Some(format!("/api/v1/customfilter/{id}").as_str())
    );
    let listed = send(&app, "GET", "/api/v1/customfilter", None).await;
    spec.check("get", "/api/v1/customfilter", listed.status, &listed.body);
    let gone = send(&app, "DELETE", &format!("/api/v1/customfilter/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::OK);

    // Lidarr's own short list of languages, by name.
    let languages = send(&app, "GET", "/api/v1/language", None).await;
    spec.check("get", "/api/v1/language", languages.status, &languages.body);
    let names: Vec<&str> = languages
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|language| language["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 34);
    assert_eq!(&names[..3], ["Any", "Arabic", "Bulgarian"]);
    let one = send(&app, "GET", "/api/v1/language/30", None).await;
    spec.check("get", "/api/v1/language/{id}", one.status, &one.body);
    assert_eq!(one.body["name"], "Portuguese (Brazil)");
    assert_eq!(
        send(&app, "GET", "/api/v1/language/99", None).await.status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_settings_are_lidarrs(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    for section in ["host", "mediamanagement", "metadataprovider", "ui"] {
        let path = format!("/api/v1/config/{section}");
        let config = send(&app, "GET", &path, None).await;
        spec.check("get", &path, config.status, &config.body);
        let by_id = send(&app, "GET", &format!("{path}/1"), None).await;
        spec.check("get", &format!("{path}/{{id}}"), by_id.status, &by_id.body);
        assert_eq!(by_id.body, config.body, "{section}");
        let saved = send(&app, "PUT", &format!("{path}/1"), Some(config.body.clone())).await;
        assert_eq!(
            saved.status,
            StatusCode::ACCEPTED,
            "{section}: {}",
            saved.body
        );
        spec.check("put", &format!("{path}/{{id}}"), saved.status, &saved.body);
        assert_eq!(saved.body, config.body, "{section}");
    }

    // Lidarr's defaults; Sonarr's own fields left out.
    let media = send(&app, "GET", "/api/v1/config/mediamanagement", None)
        .await
        .body;
    assert_eq!(media["fileDate"], "none");
    assert_eq!(media["watchLibraryForChanges"], true);
    assert_eq!(media["allowFingerprinting"], "newFiles");
    assert!(media.get("episodeTitleRequired").is_none());
    let metadata = send(&app, "GET", "/api/v1/config/metadataprovider", None)
        .await
        .body;
    assert_eq!(
        metadata,
        json!({"id": 1, "metadataSource": "", "writeAudioTags": "no",
               "scrubAudioTags": false, "embedCoverArt": true})
    );

    // Lidarr's own fields are kept apart, the shared ones shared.
    let mut changed = media.clone();
    changed["fileDate"] = json!("albumReleaseDate");
    changed["createEmptyArtistFolders"] = json!(true);
    changed["recycleBinCleanupDays"] = json!(9);
    let saved = send(
        &app,
        "PUT",
        "/api/v1/config/mediamanagement/1",
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(saved.body["fileDate"], "albumReleaseDate");
    let shows = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    assert_eq!(shows["fileDate"], "none");
    assert_eq!(shows["recycleBinCleanupDays"], 9);
    let placing = denkeeper_server::media_settings::music_placing(&pool)
        .await
        .unwrap();
    assert_eq!(placing.file_date, "localAirDate");
    let music = denkeeper_server::media_settings::music_media_management(&pool)
        .await
        .unwrap();
    assert!(music.create_empty_artist_folders);
    let bad = send(
        &app,
        "PUT",
        "/api/v1/config/mediamanagement/1",
        Some(json!({"fileDate": "localAirDate"})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);

    // The shared rules hold, and Lidarr's own on the metadata source.
    let mut ui = send(&app, "GET", "/api/v1/config/ui", None).await.body;
    ui["expandSingleByDefault"] = json!(true);
    let saved = send(&app, "PUT", "/api/v1/config/ui/1", Some(ui)).await;
    assert_eq!(saved.body["expandSingleByDefault"], true);
    assert!(saved.body.get("timeZone").is_none());
    let bad = send(
        &app,
        "PUT",
        "/api/v1/config/metadataprovider/1",
        Some(json!({"metadataSource": "not a url", "writeAudioTags": "no"})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        bad.body[0]["propertyName"], "MetadataSource",
        "{}",
        bad.body
    );
    let saved = send(
        &app,
        "PUT",
        "/api/v1/config/metadataprovider/1",
        Some(
            json!({"metadataSource": "https://musicbrainz.example/", "writeAudioTags": "newFiles"}),
        ),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(saved.body["writeAudioTags"], "newFiles");
    assert_eq!(saved.body["embedCoverArt"], true);
    let host = send(&app, "GET", "/api/v1/config/host", None).await.body;
    assert!(host.get("trustedNetworks").is_none());
    assert_eq!(host["trustCgnatIpAddresses"], false);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_naming_is_lidarrs(pool: PgPool) {
    use chrono::Datelike;
    let spec = Spec::load();
    let app = app(pool);
    let year = chrono::Local::now().year();

    let config = send(&app, "GET", "/api/v1/config/naming", None).await;
    spec.check("get", "/api/v1/config/naming", config.status, &config.body);
    assert_eq!(
        config.body,
        json!({"id": 1, "renameTracks": false, "replaceIllegalCharacters": true,
               "colonReplacementFormat": 4,
               "standardTrackFormat": "{Album Title} ({Release Year})/{Artist Name} - {Album Title} - {track:00} - {Track Title}",
               "multiDiscTrackFormat": "{Album Title} ({Release Year})/{Medium Format} {medium:00}/{Artist Name} - {Album Title} - {track:00} - {Track Title}",
               "artistFolderFormat": "{Artist Name}",
               "includeArtistName": false, "includeAlbumTitle": false,
               "includeQuality": false, "replaceSpaces": false})
    );
    let by_id = send(&app, "GET", "/api/v1/config/naming/1", None).await;
    spec.check(
        "get",
        "/api/v1/config/naming/{id}",
        by_id.status,
        &by_id.body,
    );
    assert_eq!(by_id.body, config.body);

    // The saved settings' examples: renaming is off, so the file keeps its
    // scene name.
    // Lidarr's spec gives the examples no body (its action returns
    // `object`); Lidarr sends one.
    let examples = send(&app, "GET", "/api/v1/config/naming/examples", None).await;
    assert_eq!(examples.status, StatusCode::OK);
    assert_eq!(
        examples.body,
        json!({"singleTrackExample": "Artist.Name.Album.Name.TrackNum.Track.Title.MP3256",
               "multiDiscTrackExample": "Artist.Name.Album.Name.TrackNum.Track.Title.MP3256",
               "artistFolderExample": "The Artist Name"})
    );
    let asked = send(
        &app,
        "GET",
        "/api/v1/config/naming/examples?id=1&renameTracks=true&replaceIllegalCharacters=true\
         &colonReplacementFormat=1\
         &standardTrackFormat=%7BArtist.CleanName%7D.%7Btrack:00%7D.%7BTrack.Title%7D\
         &multiDiscTrackFormat=%7BMedium%20Name%7D%2F%7Bmedium%7D-%7Btrack%7D%20%7BTrack%20Title%7D\
         &artistFolderFormat=%7BArtist%20NameThe%7D",
        None,
    )
    .await;
    assert_eq!(
        asked.body,
        json!({"singleTrackExample": "The.Artist.Name.03.Track.Title.(1)",
               "multiDiscTrackExample": "First Years/1-3 Track Title (1)",
               "artistFolderExample": "Artist Name, The"})
    );

    let mut wanted = config.body.clone();
    wanted["renameTracks"] = json!(true);
    wanted["colonReplacementFormat"] = json!(3);
    wanted["standardTrackFormat"] = json!("{Artist Name} - {track:00} - {Track Title}");
    let saved = send(&app, "PUT", "/api/v1/config/naming/1", Some(wanted.clone())).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/config/naming/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body, wanted);
    let again = send(&app, "GET", "/api/v1/config/naming", None).await;
    assert_eq!(again.body, wanted);
    let examples = send(&app, "GET", "/api/v1/config/naming/examples", None).await;
    assert_eq!(
        examples.body["singleTrackExample"],
        "The Artist Name - 03 - Track Title (1)"
    );
    assert_eq!(
        examples.body["multiDiscTrackExample"],
        format!(
            "The Album Title ({year})/CD 01/The Artist Name - The Album Title - 03 - Track Title (1)"
        )
    );

    // Lidarr's rules: each property's chain, every one that fails.
    let refused = send(
        &app,
        "PUT",
        "/api/v1/config/naming/1",
        Some(json!({"renameTracks": true, "colonReplacementFormat": 4,
                    "standardTrackFormat": "{Track Title}",
                    "multiDiscTrackFormat": "",
                    "artistFolderFormat": "{Album Title}"})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let codes: Vec<(&str, &str)> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| {
            (
                failure["propertyName"].as_str().unwrap(),
                failure["errorMessage"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        codes,
        [
            (
                "StandardTrackFormat",
                "Must contain Track Title and Track numbers OR Original Title"
            ),
            (
                "MultiDiscTrackFormat",
                "'Multi Disc Track Format' must not be empty."
            ),
            (
                "MultiDiscTrackFormat",
                "Must contain Track Title and Track numbers OR Original Title"
            ),
            ("ArtistFolderFormat", "Must contain Artist name"),
        ]
    );
    let colon = send(
        &app,
        "PUT",
        "/api/v1/config/naming/1",
        Some(json!({"colonReplacementFormat": 9})),
    )
    .await;
    assert_eq!(colon.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        send(&app, "GET", "/api/v1/config/naming", None).await.body,
        wanted,
        "nothing saved"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn approved_music_files_are_imported_as_lidarrs(pool: PgPool) {
    use denkeeper_profiles::upgradable::ProperDownloadTypes;
    use denkeeper_server::import::transfer::Mode;
    use denkeeper_server::music_import::music_import_approved::{
        ImportOptions, ImportedDownload, MusicImportResultType, import_approved_tracks,
    };
    use denkeeper_server::music_import::music_import_decision::{
        DownloadSource, MusicImportRequest, MusicImportSettings, music_import_decisions,
    };
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let hook = music_hook(&app).await;
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    let artist_path = added.body["path"].as_str().unwrap().to_owned();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["renameTracks"] = json!(true);
    send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;

    let download = tempfile::tempdir().unwrap();
    let folder = download.path().join("Made Up Band - First");
    std::fs::create_dir_all(&folder).unwrap();
    let paths: Vec<std::path::PathBuf> = ["One", "Two"]
        .iter()
        .zip(1..)
        .map(|(title, number)| {
            let path = folder.join(format!("0{number} {title}.flac"));
            tagged_flac(&path, "Made Up Band", "First", title, number);
            path
        })
        .collect();
    let settings = MusicImportSettings {
        propers: ProperDownloadTypes::PreferAndUpgrade,
        minimum_free_space: None,
        working_folders: Vec::new(),
        fingerprinting: None,
    };
    let request = MusicImportRequest {
        download: Some(DownloadSource {
            title: "Made Up Band - First (2001) [FLAC]".to_owned(),
            download_id: "hash".to_owned(),
        }),
        new_download: true,
        ..MusicImportRequest::default()
    };
    let options = ImportOptions {
        replace_existing: false,
        download: Some(ImportedDownload {
            download_id: "hash",
            client_name: Some("Transmission"),
            client_type: Some("Transmission"),
            output_path: Some(&folder),
        }),
        mode: Mode::Copy,
        folder: None,
        cut_tracks: &[],
        always_rename: false,
    };
    let decide = || music_import_decisions(&pool, paths.clone(), &request, &settings, 2026);
    let results = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    let types: Vec<MusicImportResultType> =
        results.iter().map(|result| result.result_type()).collect();
    assert_eq!(
        types,
        [
            MusicImportResultType::Imported,
            MusicImportResultType::Imported
        ]
    );
    let album_folder = std::path::Path::new(&artist_path).join("First (2001)");
    for (title, number) in [("One", 1), ("Two", 2)] {
        assert!(
            album_folder
                .join(format!("Made Up Band - First - 0{number} - {title}.flac"))
                .is_file(),
            "{title} named by the default format"
        );
    }
    assert!(paths.iter().all(|path| path.is_file()), "copied, not moved");

    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    let files = files.body.as_array().unwrap().clone();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["quality"]["quality"]["name"], "FLAC");
    let first_ids: Vec<i64> = files
        .iter()
        .map(|file| file["id"].as_i64().unwrap())
        .collect();
    let history = send(&app, "GET", "/api/v1/history?page=1&pageSize=20", None).await;
    let events: Vec<(&str, &str)> = history.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| {
            (
                record["eventType"].as_str().unwrap(),
                record["downloadId"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        events,
        [("trackFileImported", "hash"), ("trackFileImported", "hash")]
    );
    let imported = &history.body["records"][0]["data"];
    assert_eq!(imported["downloadClient"], "Transmission");
    assert!(
        imported["droppedPath"]
            .as_str()
            .unwrap()
            .contains("Made Up Band - First/"),
        "the downloaded file's path"
    );

    // The same files again replace the ones imported: their records go
    // with an upgrade's history, the names stay.
    let again = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    assert!(
        again
            .iter()
            .all(|result| result.result_type() == MusicImportResultType::Imported)
    );
    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    let ids: Vec<i64> = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().all(|id| !first_ids.contains(id)), "new records");
    assert!(
        album_folder
            .join("Made Up Band - First - 01 - One.flac")
            .is_file()
    );
    let deleted: Vec<String> = sqlx::query_scalar(
        "SELECT data->>'reason' FROM music_history WHERE event_type = 'trackFileDeleted'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(deleted, ["Upgrade", "Upgrade"]);

    // A file already in its place is recorded as it is, without history.
    let placed = album_folder.join("Made Up Band - First - 01 - One.flac");
    let in_place = music_import_decisions(
        &pool,
        vec![placed.clone()],
        &MusicImportRequest::default(),
        &settings,
        2026,
    )
    .await
    .unwrap();
    let kept = import_approved_tracks(
        &pool,
        in_place,
        &ImportOptions {
            download: None,
            ..options
        },
    )
    .await
    .unwrap();
    assert_eq!(
        kept[0].result_type(),
        MusicImportResultType::Imported,
        "{:?}",
        kept[0].errors
    );
    let paths_now: Vec<String> = sqlx::query_scalar("SELECT path FROM track_files ORDER BY path")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(paths_now.len(), 2);
    assert!(paths_now.contains(&placed.to_string_lossy().into_owned()));
    let history_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM music_history")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(history_rows, 6, "four imports and two upgrades");

    // Under "write audio tags" for new files, a new download's file is
    // tagged from the library once placed (Lidarr's `WriteTags`).
    let saved = send(
        &app,
        "PUT",
        "/api/v1/config/metadataprovider/1",
        Some(json!({"metadataSource": "", "writeAudioTags": "newFiles",
                    "scrubAudioTags": false, "embedCoverArt": true})),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let tagged = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    assert!(
        tagged
            .iter()
            .all(|result| result.result_type() == MusicImportResultType::Imported)
    );
    let (album_mbid, release_mbid, size): (String, String, i64) = sqlx::query_as(
        "SELECT al.foreign_album_id, r.foreign_release_id, tf.size
         FROM track_files tf JOIN tracks t ON t.track_file_id = tf.id
         JOIN album_releases r ON r.id = t.album_release_id JOIN albums al ON al.id = r.album_id
         WHERE tf.path = $1",
    )
    .bind(placed.to_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    let read = denkeeper_server::music_import::audio_tag::read_audio_tag(&placed);
    assert_eq!(
        read.musicbrainz_release_group_id.as_deref(),
        Some(album_mbid.as_str())
    );
    assert_eq!(
        read.musicbrainz_release_id.as_deref(),
        Some(release_mbid.as_str())
    );
    assert_eq!(read.musicbrainz_release_artist_id.as_deref(), Some(ARTIST));
    assert_eq!(read.album_artists, ["Made Up Band"]);
    assert_eq!(read.track, 1);
    assert_eq!(
        u64::try_from(size).unwrap(),
        std::fs::metadata(&placed).unwrap().len(),
        "the new size kept"
    );
    let retagged: Vec<String> = sqlx::query_scalar(
        "SELECT data->>'tagsScrubbed' FROM music_history WHERE event_type = 'trackFileRetagged'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(retagged, ["False", "False"]);

    // Under "sync", a refresh rewrites files whose tags differ.
    let mut drifted = read.clone();
    drifted.title = Some("Wrong".to_owned());
    denkeeper_server::music_import::audio_tag_write::write_audio_tag(&placed, &drifted, None)
        .unwrap();
    send(
        &app,
        "PUT",
        "/api/v1/config/metadataprovider/1",
        Some(json!({"metadataSource": "", "writeAudioTags": "sync",
                    "scrubAudioTags": false, "embedCoverArt": true})),
    )
    .await;
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let read = denkeeper_server::music_import::audio_tag::read_audio_tag(&placed);
    assert_eq!(read.title.as_deref(), Some("One"));
    let retagged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM music_history WHERE event_type = 'trackFileRetagged'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(retagged, 3, "only the drifted file rewritten");

    // `/api/v1/retag` previews what a retag changes, whatever the
    // setting; `RetagFiles` and `RetagArtist` write it.
    send(
        &app,
        "PUT",
        "/api/v1/config/metadataprovider/1",
        Some(json!({"metadataSource": "", "writeAudioTags": "no",
                    "scrubAudioTags": false, "embedCoverArt": true})),
    )
    .await;
    drifted.title = Some("Wrong".to_owned());
    denkeeper_server::music_import::audio_tag_write::write_audio_tag(&placed, &drifted, None)
        .unwrap();
    let spec = Spec::load();
    let previews = send(
        &app,
        "GET",
        &format!("/api/v1/retag?artistId={artist}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/retag", previews.status, &previews.body);
    let file_id: i32 = sqlx::query_scalar("SELECT id FROM track_files WHERE path = $1")
        .bind(placed.to_str().unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        previews.body,
        json!([{"id": 0, "artistId": artist, "albumId": previews.body[0]["albumId"],
                "trackNumbers": [1], "trackFileId": file_id,
                "path": placed.to_str().unwrap(),
                "changes": [{"field": "Title", "oldValue": "Wrong", "newValue": "One"}]}])
    );
    let album_id = previews.body[0]["albumId"].as_i64().unwrap();
    let by_album = send(
        &app,
        "GET",
        &format!("/api/v1/retag?artistId={artist}&albumId={album_id}"),
        None,
    )
    .await;
    assert_eq!(by_album.body, previews.body);
    let retag = |name: &str, body: Value| {
        let pool = pool.clone();
        let command = command(name, body);
        let name = name.to_owned();
        async move {
            use denkeeper_server::music_import::track_retag::{retag_artists, retag_files};
            if name == "RetagFiles" {
                retag_files(&pool, &command).await.unwrap()
            } else {
                retag_artists(&pool, &command).await.unwrap()
            }
        }
    };
    let message = retag(
        "RetagFiles",
        json!({"artistId": artist, "files": [file_id]}),
    )
    .await;
    assert_eq!(
        message.as_deref(),
        Some("Selected track files re-tagged for Made Up Band")
    );
    let read = denkeeper_server::music_import::audio_tag::read_audio_tag(&placed);
    assert_eq!(read.title.as_deref(), Some("One"));
    let none = send(
        &app,
        "GET",
        &format!("/api/v1/retag?artistId={artist}"),
        None,
    )
    .await;
    assert_eq!(none.body, json!([]));
    denkeeper_server::music_import::audio_tag_write::write_audio_tag(&placed, &drifted, None)
        .unwrap();
    let message = retag("RetagArtist", json!({"artistIds": [artist]})).await;
    assert_eq!(
        message.as_deref(),
        Some("All track files re-tagged for Made Up Band")
    );
    let read = denkeeper_server::music_import::audio_tag::read_audio_tag(&placed);
    assert_eq!(read.title.as_deref(), Some("One"));

    // The music's Webhook heard each retag with its file.
    let bodies = delivered(&pool, &hook).await;
    let retag = bodies
        .iter()
        .find(|body| body["eventType"] == "Retag")
        .unwrap_or_else(|| panic!("{bodies:?}"));
    assert_eq!(retag["artist"]["id"], artist);
    assert!(retag["trackFile"]["path"].is_string(), "{retag}");

    // D181: a file this import doesn't replace keeps its name, as
    // Lidarr's `DestinationAlreadyExistsException`: here Two's file once
    // its record is gone (a file not scanned yet).
    let two = album_folder.join("Made Up Band - First - 02 - Two.flac");
    sqlx::query("DELETE FROM track_files WHERE path = $1")
        .bind(two.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    std::fs::write(&two, b"not this import's").unwrap();
    let results = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    let refused: Vec<&Vec<String>> = results
        .iter()
        .filter(|result| result.result_type() != MusicImportResultType::Imported)
        .map(|result| &result.errors)
        .collect();
    assert_eq!(refused.len(), 1, "One is an upgrade, Two is refused");
    assert!(
        refused[0]
            .iter()
            .any(|error| error.starts_with("A file already exists at")),
        "{refused:?}"
    );
    assert_eq!(std::fs::read(&two).unwrap(), b"not this import's");
}

/// Lidarr's script import (D96): the media management settings' script
/// runs for each track file with Lidarr's environment, and its exit code
/// says what it did: 3 leaves the file to Denkeeper, 0 means it placed
/// the file itself, anything else fails the import with Lidarr's
/// message.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_music_import_script_places_the_file_by_its_exit_code(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    use denkeeper_profiles::upgradable::ProperDownloadTypes;
    use denkeeper_server::import::transfer::Mode;
    use denkeeper_server::music_import::music_import_approved::{
        ImportOptions, ImportedDownload, MusicImportResultType, import_approved_tracks,
    };
    use denkeeper_server::music_import::music_import_decision::{
        DownloadSource, MusicImportRequest, MusicImportSettings, music_import_decisions,
    };
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    let artist_path = added.body["path"].as_str().unwrap().to_owned();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["renameTracks"] = json!(true);
    send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;

    // The script fails while `fail` exists; else it leaves One to
    // Denkeeper and puts Two in place itself, a byte longer.
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("import.sh");
    let fail = scripts.path().join("fail");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n[ -e '{fail}' ] && exit 1\n\
             env | grep ^Lidarr_ | sort > \"{seen}/$(basename \"$1\").env\"\n\
             case \"$1\" in *One*) exit 3;; esac\n\
             mkdir -p \"$(dirname \"$2\")\" && cat \"$1\" > \"$2\" && printf x >> \"$2\" || exit 1\n\
             exit 0\n",
            fail = fail.display(),
            seen = scripts.path().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Saved through Lidarr's resource, which has the shared fields.
    let spec = Spec::load();
    let mut media = send(&app, "GET", "/api/v1/config/mediamanagement", None)
        .await
        .body;
    assert_eq!(media["useScriptImport"], false, "off by default: {media}");
    media["useScriptImport"] = json!(true);
    media["scriptImportPath"] = json!(script.to_string_lossy());
    let saved = send(&app, "PUT", "/api/v1/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/config/mediamanagement/{id}",
        saved.status,
        &saved.body,
    );
    let again = send(&app, "GET", "/api/v1/config/mediamanagement", None).await;
    assert_eq!(again.body["useScriptImport"], true, "{}", again.body);
    assert_eq!(
        again.body["scriptImportPath"],
        script.to_string_lossy().as_ref(),
        "{}",
        again.body
    );
    sqlx::query(
        r#"UPDATE general_config SET settings = '{"applicationUrl": "https://music.example"}'"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let download = tempfile::tempdir().unwrap();
    let folder = download.path().join("Made Up Band - First");
    std::fs::create_dir_all(&folder).unwrap();
    let paths: Vec<std::path::PathBuf> = ["One", "Two"]
        .iter()
        .zip(1..)
        .map(|(title, number)| {
            let path = folder.join(format!("0{number} {title}.flac"));
            tagged_flac(&path, "Made Up Band", "First", title, number);
            path
        })
        .collect();
    let settings = MusicImportSettings {
        propers: ProperDownloadTypes::PreferAndUpgrade,
        minimum_free_space: None,
        working_folders: Vec::new(),
        fingerprinting: None,
    };
    let request = MusicImportRequest {
        download: Some(DownloadSource {
            title: "Made Up Band - First (2001) [FLAC]".to_owned(),
            download_id: "hash".to_owned(),
        }),
        new_download: true,
        ..MusicImportRequest::default()
    };
    let options = ImportOptions {
        replace_existing: false,
        download: Some(ImportedDownload {
            download_id: "hash",
            client_name: Some("Transmission"),
            client_type: Some("Transmission"),
            output_path: Some(&folder),
        }),
        mode: Mode::Copy,
        folder: None,
        cut_tracks: &[],
        always_rename: false,
    };
    let decide = || music_import_decisions(&pool, paths.clone(), &request, &settings, 2026);
    let results = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    assert_eq!(results.len(), 2, "both tried");
    for result in &results {
        assert_eq!(
            result.result_type(),
            MusicImportResultType::Imported,
            "{:?}",
            result.errors
        );
    }
    let album_folder = std::path::Path::new(&artist_path).join("First (2001)");
    let named = |number: u32, title: &str| {
        album_folder.join(format!("Made Up Band - First - 0{number} - {title}.flac"))
    };
    let size = |path: &std::path::Path| std::fs::metadata(path).unwrap().len();
    assert_eq!(
        size(&named(1, "One")),
        size(&paths[0]),
        "One placed by Denkeeper (exit code 3)"
    );
    assert_eq!(
        size(&named(2, "Two")),
        size(&paths[1]) + 1,
        "Two placed by the script (exit code 0)"
    );
    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    let recorded: Vec<&str> = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect();
    assert!(
        recorded.contains(&named(2, "Two").to_str().unwrap()),
        "the script's file recorded: {recorded:?}"
    );
    assert_eq!(recorded.len(), 2, "{recorded:?}");

    let seen = std::fs::read_to_string(scripts.path().join("02 Two.flac.env")).unwrap();
    for line in [
        format!("Lidarr_SourcePath={}", paths[1].display()),
        format!("Lidarr_DestinationPath={}", named(2, "Two").display()),
        format!("Lidarr_Artist_Id={artist}"),
        format!("Lidarr_Artist_Path={artist_path}"),
        format!("Lidarr_Artist_MBId={ARTIST}"),
        "Lidarr_InstanceName=Denkeeper".to_owned(),
        "Lidarr_ApplicationUrl=https://music.example".to_owned(),
        "Lidarr_TransferMode=Copy".to_owned(),
        "Lidarr_Artist_Name=Made Up Band".to_owned(),
        "Lidarr_Album_Title=First".to_owned(),
        "Lidarr_Album_MBId=a1".to_owned(),
        "Lidarr_TrackFile_TrackCount=1".to_owned(),
        "Lidarr_TrackFile_TrackNumbers=2".to_owned(),
        "Lidarr_TrackFile_TrackTitles=Two".to_owned(),
        "Lidarr_TrackFile_Quality=FLAC".to_owned(),
        "Lidarr_Download_Client=Transmission".to_owned(),
        "Lidarr_Download_Client_Type=Transmission".to_owned(),
        "Lidarr_Download_Id=hash".to_owned(),
    ] {
        assert!(seen.lines().any(|seen| seen == line), "{line} in {seen}");
    }
    assert!(
        scripts.path().join("01 One.flac.env").is_file(),
        "the script ran for One too"
    );

    // A script that fails: the import fails with Lidarr's message, the
    // files stay as they are.
    std::fs::write(&fail, b"").unwrap();
    let failed = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    for result in &failed {
        assert_eq!(
            result.result_type(),
            MusicImportResultType::Skipped,
            "{:?}",
            result.errors
        );
        assert_eq!(
            result.errors,
            ["Moving with script failed! Exit code 1"],
            "Lidarr's message"
        );
    }
    assert_eq!(failed.len(), 2, "both tried");
    assert_eq!(
        size(&named(2, "Two")),
        size(&paths[1]) + 1,
        "left as it was"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn finished_music_downloads_are_imported_as_lidarrs(pool: PgPool) {
    use denkeeper_server::music_import::music_import_download::process_music_imports;
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let hook = music_hook(&app).await;
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    let artist_path = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["renameTracks"] = json!(true);
    send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Music,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Music drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: false,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    // A download in the watch folder with its files, tracked by the poll,
    // then finished.
    let finish = |title: &'static str, files: &'static [(&'static str, &'static str, u32)]| {
        let pool = pool.clone();
        let folder = watch_folder.path().join(title);
        async move {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("info.txt"), b"notes").unwrap();
            for (album, title, number) in files {
                let path = folder.join(format!("0{number} {title}.flac"));
                tagged_flac(&path, "Made Up Band", album, title, *number);
            }
            denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
                .await
                .unwrap();
            let tracked_id: i32 = sqlx::query_scalar(
                "UPDATE tracked_downloads SET state = 'importPending' WHERE title = $1
                 RETURNING id",
            )
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap();
            (tracked_id, folder)
        }
    };
    let outcome = |tracked_id: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, String, Value)>(
                "SELECT state, status, status_messages FROM tracked_downloads WHERE id = $1",
            )
            .bind(tracked_id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let events = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, Option<i32>)>(
                "SELECT event_type::text, track_id FROM music_history ORDER BY id",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };

    // The whole album: imported, its files moved under their names.
    let (whole, folder) = finish(
        "Made Up Band - First (2001) [FLAC]",
        &[("First", "One", 1), ("First", "Two", 2)],
    )
    .await;
    assert_eq!(process_music_imports(&pool, client_id).await.unwrap(), 1);
    assert_eq!(outcome(whole).await.0, "imported");
    let album_folder = artist_path.join("First (2001)");
    for (title, number) in [("One", 1), ("Two", 2)] {
        assert!(
            album_folder
                .join(format!("Made Up Band - First - 0{number} - {title}.flac"))
                .is_file(),
            "{title} in the library"
        );
        assert!(
            !folder.join(format!("0{number} {title}.flac")).exists(),
            "a usenet download's file is moved"
        );
    }
    let kinds: Vec<String> = events().await.into_iter().map(|(kind, _)| kind).collect();
    assert_eq!(
        kinds,
        ["trackFileImported", "trackFileImported", "downloadImported"]
    );
    let settled: Vec<(String, String)> = sqlx::query_as(
        "SELECT relative_path, state FROM download_files WHERE tracked_download_id = $1
         ORDER BY relative_path",
    )
    .bind(whole)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        settled,
        [
            ("01 One.flac".to_owned(), "imported".to_owned()),
            ("02 Two.flac".to_owned(), "imported".to_owned())
        ]
    );
    // Each keeps the track file it became, for the cleanup (D181).
    let kept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM download_files f JOIN track_files t ON t.id = f.track_file_id
         WHERE f.tracked_download_id = $1",
    )
    .bind(whole)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept, 2);

    // Half an album: the file is rejected, the download failed with the
    // albums' history saying so; the queue shows Lidarr's state.
    let (half, _) = finish(
        "Made Up Band - Second (2005) [FLAC]",
        &[("Second", "One", 1)],
    )
    .await;
    assert_eq!(process_music_imports(&pool, client_id).await.unwrap(), 0);
    let (state, status, messages) = outcome(half).await;
    assert_eq!(
        (state.as_str(), status.as_str()),
        ("importFailed", "warning")
    );
    assert_eq!(
        messages[0]["title"],
        "One or more tracks expected in this release were not imported or missing from the release"
    );
    assert_eq!(messages[1]["title"], "01 One.flac");
    assert_eq!(messages[1]["messages"], json!(["Has missing tracks"]));
    let incomplete: Vec<(String, String)> = sqlx::query_as(
        "SELECT source_title, data->>'statusMessages' FROM music_history
         WHERE event_type = 'albumImportIncomplete'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].0, "Made Up Band - Second (2005) [FLAC]");
    assert!(
        incomplete[0].1.contains("Has missing tracks"),
        "{}",
        incomplete[0].1
    );
    let queue = send(&app, "GET", "/api/v1/queue", None).await;
    let failed = queue.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["title"] == "Made Up Band - Second (2005) [FLAC]")
        .unwrap()
        .clone();
    assert_eq!(failed["trackedDownloadState"], "importFailed");
    Spec::load().check("get", "/api/v1/queue", queue.status, &queue.body);

    // No audio files: still pending, with Lidarr's warning.
    let (empty, folder) = finish("Made Up Band - First (2001) [MP3]", &[]).await;
    assert_eq!(process_music_imports(&pool, client_id).await.unwrap(), 0);
    let (state, status, messages) = outcome(empty).await;
    assert_eq!(
        (state.as_str(), status.as_str()),
        ("importPending", "warning")
    );
    assert_eq!(
        messages[0]["messages"],
        json!([format!(
            "No files found are eligible for import in {}",
            folder.display()
        )])
    );

    // `DownloadedAlbumsScan`: a folder of the artist's imported, the folder
    // gone once only other files are left; an unknown artist's and a
    // missing path say why.
    use denkeeper_server::music_import::downloaded_albums_scan::run_downloaded_albums_scan;
    let outside = tempfile::tempdir().unwrap();
    let scanned = outside.path().join("Made Up Band - Second (2005) [FLAC]");
    std::fs::create_dir_all(&scanned).unwrap();
    std::fs::write(scanned.join("info.txt"), b"notes").unwrap();
    // Extras named after a track come with it when the settings ask.
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["importExtraFiles"] = json!(true);
    settings["extraFileExtensions"] = json!("lrc, .srt");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    // Kodi's and WDTV's files come with imports and scans.
    for index in [0, 2] {
        let mut consumer = send(&app, "GET", "/api/v1/metadata", None).await.body[index].clone();
        consumer["enable"] = json!(true);
        let id = consumer["id"].clone();
        let saved = send(
            &app,
            "PUT",
            &format!("/api/v1/metadata/{id}"),
            Some(consumer),
        )
        .await;
        assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    }
    std::fs::write(scanned.join("01 One.lrc"), b"[00:01.00]la").unwrap();
    std::fs::write(scanned.join("02 Two.srt"), b"1").unwrap();
    for (title, number) in [("One", 1), ("Two", 2)] {
        tagged_flac(
            &scanned.join(format!("0{number} {title}.flac")),
            "Made Up Band",
            "Second",
            title,
            number,
        );
    }
    let scan = |body: Value| {
        let pool = pool.clone();
        async move { run_downloaded_albums_scan(&pool, &command("DownloadedAlbumsScan", body)).await }
    };
    let done = scan(json!({"path": scanned.display().to_string()})).await;
    assert_eq!(done.unwrap().as_deref(), Some("Imported 2 track file(s)"));
    assert!(
        artist_path
            .join("Second (2005)/Made Up Band - Second - 02 - Two.flac")
            .is_file()
    );
    assert!(!scanned.exists(), "moved, the folder deleted");
    let extras = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, String, bool)>(
                "SELECT kind, relative_path, track_file_id IS NOT NULL FROM music_extra_files
                 WHERE kind <> 'metadata' ORDER BY relative_path",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(
        extras().await,
        [
            (
                "lyric".to_owned(),
                "Second (2005)/Made Up Band - Second - 01 - One.lrc".to_owned(),
                true
            ),
            (
                "other".to_owned(),
                "Second (2005)/Made Up Band - Second - 02 - Two.srt".to_owned(),
                true
            ),
        ]
    );
    assert!(
        artist_path
            .join("Second (2005)/Made Up Band - Second - 01 - One.lrc")
            .is_file()
    );
    // The import made the album's folder: its `album.nfo`; each file's
    // WDTV `.xml`. The artist's folder was there: no `artist.nfo` yet.
    let album_nfo = std::fs::read_to_string(artist_path.join("Second (2005)/album.nfo")).unwrap();
    assert!(
        album_nfo.starts_with("<album>\n  <title>Second</title>"),
        "{album_nfo}"
    );
    let track_xml = std::fs::read_to_string(
        artist_path.join("Second (2005)/Made Up Band - Second - 01 - One.xml"),
    )
    .unwrap();
    assert!(
        track_xml.contains("<track_name>One</track_name>"),
        "{track_xml}"
    );
    assert!(!artist_path.join("artist.nfo").exists());
    // Images come from covers kept under the shared `MediaCover` folder,
    // which other tests in this binary write for the same ids: left out.
    let metadata = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, String)>(
                "SELECT metadata_type, relative_path FROM music_extra_files
                 WHERE kind = 'metadata' AND metadata_type NOT LIKE '%Image'
                 ORDER BY relative_path",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(metadata().await.len(), 3, "{:?}", metadata().await);
    let nobody = outside.path().join("Nobody Here - Nothing (2010) [FLAC]");
    std::fs::create_dir_all(&nobody).unwrap();
    tagged_flac(
        &nobody.join("01 One.flac"),
        "Nobody Here",
        "Nothing",
        "One",
        1,
    );
    let unknown = scan(json!({"Path": nobody.display().to_string(), "importMode": "Copy"})).await;
    assert_eq!(
        unknown.unwrap_err().message,
        "Failed to import: Unknown Artist"
    );
    let missing = scan(json!({"path": "/nowhere/at/all"})).await;
    assert_eq!(
        missing.unwrap_err().message,
        "Folder/File specified for import scan [/nowhere/at/all] doesn't exist"
    );
    assert_eq!(
        scan(json!({})).await.unwrap_err().message,
        "A path must be provided"
    );

    // Lidarr's Wanted lists: an album that lost a track file is missing;
    // one with a file below its artist's profile's cutoff is cutoff
    // unmet, and `CutoffUnmetAlbumSearch` searches it.
    let spec = Spec::load();
    let nothing = send(&app, "GET", "/api/v1/wanted/missing", None).await;
    assert_eq!(nothing.status, StatusCode::OK, "{}", nothing.body);
    spec.check(
        "get",
        "/api/v1/wanted/missing",
        nothing.status,
        &nothing.body,
    );
    assert_eq!(nothing.body["totalRecords"], 0, "{}", nothing.body);
    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    let lost = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|file| {
            file["path"]
                .as_str()
                .unwrap()
                .ends_with("First - 02 - Two.flac")
        })
        .unwrap()["id"]
        .clone();
    let deleted = send(&app, "DELETE", &format!("/api/v1/trackfile/{lost}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    let missing = send(
        &app,
        "GET",
        "/api/v1/wanted/missing?includeArtist=true&sortKey=albums.title&sortDirection=ascending",
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/wanted/missing",
        missing.status,
        &missing.body,
    );
    assert_eq!(missing.body["totalRecords"], 1);
    assert_eq!(missing.body["sortKey"], "albums.title");
    assert_eq!(missing.body["sortDirection"], "ascending");
    let first = &missing.body["records"][0];
    assert_eq!(first["title"], "First");
    assert_eq!(first["artist"]["artistName"], "Made Up Band");
    assert_eq!(first["statistics"]["trackFileCount"], 1);
    let by_id = send(
        &app,
        "GET",
        &format!("/api/v1/wanted/missing/{}", first["id"]),
        None,
    )
    .await;
    assert_eq!(by_id.status, StatusCode::OK);
    assert_eq!(by_id.body["title"], "First");
    let unmonitored = send(&app, "GET", "/api/v1/wanted/missing?monitored=false", None).await;
    assert!(
        unmonitored.body["records"]
            .as_array()
            .unwrap()
            .iter()
            .all(|record| record["title"] != "First"),
        "a monitored album isn't among the unmonitored"
    );

    let none_below = send(&app, "GET", "/api/v1/wanted/cutoff", None).await;
    spec.check(
        "get",
        "/api/v1/wanted/cutoff",
        none_below.status,
        &none_below.body,
    );
    assert_eq!(none_below.body["totalRecords"], 0, "{}", none_below.body);
    let lossless: i32 =
        sqlx::query_scalar("SELECT id FROM music_quality_profiles WHERE name = 'Lossless'")
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query("UPDATE artists SET quality_profile_id = $1")
        .bind(lossless)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE track_files SET quality_id = 4 WHERE path LIKE '%Second - 01 - One.flac'")
        .execute(&pool)
        .await
        .unwrap();
    let below = send(&app, "GET", "/api/v1/wanted/cutoff", None).await;
    spec.check("get", "/api/v1/wanted/cutoff", below.status, &below.body);
    assert_eq!(below.body["totalRecords"], 1, "{}", below.body);
    assert_eq!(below.body["sortKey"], "releaseDate");
    assert_eq!(below.body["sortDirection"], "descending");
    assert_eq!(below.body["records"][0]["title"], "Second");
    assert!(below.body["records"][0].get("artist").is_none());
    let search = || {
        let pool = pool.clone();
        async move {
            denkeeper_server::music_search::music_search_commands::cutoff_unmet_album_search(
                &pool,
                &command("CutoffUnmetAlbumSearch", json!({})),
            )
            .await
            .unwrap()
        }
    };
    assert_eq!(
        search().await.as_deref(),
        Some("Completed search for 0 albums. 0 reports downloaded."),
        "the album's failed download is still queued"
    );
    sqlx::query(
        "DELETE FROM tracked_downloads WHERE title = 'Made Up Band - Second (2005) [FLAC]'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        search().await.as_deref(),
        Some("Completed search for 1 albums. 0 reports downloaded.")
    );

    // Renaming: a new track format previews each file's new place (by
    // album and track, newest first), `RenameFiles` moves one file with
    // its history and `RenameArtist` the rest; the old folders go.
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["standardTrackFormat"] =
        json!("{Album Title} ({Release Year})/{track:00} {Track Title}");
    let saved = send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let previews = send(
        &app,
        "GET",
        &format!("/api/v1/rename?artistId={artist}"),
        None,
    )
    .await;
    assert_eq!(previews.status, StatusCode::OK, "{}", previews.body);
    spec.check("get", "/api/v1/rename", previews.status, &previews.body);
    let listed: Vec<(String, Value)> = previews
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|preview| {
            (
                preview["newPath"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches(artist_path.to_str().unwrap())
                    .to_owned(),
                preview["trackNumbers"].clone(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("/Second (2005)/02 Two.flac".to_owned(), json!([2])),
            ("/Second (2005)/01 One.flac".to_owned(), json!([1])),
            ("/First (2001)/01 One.flac".to_owned(), json!([1])),
        ]
    );
    let first_album = previews.body[2]["albumId"].clone();
    let one_album = send(
        &app,
        "GET",
        &format!("/api/v1/rename?artistId={artist}&albumId={first_album}"),
        None,
    )
    .await;
    assert_eq!(one_album.body.as_array().unwrap().len(), 1);
    let nobody = send(&app, "GET", "/api/v1/rename?artistId=999", None).await;
    assert_eq!(nobody.status, StatusCode::NOT_FOUND);

    let registry = denkeeper_server::commands::registry(pool.clone(), None, None);
    let one = previews.body[2]["trackFileId"].clone();
    let renamed = registry
        .get("RenameFiles")
        .unwrap()
        .start(command(
            "RenameFiles",
            json!({"artistId": artist, "files": [one]}),
        ))
        .await
        .unwrap();
    assert_eq!(
        renamed.as_deref(),
        Some("1 selected track files renamed for Made Up Band")
    );
    assert!(artist_path.join("First (2001)/01 One.flac").is_file());
    assert!(
        !artist_path
            .join("First (2001)/Made Up Band - First - 01 - One.flac")
            .exists()
    );
    let history: Vec<(String, String)> = sqlx::query_as(
        "SELECT data->>'sourcePath', data->>'path' FROM music_history
         WHERE event_type = 'trackFileRenamed'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(history.len(), 1);
    assert!(
        history[0]
            .0
            .ends_with("First (2001)/Made Up Band - First - 01 - One.flac")
    );
    assert!(history[0].1.ends_with("First (2001)/01 One.flac"));
    let all = registry
        .get("RenameArtist")
        .unwrap()
        .start(command("RenameArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    assert_eq!(
        all.as_deref(),
        Some("2 track files renamed for Made Up Band")
    );
    assert!(artist_path.join("Second (2005)/02 Two.flac").is_file());
    // The extras follow their files' new names, the metadata too.
    assert!(artist_path.join("Second (2005)/01 One.xml").is_file());
    assert!(
        !artist_path
            .join("Second (2005)/Made Up Band - Second - 01 - One.xml")
            .exists()
    );
    assert!(artist_path.join("Second (2005)/album.nfo").is_file());
    assert!(artist_path.join("Second (2005)/01 One.lrc").is_file());
    assert!(artist_path.join("Second (2005)/02 Two.srt").is_file());
    assert_eq!(
        extras()
            .await
            .into_iter()
            .map(|(_, path, _)| path)
            .collect::<Vec<_>>(),
        ["Second (2005)/01 One.lrc", "Second (2005)/02 Two.srt"]
    );
    let left = send(
        &app,
        "GET",
        &format!("/api/v1/rename?artistId={artist}"),
        None,
    )
    .await;
    assert_eq!(left.body, json!([]), "everything in its place");
    let paths: Vec<String> = sqlx::query_scalar("SELECT path FROM track_files ORDER BY path")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(
        paths
            .iter()
            .all(|path| path.ends_with(" One.flac") || path.ends_with(" Two.flac"))
    );
    assert!(
        paths.iter().all(|path| !path.contains("Made Up Band - ")),
        "{paths:?}"
    );

    // `RescanFolders`: a file put in the artist's folder is imported where
    // it is, one gone from disk forgets its record (with history), one no
    // track matches is kept unmapped and a hidden folder is left alone; a
    // second scan finds nothing new.
    tagged_flac(
        &artist_path.join("First (2001)/02 Two.flac"),
        "Made Up Band",
        "First",
        "Two",
        2,
    );
    std::fs::remove_file(artist_path.join("Second (2005)/02 Two.flac")).unwrap();
    std::fs::remove_file(artist_path.join("Second (2005)/01 One.lrc")).unwrap();
    std::fs::write(artist_path.join("Stray.mp3"), b"not really audio").unwrap();
    std::fs::create_dir_all(artist_path.join(".hidden")).unwrap();
    tagged_flac(
        &artist_path.join(".hidden/01 One.flac"),
        "Made Up Band",
        "First",
        "One",
        1,
    );
    let rescan = json!({"folders": [artist_path.display().to_string()], "artistIds": [artist]});
    let scanned = registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", rescan.clone()))
        .await
        .unwrap();
    assert_eq!(
        scanned.as_deref(),
        Some("1 track files imported, 1 unmapped, 0 updated, 1 removed")
    );
    let recorded: Vec<(String, bool)> =
        sqlx::query_as("SELECT f.path, f.album_id IS NOT NULL FROM track_files f ORDER BY f.path")
            .fetch_all(&pool)
            .await
            .unwrap();
    let recorded: Vec<(String, bool)> = recorded
        .into_iter()
        .map(|(path, mapped)| {
            (
                path.trim_start_matches(artist_path.to_str().unwrap())
                    .to_owned(),
                mapped,
            )
        })
        .collect();
    assert_eq!(
        recorded,
        [
            ("/First (2001)/01 One.flac".to_owned(), true),
            ("/First (2001)/02 Two.flac".to_owned(), true),
            ("/Second (2005)/01 One.flac".to_owned(), true),
            ("/Stray.mp3".to_owned(), false),
        ]
    );
    // D182: the album's other file, matched again with the new one,
    // keeps the media info its tags gave.
    let kept: Option<String> = sqlx::query_scalar(
        "SELECT media_info->>'audioFormat' FROM track_files WHERE path LIKE '%First (2001)/01 One.flac'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept.as_deref(), Some("Flac Audio"));
    let missing: Vec<String> = sqlx::query_scalar(
        "SELECT data->>'reason' FROM music_history WHERE event_type = 'trackFileDeleted'
         AND source_title LIKE '%Second (2005)/02 Two.flac'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(missing, ["MissingFromDisk"]);
    // The missing file's extra goes with it (no recycle bin: deleted);
    // the extra gone from disk is forgotten.
    assert!(!artist_path.join("Second (2005)/02 Two.srt").exists());
    assert!(!artist_path.join("Second (2005)/02 Two.xml").exists());
    assert_eq!(extras().await, []);
    // The scan writes what the consumers want: the artist's NFO, each
    // album's, each file's `.xml`.
    let artist_nfo = std::fs::read_to_string(artist_path.join("artist.nfo")).unwrap();
    assert!(
        artist_nfo.contains("<name>Made Up Band</name>"),
        "{artist_nfo}"
    );
    assert!(artist_path.join("First (2001)/album.nfo").is_file());
    assert!(artist_path.join("First (2001)/02 Two.xml").is_file());
    let recorded: Vec<(String, String)> = metadata().await;
    let expected = [
        ("TrackMetadata", "First (2001)/01 One.xml"),
        ("TrackMetadata", "First (2001)/02 Two.xml"),
        ("AlbumMetadata", "First (2001)/album.nfo"),
        ("TrackMetadata", "Second (2005)/01 One.xml"),
        ("AlbumMetadata", "Second (2005)/album.nfo"),
        ("ArtistMetadata", "artist.nfo"),
    ];
    assert_eq!(
        recorded,
        expected.map(|(kind, path)| (kind.to_owned(), path.to_owned()))
    );
    // An image put in by hand is recorded by the next scan as Kodi's.
    std::fs::write(artist_path.join("fanart.jpg"), b"image").unwrap();
    let again = registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", rescan))
        .await
        .unwrap();
    assert_eq!(
        again.as_deref(),
        Some("0 track files imported, 0 unmapped, 0 updated, 0 removed")
    );
    let fanart: Option<String> = sqlx::query_scalar(
        "SELECT metadata_type FROM music_extra_files WHERE relative_path = 'fanart.jpg'",
    )
    .fetch_optional(&pool)
    .await
    .unwrap();
    assert_eq!(fanart.as_deref(), Some("ArtistImage"));

    // An album whose releases all become acceptable again loses its
    // files' tracks until the scan queued for the artist's folder
    // matches them again (Lidarr's `AlbumEditedService`).
    let first_album: i32 = sqlx::query_scalar("SELECT id FROM albums WHERE title = 'First'")
        .fetch_one(&pool)
        .await
        .unwrap();
    for ok in [false, true] {
        let put = send(
            &app,
            "PUT",
            &format!("/api/v1/album/{first_album}"),
            Some(json!({"anyReleaseOk": ok})),
        )
        .await;
        assert_eq!(put.status, StatusCode::ACCEPTED, "{}", put.body);
    }
    let linked = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM tracks t
                 JOIN album_releases r ON r.id = t.album_release_id
                 WHERE r.album_id = $1 AND t.track_file_id IS NOT NULL",
            )
            .bind(first_album)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(linked().await, 0);
    let queued: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'RescanFolders' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        queued,
        json!({"folders": [artist_path.display().to_string()], "filter": "matched",
               "addNewArtists": false, "artistIds": null})
    );
    let rematched = registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", queued))
        .await
        .unwrap();
    assert_eq!(
        rematched.as_deref(),
        Some("2 track files imported, 0 unmapped, 0 updated, 0 removed")
    );
    assert_eq!(linked().await, 2);

    // Manual import: a folder's files decided with the artist its name
    // gives (the album's library files listed after them when they're
    // kept), a single file, a path or download that isn't there; the
    // user's match decided again.
    let offered = tempfile::tempdir().unwrap();
    let folder = offered.path().join("Made Up Band - Second (2005) [FLAC]");
    std::fs::create_dir_all(&folder).unwrap();
    for (title, number) in [("One", 1), ("Two", 2)] {
        tagged_flac(
            &folder.join(format!("0{number} {title}.flac")),
            "Made Up Band",
            "Second",
            title,
            number,
        );
    }
    // The path as a query value (spaces and brackets escaped).
    let query_path = |path: &std::path::Path| {
        path.display()
            .to_string()
            .replace(' ', "%20")
            .replace('[', "%5B")
            .replace(']', "%5D")
    };
    let listed = send(
        &app,
        "GET",
        &format!("/api/v1/manualimport?folder={}", query_path(&folder)),
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    spec.check("get", "/api/v1/manualimport", listed.status, &listed.body);
    let items = listed.body.as_array().unwrap();
    let second: i32 = sqlx::query_scalar("SELECT id FROM albums WHERE title = 'Second'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let summary: Vec<(String, Value, Value, usize, Value)> = items
        .iter()
        .map(|item| {
            (
                item["name"].as_str().unwrap().to_owned(),
                item["artist"]["id"].clone(),
                item["album"]["id"].clone(),
                item["tracks"].as_array().unwrap().len(),
                item["rejections"].clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "01 One".to_owned(),
                json!(artist),
                json!(second),
                1,
                json!([])
            ),
            (
                "02 Two".to_owned(),
                json!(artist),
                json!(second),
                1,
                json!([])
            ),
        ]
    );
    assert_eq!(items[1]["quality"]["quality"]["name"], "FLAC");
    assert_eq!(items[1]["audioTags"]["albumTitle"], "Second");
    assert_eq!(items[1]["replaceExistingFiles"], true);
    let kept = send(
        &app,
        "GET",
        &format!(
            "/api/v1/manualimport?folder={}&replaceExistingFiles=false",
            query_path(&folder)
        ),
        None,
    )
    .await;
    let additional: Vec<&Value> = kept
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["additionalFile"] == true)
        .collect();
    assert_eq!(additional.len(), 1, "{}", kept.body);
    assert!(
        additional[0]["path"]
            .as_str()
            .unwrap()
            .starts_with(artist_path.to_str().unwrap())
    );
    let one_file = folder.join("02 Two.flac");
    let single = send(
        &app,
        "GET",
        &format!("/api/v1/manualimport?folder={}", query_path(&one_file)),
        None,
    )
    .await;
    assert_eq!(single.body.as_array().unwrap().len(), 1);
    assert_eq!(single.body[0]["album"]["id"], json!(second));
    for nothing in [
        "/api/v1/manualimport?folder=/nowhere/at/all",
        "/api/v1/manualimport?downloadId=UNKNOWN",
    ] {
        assert_eq!(send(&app, "GET", nothing, None).await.body, json!([]));
    }
    let release = items[1]["albumReleaseId"].clone();
    let reprocessed = send(
        &app,
        "POST",
        "/api/v1/manualimport",
        Some(json!([{
            "path": one_file.display().to_string(), "artistId": artist, "albumId": second,
            "albumReleaseId": release, "quality": {"quality": {"id": 0}, "revision": {"version": 1}},
            "replaceExistingFiles": false
        }])),
    )
    .await;
    assert_eq!(
        reprocessed.status,
        StatusCode::ACCEPTED,
        "{}",
        reprocessed.body
    );
    // The album's library file is counted (and listed after): with it
    // the release is complete. Replacing it would leave one file of two
    // ("Has missing tracks", as Lidarr's).
    assert_eq!(reprocessed.body.as_array().unwrap().len(), 2);
    assert_eq!(reprocessed.body[1]["additionalFile"], true);
    assert_eq!(reprocessed.body[0]["tracks"][0]["title"], "Two");
    assert_eq!(
        reprocessed.body[0]["quality"]["quality"]["name"], "FLAC",
        "an unknown quality is the file's"
    );
    assert_eq!(reprocessed.body[0]["rejections"], json!([]));

    // `ManualImport` for music: a file matched by hand is copied in; a
    // download's files brought in by hand import the download and its
    // folder goes once only other files are left.
    let track_of = |album: &'static str, title: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (i32, i32, i32)>(
                "SELECT al.id, r.id, t.id FROM tracks t
                 JOIN album_releases r ON r.id = t.album_release_id AND r.monitored
                 JOIN albums al ON al.id = r.album_id
                 WHERE al.title = $1 AND t.title = $2",
            )
            .bind(album)
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let manual = |files: Value, mode: &'static str| {
        let registry = &registry;
        async move {
            registry
                .get("ManualImport")
                .unwrap()
                .start(command(
                    "ManualImport",
                    json!({"files": files, "importMode": mode, "replaceExistingFiles": true}),
                ))
                .await
                .unwrap()
        }
    };
    let (album, release, track) = track_of("Second", "Two").await;
    let copied = manual(
        json!([{"path": one_file.display().to_string(), "artistId": artist, "albumId": album,
                "albumReleaseId": release, "trackIds": [track],
                "quality": {"quality": {"id": 6}, "revision": {"version": 1}}}]),
        "copy",
    )
    .await;
    assert_eq!(copied.as_deref(), Some("Imported 1 track file(s)"));
    assert!(artist_path.join("Second (2005)/02 Two.flac").is_file());
    assert!(one_file.is_file(), "copied");
    let (by_hand, by_hand_folder) = finish(
        "Made Up Band - First (2001) [WEB FLAC]",
        &[("First", "One", 1), ("First", "Two", 2)],
    )
    .await;
    let download_id: String =
        sqlx::query_scalar("SELECT download_id FROM tracked_downloads WHERE id = $1")
            .bind(by_hand)
            .fetch_one(&pool)
            .await
            .unwrap();
    let mut files = Vec::new();
    for (title, number) in [("One", 1), ("Two", 2)] {
        let (album, release, track) = track_of("First", title).await;
        files.push(json!({
            "path": by_hand_folder.join(format!("0{number} {title}.flac")).display().to_string(),
            "artistId": artist, "albumId": album, "albumReleaseId": release,
            "trackIds": [track], "downloadId": download_id,
        }));
    }
    let brought = manual(Value::Array(files), "auto").await;
    assert_eq!(brought.as_deref(), Some("Imported 2 track file(s)"));
    assert_eq!(outcome(by_hand).await.0, "imported");
    assert!(!by_hand_folder.exists(), "only the notes were left");
    // The music's Webhook heard Lidarr's events: the add, each finished
    // download's albums imported, the incomplete one, the renames.
    let bodies = delivered(&pool, &hook).await;
    let mut events: Vec<&str> = bodies
        .iter()
        .map(|body| body["eventType"].as_str().unwrap())
        .collect();
    events.dedup();
    for event in ["ArtistAdd", "Download", "ImportFailure", "Rename"] {
        assert!(events.contains(&event), "{event} in {events:?}");
    }
    let import = bodies
        .iter()
        .find(|body| body["eventType"] == "Download")
        .unwrap();
    assert_eq!(import["artist"]["id"], artist);
    assert_eq!(import["album"]["title"], "First");
    assert_eq!(import["isUpgrade"], false);
    assert_eq!(import["downloadClient"], "Music drop");
    assert_eq!(import["downloadClientType"], "UsenetBlackhole");
    assert!(!import["trackFiles"].as_array().unwrap().is_empty());
    assert_eq!(
        import["tracks"].as_array().unwrap().len(),
        import["trackFiles"].as_array().unwrap().len()
    );
    let failure = bodies
        .iter()
        .find(|body| body["eventType"] == "ImportFailure")
        .unwrap();
    assert_eq!(failure.get("artist"), None, "{failure}");
    let rename = bodies
        .iter()
        .find(|body| body["eventType"] == "Rename")
        .unwrap();
    assert!(
        rename["renamedTrackFiles"][0]["previousPath"].is_string(),
        "{rename}"
    );

    // Deleting the artist removes its downloads from the client (D188):
    // the command commits with the delete, so it finds the artist gone
    // and the download no longer in use (D192).
    let (_, waiting_folder) = finish(
        "Made Up Band - Second (2005) [FLAC]",
        &[("Second", "One", 1)],
    )
    .await;
    let deleted = send(&app, "DELETE", &format!("/api/v1/artist/{artist}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    let body: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'RemoveDeletedDownloads' AND status = 'queued'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let message = denkeeper_server::downloads::cleanup::remove_deleted_downloads(
        &pool,
        &command("RemoveDeletedDownloads", body),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(message.starts_with("Removed "), "{message}");
    assert!(!waiting_folder.exists(), "{message}");
}

/// An artist's library added for the rescan tests: the fake MusicBrainz
/// artist under a new root folder, refreshed. The root's folder, the
/// artist's id and its folder.
async fn rescan_library(pool: &PgPool) -> (tempfile::TempDir, i64, std::path::PathBuf) {
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let created = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let artist = added.body["id"].as_i64().unwrap();
    let artist_path = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    (music, artist, artist_path)
}

/// Lidarr's `UpdateTrackFileService` on `ArtistScannedEvent`: with the
/// album release date as the file date, a rescan of the artist dates
/// its files by their album's release.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_rescan_dates_the_artists_files_by_release(pool: PgPool) {
    let (_music, artist, artist_path) = rescan_library(&pool).await;
    let app = app_with(pool.clone(), None);
    let track = artist_path.join("First (2001)/01 One.flac");
    std::fs::create_dir_all(track.parent().unwrap()).unwrap();
    tagged_flac(&track, "Made Up Band", "First", "One", 1);
    let registry = denkeeper_server::commands::registry(pool.clone(), None, None);
    let rescan = |body: Value| {
        let registry = &registry;
        async move {
            registry
                .get("RescanFolders")
                .unwrap()
                .start(command("RescanFolders", body))
                .await
                .unwrap()
        }
    };
    let folders = json!({"folders": [artist_path.display().to_string()]});
    rescan(folders).await;
    let recorded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM track_files WHERE path = $1 AND album_id IS NOT NULL",
    )
    .bind(track.to_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(recorded, 1, "the file is the album's");

    let mut media = send(&app, "GET", "/api/v1/config/mediamanagement", None)
        .await
        .body;
    media["fileDate"] = json!("albumReleaseDate");
    let saved = send(&app, "PUT", "/api/v1/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let released: chrono::NaiveDate =
        sqlx::query_scalar("SELECT release_date FROM albums WHERE title = 'First'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let wanted = u64::try_from(
        released
            .and_time(chrono::NaiveTime::MIN)
            .and_utc()
            .timestamp(),
    )
    .unwrap();
    let modified = || {
        std::fs::metadata(&track)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    assert_ne!(modified(), wanted, "written now, not in {released}");
    rescan(json!({"artistIds": [artist]})).await;
    assert_eq!(modified(), wanted, "dated by First's release, {released}");
}

/// `RescanFolders` naming artists and no folders (the recycle bin's
/// restore sends it) reads those artists' folders, not every root
/// folder's.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_rescan_of_artists_alone_reads_only_their_folders(pool: PgPool) {
    let (music, artist, artist_path) = rescan_library(&pool).await;
    let track = artist_path.join("First (2001)/01 One.flac");
    std::fs::create_dir_all(track.parent().unwrap()).unwrap();
    tagged_flac(&track, "Made Up Band", "First", "One", 1);
    let elsewhere = music.path().join("Elsewhere/01 One.flac");
    std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    tagged_flac(&elsewhere, "Made Up Band", "First", "One", 1);
    let registry = denkeeper_server::commands::registry(pool.clone(), None, None);
    let scanned = registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let recorded: Vec<(String, bool)> =
        sqlx::query_as("SELECT path, album_id IS NOT NULL FROM track_files ORDER BY path")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        recorded,
        [(track.display().to_string(), true)],
        "only the artist's folder was read: {scanned:?}"
    );
}

/// A track file linked from a disk that went offline: Lidarr's `GetFiles`
/// lists a broken link without reading it, so the scan keeps its record
/// rather than deleting it as missing from disk.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_rescan_keeps_a_track_file_behind_a_broken_link(pool: PgPool) {
    let (_music, _artist, artist_path) = rescan_library(&pool).await;
    let other_disk = tempfile::tempdir().unwrap();
    let target = other_disk.path().join("01 One.flac");
    tagged_flac(&target, "Made Up Band", "First", "One", 1);
    let album = artist_path.join("First (2001)");
    std::fs::create_dir_all(&album).unwrap();
    let linked = album.join("01 One.flac");
    std::os::unix::fs::symlink(&target, &linked).unwrap();
    let plain = album.join("02 Two.flac");
    tagged_flac(&plain, "Made Up Band", "First", "Two", 2);
    let registry = denkeeper_server::commands::registry(pool.clone(), None, None);
    let rescan = || async {
        registry
            .get("RescanFolders")
            .unwrap()
            .start(command(
                "RescanFolders",
                json!({"folders": [artist_path.display().to_string()]}),
            ))
            .await
            .unwrap()
    };
    let recorded = || async {
        sqlx::query_scalar::<_, String>("SELECT path FROM track_files ORDER BY path")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let scanned = rescan().await;
    let both = [linked.display().to_string(), plain.display().to_string()];
    assert_eq!(recorded().await, both, "both files recorded: {scanned:?}");

    // The other disk goes offline.
    std::fs::remove_file(&target).unwrap();
    let scanned = rescan().await;
    assert_eq!(
        scanned.as_deref(),
        Some("0 track files imported, 0 unmapped, 0 updated, 0 removed")
    );
    assert_eq!(
        recorded().await,
        both,
        "the record behind the broken link is kept"
    );
    let deleted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM music_history WHERE event_type = 'trackFileDeleted'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(deleted, 0, "no deletion in the history");
}

/// An import replacing an album's files keeps them until the new ones
/// are in (as D181's shows and movies): a download that can't be placed
/// leaves the album's files and records, with no recycle bin; one that is
/// placed replaces them, a file at a new name set aside and recycled
/// after the commit, the album's other files once all are in; a manual
/// import of the album's own file keeps it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_replacing_music_import_keeps_the_album_until_the_new_files_are_in(pool: PgPool) {
    use denkeeper_server::music_import::downloaded_albums_scan::run_downloaded_albums_scan;
    use std::path::{Path, PathBuf};
    let (_music, artist, artist_path) = rescan_library(&pool).await;
    sqlx::query("UPDATE music_naming_config SET rename_tracks = true WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let album_folder = artist_path.join("First (2001)");
    std::fs::create_dir_all(&album_folder).unwrap();
    let old: Vec<PathBuf> = ["01 One.flac", "02 Two.flac"]
        .iter()
        .map(|name| album_folder.join(name))
        .collect();
    tagged_flac(&old[0], "Made Up Band", "First", "One", 1);
    tagged_flac(&old[1], "Made Up Band", "First", "Two", 2);
    let named: Vec<PathBuf> = ["01 - One", "02 - Two"]
        .iter()
        .map(|name| album_folder.join(format!("Made Up Band - First - {name}.flac")))
        .collect();
    let registry = denkeeper_server::commands::registry(pool.clone(), None, None);
    registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let recorded = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (i32, String)>("SELECT id, path FROM track_files ORDER BY path")
                .fetch_all(&pool)
                .await
                .unwrap()
        }
    };
    let paths_of = |rows: &[(i32, String)]| -> Vec<String> {
        rows.iter().map(|(_, path)| path.clone()).collect()
    };
    let shown = |paths: &[PathBuf]| -> Vec<String> {
        paths
            .iter()
            .map(|path| path.display().to_string())
            .collect()
    };
    let before = recorded().await;
    assert_eq!(paths_of(&before), shown(&old), "the album's files");
    let download = |parent: &Path| {
        let folder = parent.join("Made Up Band - First (2001) [FLAC]");
        std::fs::create_dir_all(&folder).unwrap();
        for (title, number) in [("One", 1), ("Two", 2)] {
            let path = folder.join(format!("0{number} {title}.flac"));
            tagged_flac(&path, "Made Up Band", "First", title, number);
        }
        folder
    };
    let scan = |folder: PathBuf| {
        let pool = pool.clone();
        async move {
            let body = json!({"path": folder.display().to_string()});
            run_downloaded_albums_scan(&pool, &command("DownloadedAlbumsScan", body)).await
        }
    };

    // Files no one recorded at both new names: neither track can be
    // placed, and the album's files stay, records and all.
    for path in &named {
        std::fs::write(path, b"not ours").unwrap();
    }
    let outside = tempfile::tempdir().unwrap();
    let first = download(outside.path());
    let failed = scan(first.clone()).await.unwrap_err().message;
    assert!(failed.contains("A file already exists"), "{failed}");
    assert_eq!(recorded().await, before, "the records stay: {failed}");
    for path in &old {
        assert!(path.is_file(), "{} kept: {failed}", path.display());
    }
    for path in &named {
        assert_eq!(
            std::fs::read(path).unwrap(),
            b"not ours",
            "{} untouched",
            path.display()
        );
    }

    // Placed: each new file replaces its track's old one, recycled once
    // the new one is in.
    for path in &named {
        std::fs::remove_file(path).unwrap();
    }
    let bin = tempfile::tempdir().unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"recycleBin": bin.path().to_string_lossy()}),
    )
    .await
    .unwrap();
    let recycled = bin
        .path()
        .join(artist_path.file_name().unwrap())
        .join("First (2001)");
    let done = scan(first).await.unwrap();
    assert_eq!(
        done.as_deref(),
        Some("Imported 2 track file(s)"),
        "{done:?}"
    );
    let placed = recorded().await;
    assert_eq!(paths_of(&placed), shown(&named), "only the new files");
    for (path, name) in old.iter().zip(["01 One.flac", "02 Two.flac"]) {
        assert!(!path.exists(), "{} replaced", path.display());
        assert!(recycled.join(name).is_file(), "{name} recycled");
    }

    // Again, onto the same names, with a file of the album holding none
    // of the download's tracks: the files at the names are set aside and
    // recycled after each commit, the other file once all are in.
    let bonus = album_folder.join("bonus.flac");
    std::fs::write(&bonus, b"bonus").unwrap();
    sqlx::query(
        "INSERT INTO track_files (album_id, path, size, modified, quality_id)
         SELECT album_id, $1, 5, now(), quality_id FROM track_files LIMIT 1",
    )
    .bind(bonus.display().to_string())
    .execute(&pool)
    .await
    .unwrap();
    let again = tempfile::tempdir().unwrap();
    let done = scan(download(again.path())).await.unwrap();
    assert_eq!(
        done.as_deref(),
        Some("Imported 2 track file(s)"),
        "{done:?}"
    );
    let replaced = recorded().await;
    assert_eq!(paths_of(&replaced), shown(&named), "only the new files");
    assert!(
        replaced.iter().all(|row| !placed.contains(row)),
        "new records: {replaced:?} after {placed:?}"
    );
    for name in [
        "Made Up Band - First - 01 - One.flac",
        "Made Up Band - First - 02 - Two.flac",
        "bonus.flac",
    ] {
        assert!(recycled.join(name).is_file(), "{name} recycled");
    }
    for path in &named {
        assert!(path.is_file(), "{} placed", path.display());
    }
    assert!(!bonus.exists(), "the album's other file recycled");
    assert!(
        !album_folder.join(".replaced~").exists(),
        "nothing left set aside"
    );

    // A manual import of the album's own file, replacing the album's
    // files: the file stays and is recorded again, the album's other
    // file goes (Lidarr's "replace existing files").
    let (album, release, track) = sqlx::query_as::<_, (i32, i32, i32)>(
        "SELECT al.id, r.id, t.id FROM tracks t
         JOIN album_releases r ON r.id = t.album_release_id AND r.monitored
         JOIN albums al ON al.id = r.album_id
         WHERE al.title = 'First' AND t.title = 'One'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let files = json!([{"path": named[0].display().to_string(), "artistId": artist,
                        "albumId": album, "albumReleaseId": release, "trackIds": [track]}]);
    let imported = registry
        .get("ManualImport")
        .unwrap()
        .start(command(
            "ManualImport",
            json!({"files": files, "importMode": "auto", "replaceExistingFiles": true}),
        ))
        .await
        .unwrap();
    assert_eq!(
        imported.as_deref(),
        Some("Imported 1 track file(s)"),
        "{imported:?}"
    );
    assert!(named[0].is_file(), "the album's own file is kept");
    assert_eq!(
        paths_of(&recorded().await),
        shown(&named[..1]),
        "recorded again, the album's only file"
    );
    assert!(!named[1].exists(), "the album's other file replaced");
}

/// D181: a music import's leftover folder check (no audio left) never
/// deletes another library's folder, which holds no audio either.
/// A single-file album with its cue sheet (D191, 21e): the image cut
/// into FLAC tracks, imported as the album's, the cut files' folder gone
/// and the image left where it was.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_cue_sheet_image_is_cut_and_imported(pool: PgPool) {
    use denkeeper_server::music_import::downloaded_albums_scan::run_downloaded_albums_scan;
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
    );
    let app = app_with(pool.clone(), Some(client));
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    let artist_path = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["renameTracks"] = json!(true);
    send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;

    // Two seconds of 16-bit stereo cut into "One" and "Two", a second
    // each, as the fake's releases have them.
    let image = |folder: &std::path::Path, album: &str| {
        std::fs::create_dir_all(folder).unwrap();
        let frames: u32 = 44_100 * 2;
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + frames * 4).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(44_100u32.to_le_bytes());
        wav.extend((44_100u32 * 4).to_le_bytes());
        wav.extend(4u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend((frames * 4).to_le_bytes());
        for index in 0..frames * 2 {
            let sample = i16::try_from((index * 37) % 20_000).unwrap() - 10_000;
            wav.extend(sample.to_le_bytes());
        }
        std::fs::write(folder.join(format!("{album}.wav")), wav).unwrap();
        std::fs::write(
            folder.join(format!("{album}.cue")),
            format!(
                "PERFORMER \"Made Up Band\"\nTITLE \"{album}\"\nFILE \"{album}.wav\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 00:01:00\n"
            ),
        )
        .unwrap();
    };
    // The staging folders an import made, by their names (D192).
    let staging_left = |folder: &std::path::Path| {
        std::fs::read_dir(folder)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".denkeeper-split-")
            })
            .count()
    };
    let outside = tempfile::tempdir().unwrap();
    let scanned = outside.path().join("Made Up Band - First (2001) [FLAC]");
    image(&scanned, "First");
    // A folder of the staging name the download brings, here a link to
    // another folder holding the image's stem: never used or removed.
    let victim = tempfile::tempdir().unwrap();
    std::fs::create_dir(victim.path().join("First")).unwrap();
    std::fs::write(victim.path().join("First/keep.flac"), b"mine").unwrap();
    std::os::unix::fs::symlink(victim.path(), scanned.join(".denkeeper-split")).unwrap();
    let done = run_downloaded_albums_scan(
        &pool,
        &command(
            "DownloadedAlbumsScan",
            json!({"path": scanned.display().to_string()}),
        ),
    )
    .await;
    assert_eq!(done.unwrap().as_deref(), Some("Imported 2 track file(s)"));
    for name in [
        "Made Up Band - First - 01 - One.flac",
        "Made Up Band - First - 02 - Two.flac",
    ] {
        let path = artist_path.join("First (2001)").join(name);
        let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(bytes.starts_with(b"fLaC"), "{name}");
    }
    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await
    .body;
    assert_eq!(files.as_array().unwrap().len(), 2, "{files}");
    assert_eq!(files[0]["quality"]["quality"]["name"], "FLAC", "{files}");
    assert_eq!(staging_left(&scanned), 0, "the cut files' folder is gone");
    assert!(scanned.join("First.wav").is_file(), "the image is left");
    assert_eq!(
        std::fs::read(victim.path().join("First/keep.flac")).unwrap(),
        b"mine",
        "the download's own folder of the staging name is left alone"
    );
    assert!(
        std::fs::symlink_metadata(scanned.join(".denkeeper-split"))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    // A finished download holding an image: cut by the poll's import,
    // the image's row in `download_files` imported with a track file.
    use denkeeper_server::music_import::music_import_download::process_music_imports;
    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Music,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Music drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: false,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let title = "Made Up Band - Second (2005) [FLAC]";
    let downloaded = watch_folder.path().join(title);
    image(&downloaded, "Second");
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let tracked_id: i32 = sqlx::query_scalar(
        "UPDATE tracked_downloads SET state = 'importPending' WHERE title = $1 RETURNING id",
    )
    .bind(title)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(process_music_imports(&pool, client_id).await.unwrap(), 1);
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads WHERE id = $1")
        .bind(tracked_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "imported");
    assert!(
        artist_path
            .join("Second (2005)/Made Up Band - Second - 02 - Two.flac")
            .is_file()
    );
    let settled: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT relative_path, state, track_file_id IS NOT NULL FROM download_files
         WHERE tracked_download_id = $1",
    )
    .bind(tracked_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        settled,
        [("Second.wav".to_owned(), "imported".to_owned(), true)]
    );
    assert_eq!(
        staging_left(&downloaded),
        0,
        "the cut files' folder is gone"
    );
    assert!(downloaded.join("Second.wav").is_file(), "the image is left");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_music_import_never_deletes_another_librarys_folder(pool: PgPool) {
    use denkeeper_server::import::source_folder::{delete_if_done, delete_music_folder_if_done};
    let disk = tempfile::tempdir().unwrap();
    let movies = disk.path().join("movies");
    std::fs::create_dir_all(movies.join("A Film (2001)")).unwrap();
    std::fs::write(movies.join("A Film (2001)/a.mkv"), b"video").unwrap();
    sqlx::query("INSERT INTO root_folders (path, library) VALUES ($1, 'movies')")
        .bind(movies.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    assert!(!delete_music_folder_if_done(&pool, &movies).await.unwrap());
    assert!(
        !delete_music_folder_if_done(&pool, disk.path())
            .await
            .unwrap()
    );
    assert!(movies.join("A Film (2001)/a.mkv").is_file());

    let music = disk.path().join("music");
    std::fs::create_dir_all(music.join("Band")).unwrap();
    std::fs::write(music.join("Band/cover.jpg"), b"image").unwrap();
    let app = app(pool.clone());
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let added = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": music, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert!(!delete_if_done(&pool, &music).await.unwrap());
    assert!(music.join("Band/cover.jpg").is_file());
}

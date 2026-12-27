//! The movie API (`/api/v3`, Radarr's; D98, D101) against a real
//! PostgreSQL 19, every response checked against Radarr's vendored OpenAPI
//! spec (`crates/denkeeper-api/openapi/radarr-v3.json`).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test api_v3
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

// The fake TMDB lives with the metadata crate's tests.
#[path = "../../denkeeper-metadata/tests/support/mod.rs"]
mod support;
// The fake Newznab/Torznab lives with the indexer crate's tests.
#[path = "../../denkeeper-indexers/tests/support/mod.rs"]
mod indexer_support;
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
use denkeeper_db::movies::MovieHistoryEvent;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_server::api::ApiState;
use denkeeper_server::api::limited_key::LimitedKey;
use denkeeper_server::app_state::AppState;
use denkeeper_server::config::Config;
use denkeeper_server::lifecycle::Lifecycle;
use denkeeper_server::ping::FixedHealth;
use denkeeper_server::ui::ui_state::UiState;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use support::FakeTmdb;
use tower::ServiceExt;

const KEY: &str = "0123456789abcdef0123456789abcdef";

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
    // One route answers `/api` for the three APIs; api_v5.rs lists it.
    ("get", "/api", "/api"),
    // Upstream's update logs aren't kept here: `update` is taken as the
    // name of a log file.
    (
        "get",
        "/api/v3/log/file/update",
        "/api/v3/log/file/{filename}",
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

/// Radarr's spec, parsed once per test binary ([`SPEC`]), with each response's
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
    let document: Value = serde_json::from_str(denkeeper_api::OPENAPI_RADARR_V3).unwrap();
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
    fn check(&self, method: &str, path: &str, status: StatusCode, body: &Value) {
        let response = &self.document["paths"][path][method]["responses"][status.as_str()];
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
        let validator = self.validator(&format!("{method} {path} {}", status.as_str()), schema);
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

fn app(pool: PgPool, tmdb: Option<Arc<TmdbClient>>) -> Router {
    let mut registry = Registry::new();
    registry.register(
        "RefreshMovie",
        denkeeper_db::commands::CommandFlags::default(),
        |_| async { Ok(None) },
    );
    registry.register(
        "RefreshCollections",
        denkeeper_db::commands::CommandFlags::default(),
        |_| async { Ok(None) },
    );
    registry.register(
        "MoveMovie",
        denkeeper_db::commands::CommandFlags::default(),
        |_| async { Ok(None) },
    );
    registry.register(
        "ImportListSync",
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
                tmdb,
                musicbrainz: None,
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

fn tmdb_client(fake: &FakeTmdb) -> Arc<TmdbClient> {
    Arc::new(
        TmdbClient::with_base_url(
            Secret::new("test-key".to_owned()),
            fake.base_url.clone(),
            Duration::ZERO,
        )
        .unwrap()
        // Covers come from the fake too: no test calls TMDB.
        .with_image_base(format!("{}/t/p", fake.base_url)),
    )
}

/// A fictional movie; nothing here is real TMDB data.
const MOVIE: i64 = 910_001;

fn movie_details() -> Value {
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

#[test]
fn every_route_served_exists_in_the_spec() {
    let spec = Spec::load();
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
async fn status_says_radarr_and_the_qualities_are_radarrs(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool, None);
    let status = send(&app, "GET", "/api/v3/system/status", None).await;
    assert_eq!(status.status, StatusCode::OK);
    spec.check("get", "/api/v3/system/status", status.status, &status.body);
    assert_eq!(status.body["appName"], "Radarr");
    assert_eq!(status.body["version"], "7.1.2.0");
    let shows = send(&app, "GET", "/api/v5/system/status", None).await;
    assert_eq!(
        shows.body["appName"], "Sonarr",
        "the shows' API is untouched"
    );

    let definitions = send(&app, "GET", "/api/v3/qualitydefinition", None).await;
    spec.check(
        "get",
        "/api/v3/qualitydefinition",
        definitions.status,
        &definitions.body,
    );
    let list = definitions.body.as_array().unwrap();
    assert_eq!(list.len(), 30);
    assert_eq!(list[2]["quality"]["name"], "CAM");
    let first = list[0]["id"].as_i64().unwrap();
    let one = send(
        &app,
        "GET",
        &format!("/api/v3/qualitydefinition/{first}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/qualitydefinition/{id}",
        one.status,
        &one.body,
    );

    let profiles = send(&app, "GET", "/api/v3/qualityprofile", None).await;
    spec.check(
        "get",
        "/api/v3/qualityprofile",
        profiles.status,
        &profiles.body,
    );
    let names: Vec<&str> = profiles
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|profile| profile["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Any",
            "SD",
            "HD-720p",
            "HD-1080p",
            "Ultra-HD",
            "HD - 720p/1080p"
        ]
    );
    let hd = send(&app, "GET", "/api/v3/qualityprofile/4", None).await;
    spec.check("get", "/api/v3/qualityprofile/{id}", hd.status, &hd.body);
    assert_eq!(hd.body["cutoff"], 7);
    assert_eq!(hd.body["language"]["name"], "Original");
    assert_eq!(
        send(&app, "GET", "/api/v3/qualityprofile/99", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movies_are_looked_up_added_edited_and_deleted(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeTmdb::start().await;
    fake.serve(&format!("/movie/{MOVIE}"), movie_details());
    fake.serve(
        "/search/movie",
        json!({"results": [{"id": MOVIE, "title": "Possible Heist", "release_date": "2021-03-05"}]}),
    );
    fake.serve(
        "/find/tt9100010",
        json!({"tv_results": [], "movie_results": [{"id": MOVIE}]}),
    );
    let app = app(pool.clone(), Some(tmdb_client(&fake)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();

    // Root folders are the movies' own.
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    spec.check("post", "/api/v3/rootfolder", root.status, &root.body);
    assert_eq!(
        root.location.as_deref(),
        Some(format!("/api/v3/rootfolder/{}", root.body["id"]).as_str())
    );
    let listed = send(&app, "GET", "/api/v3/rootfolder", None).await;
    spec.check("get", "/api/v3/rootfolder", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 1);
    let shows = send(&app, "GET", "/api/v5/rootfolder", None).await;
    assert_eq!(shows.body, json!([]), "not a shows' root folder");
    let again = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);

    let found = send(
        &app,
        "GET",
        "/api/v3/movie/lookup?term=Possible%20Heist%202021",
        None,
    )
    .await;
    assert_eq!(found.status, StatusCode::OK);
    spec.check("get", "/api/v3/movie/lookup", found.status, &found.body);
    assert_eq!(found.body[0]["folder"], "Possible Heist (2021)");
    let by_imdb = send(
        &app,
        "GET",
        "/api/v3/movie/lookup/imdb?imdbId=tt9100010",
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/movie/lookup/imdb",
        by_imdb.status,
        &by_imdb.body,
    );
    assert_eq!(by_imdb.body["certification"], "PG-13");

    let tag = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "films"}))).await;
    assert_eq!(tag.status, StatusCode::CREATED);
    assert!(tag.location.unwrap().starts_with("/api/v3/tag/"));
    let tag_id = tag.body["id"].as_i64().unwrap();

    // Adding validates, then writes TMDB's details at once.
    let refused = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(json!({"tmdbId": MOVIE, "qualityProfileId": 99, "rootFolderPath": "/nowhere"})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let properties: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(properties, ["RootFolderPath", "QualityProfileId"]);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "inCinemas", "tags": [tag_id],
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    spec.check("post", "/api/v3/movie", added.status, &added.body);
    let id = added.body["id"].as_i64().unwrap();
    assert_eq!(
        added.location.as_deref(),
        Some(format!("/api/v3/movie/{id}").as_str())
    );
    assert_eq!(
        added.body["path"],
        format!("{movies_path}/Possible Heist (2021)")
    );
    assert_eq!(added.body["rootFolderPath"], movies_path);
    assert_eq!(added.body["titleSlug"], format!("possible-heist-{MOVIE}"));
    assert_eq!(added.body["status"], "released");
    assert_eq!(added.body["isAvailable"], true);
    assert_eq!(
        added.body["collection"]["title"],
        "Possible Heist Collection"
    );
    assert_eq!(added.body["alternateTitles"][0]["title"], "Der letzte Coup");
    assert_eq!(added.body["originalLanguage"]["name"], "English");
    let twice = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path})),
    )
    .await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        twice.body[0]["errorMessage"],
        "This movie has already been added"
    );

    let listed = send(&app, "GET", "/api/v3/movie", None).await;
    spec.check("get", "/api/v3/movie", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 1);
    let filtered = send(&app, "GET", &format!("/api/v3/movie?tmdbId={MOVIE}"), None).await;
    assert_eq!(filtered.body.as_array().unwrap().len(), 1);
    let one = send(&app, "GET", &format!("/api/v3/movie/{id}"), None).await;
    spec.check("get", "/api/v3/movie/{id}", one.status, &one.body);
    let in_library = send(
        &app,
        "GET",
        &format!("/api/v3/movie/lookup/tmdb?tmdbId={MOVIE}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/movie/lookup/tmdb",
        in_library.status,
        &in_library.body,
    );
    assert_eq!(
        in_library.body["id"], id,
        "the library's movie, as upstream"
    );

    let details = send(&app, "GET", &format!("/api/v3/tag/detail/{tag_id}"), None).await;
    spec.check(
        "get",
        "/api/v3/tag/detail/{id}",
        details.status,
        &details.body,
    );
    assert_eq!(details.body["movieIds"], json!([id]));
    let in_use = send(&app, "DELETE", &format!("/api/v3/tag/{tag_id}"), None).await;
    assert_eq!(in_use.status, StatusCode::CONFLICT, "a movie uses it");

    let mut edit = one.body.clone();
    edit["monitored"] = json!(false);
    edit["minimumAvailability"] = json!("released");
    edit["qualityProfileId"] = json!(5);
    edit["tags"] = json!([]);
    let edited = send(&app, "PUT", &format!("/api/v3/movie/{id}"), Some(edit)).await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check("put", "/api/v3/movie/{id}", edited.status, &edited.body);
    assert_eq!(edited.body["monitored"], false);
    assert_eq!(edited.body["qualityProfileId"], 5);
    assert_eq!(edited.body["tags"], json!([]));

    let command = send(
        &app,
        "POST",
        "/api/v3/command",
        Some(json!({"name": "RefreshMovie", "movieIds": [id]})),
    )
    .await;
    assert_eq!(command.status, StatusCode::CREATED, "{}", command.body);
    spec.check("post", "/api/v3/command", command.status, &command.body);
    assert!(command.location.unwrap().starts_with("/api/v3/command/"));

    let deleted = send(&app, "DELETE", &format!("/api/v3/movie/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(
        send(&app, "GET", &format!("/api/v3/movie/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let tag_gone = send(&app, "DELETE", &format!("/api/v3/tag/{tag_id}"), None).await;
    assert_eq!(tag_gone.status, StatusCode::OK);
    let root_id = root.body["id"].as_i64().unwrap();
    let root_gone = send(
        &app,
        "DELETE",
        &format!("/api/v3/rootfolder/{root_id}"),
        None,
    )
    .await;
    assert_eq!(root_gone.status, StatusCode::OK);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_profiles_and_definitions_are_edited(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone(), None);

    let limits = send(&app, "GET", "/api/v3/qualitydefinition/limits", None).await;
    spec.check(
        "get",
        "/api/v3/qualitydefinition/limits",
        limits.status,
        &limits.body,
    );
    assert_eq!(limits.body, json!({"min": 0, "max": 2000}));
    let definitions = send(&app, "GET", "/api/v3/qualitydefinition", None)
        .await
        .body;
    let mut cam = definitions[2].clone();
    let cam_id = cam["id"].as_i64().unwrap();
    cam["title"] = json!("Camcorder");
    cam["maxSize"] = json!(50.0);
    cam["preferredSize"] = json!(40.0);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/qualitydefinition/{cam_id}"),
        Some(cam.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/qualitydefinition/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["title"], "Camcorder");
    assert_eq!(saved.body["quality"]["name"], "CAM", "the quality stays");
    cam["minSize"] = json!(60.0);
    let refused = send(
        &app,
        "PUT",
        &format!("/api/v3/qualitydefinition/{cam_id}"),
        Some(cam),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "MinSize");
    let mut all = definitions.as_array().unwrap().clone();
    all[0]["title"] = json!("Mystery");
    let bulk = send(
        &app,
        "PUT",
        "/api/v3/qualitydefinition/update",
        Some(json!(all)),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check(
        "put",
        "/api/v3/qualitydefinition/update",
        bulk.status,
        &bulk.body,
    );
    assert_eq!(bulk.body[0]["title"], "Mystery");

    // A new profile from the schema.
    let schema = send(&app, "GET", "/api/v3/qualityprofile/schema", None).await;
    spec.check(
        "get",
        "/api/v3/qualityprofile/schema",
        schema.status,
        &schema.body,
    );
    let mut profile = schema.body.clone();
    profile["name"] = json!("Remux only");
    let refused = send(
        &app,
        "POST",
        "/api/v3/qualityprofile",
        Some(profile.clone()),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let messages: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "Must contain at least one allowed quality",
            "Cutoff must be an allowed quality or group"
        ]
    );
    for item in profile["items"].as_array_mut().unwrap() {
        if item["quality"]["id"] == 30 {
            item["allowed"] = json!(true);
        }
    }
    profile["cutoff"] = json!(30);
    let created = send(&app, "POST", "/api/v3/qualityprofile", Some(profile)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/qualityprofile",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/qualityprofile/{id}").as_str())
    );

    let mut edit = created.body.clone();
    edit["upgradeAllowed"] = json!(true);
    edit["name"] = json!("Remux");
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v3/qualityprofile/{id}"),
        Some(edit),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v3/qualityprofile/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(
        (
            edited.body["name"].clone(),
            edited.body["upgradeAllowed"].clone()
        ),
        (json!("Remux"), json!(true))
    );

    // In use: refused; then removed.
    sqlx::query(
        "INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path, quality_profile_id) \
         VALUES (1, 'A', 'a', 'a', 'a-1', '/m/A', $1)",
    )
    .bind(i32::try_from(id).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let in_use = send(
        &app,
        "DELETE",
        &format!("/api/v3/qualityprofile/{id}"),
        None,
    )
    .await;
    assert_eq!(in_use.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        in_use.body["message"],
        format!("QualityProfile [{id}] is in use.")
    );
    sqlx::query("DELETE FROM movies")
        .execute(&pool)
        .await
        .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/qualityprofile/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(
        send(&app, "GET", &format!("/api/v3/qualityprofile/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_custom_formats_are_their_own_and_score_in_movie_profiles(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool, None);

    let schema = send(&app, "GET", "/api/v3/customformat/schema", None).await;
    spec.check(
        "get",
        "/api/v3/customformat/schema",
        schema.status,
        &schema.body,
    );
    let implementations: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(implementations.len(), 11);
    assert_eq!(
        implementations.last(),
        Some(&"IndexerSpecification"),
        "D191"
    );
    assert!(implementations.contains(&"EditionSpecification"));
    assert!(implementations.contains(&"YearSpecification"));
    assert!(!implementations.contains(&"ReleaseTypeSpecification"));

    let extended = json!({
        "name": "Extended",
        "includeCustomFormatWhenRenaming": false,
        "specifications": [
            {"name": "Extended cut", "implementation": "EditionSpecification", "negate": false, "required": true,
             "fields": [{"name": "value", "value": "(?i)extended"}]},
            {"name": "Modern", "implementation": "YearSpecification", "negate": false, "required": false,
             "fields": [{"name": "min", "value": 2000}, {"name": "max", "value": 2030}]}
        ]
    });
    let created = send(&app, "POST", "/api/v3/customformat", Some(extended.clone())).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/customformat",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.body["specifications"][1]["fields"][0]["value"],
        2000
    );

    // A series format of the same name lives beside it, in its own list.
    let series = json!({
        "name": "Extended", "includeCustomFormatWhenRenaming": false,
        "specifications": [{"name": "Group", "implementation": "ReleaseGroupSpecification", "negate": false,
            "required": false, "fields": [{"name": "value", "value": "GRP"}]}]
    });
    let series_format = send(&app, "POST", "/api/v5/customformat", Some(series)).await;
    assert_eq!(
        series_format.status,
        StatusCode::CREATED,
        "{}",
        series_format.body
    );
    let series_id = series_format.body["id"].as_i64().unwrap();
    let movie_list = send(&app, "GET", "/api/v3/customformat", None).await;
    spec.check(
        "get",
        "/api/v3/customformat",
        movie_list.status,
        &movie_list.body,
    );
    assert_eq!(movie_list.body.as_array().unwrap().len(), 1);
    assert_eq!(movie_list.body[0]["id"], id);
    let show_list = send(&app, "GET", "/api/v5/customformat", None).await.body;
    assert_eq!(show_list.as_array().unwrap().len(), 1);
    assert_eq!(show_list[0]["id"], series_id);
    let other = send(
        &app,
        "GET",
        &format!("/api/v3/customformat/{series_id}"),
        None,
    )
    .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);

    // A second movie format of the same name, or a series-only condition, is refused.
    let duplicate = send(&app, "POST", "/api/v3/customformat", Some(extended)).await;
    assert_eq!(
        duplicate.status,
        StatusCode::BAD_REQUEST,
        "{}",
        duplicate.body
    );
    let series_only = json!({
        "name": "Season packs", "includeCustomFormatWhenRenaming": false,
        "specifications": [{"name": "Pack", "implementation": "ReleaseTypeSpecification", "negate": false,
            "required": false, "fields": [{"name": "value", "value": 3}]}]
    });
    let refused = send(&app, "POST", "/api/v3/customformat", Some(series_only)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let bad_year = json!({
        "name": "Backwards", "includeCustomFormatWhenRenaming": false,
        "specifications": [{"name": "Years", "implementation": "YearSpecification", "negate": false,
            "required": false, "fields": [{"name": "min", "value": 2020}, {"name": "max", "value": 1990}]}]
    });
    let refused = send(&app, "POST", "/api/v3/customformat", Some(bad_year)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);

    // Movie profiles score the movie formats, and only those.
    let profile = send(&app, "GET", "/api/v3/qualityprofile/1", None)
        .await
        .body;
    assert_eq!(
        profile["formatItems"],
        json!([{"format": id, "name": "Extended", "score": 0}])
    );
    let mut scored = profile.clone();
    scored["formatItems"][0]["score"] = json!(25);
    let saved = send(
        &app,
        "PUT",
        "/api/v3/qualityprofile/1",
        Some(scored.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/qualityprofile/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["formatItems"][0]["score"], 25);
    let mut missing = scored.clone();
    missing["formatItems"] = json!([]);
    let refused = send(&app, "PUT", "/api/v3/qualityprofile/1", Some(missing)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "FormatItems");
    let mut unreachable = scored;
    unreachable["minFormatScore"] = json!(100);
    let refused = send(&app, "PUT", "/api/v3/qualityprofile/1", Some(unreachable)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["errorMessage"],
        "Minimum Custom Format Score can never be satisfied"
    );

    // Bulk rename flag, then delete: Radarr answers 200.
    let bulk = send(
        &app,
        "PUT",
        "/api/v3/customformat/bulk",
        Some(json!({"ids": [id], "includeCustomFormatWhenRenaming": true})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v3/customformat/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body[0]["includeCustomFormatWhenRenaming"], true);
    let deleted = send(&app, "DELETE", &format!("/api/v3/customformat/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    let profile = send(&app, "GET", "/api/v3/qualityprofile/1", None)
        .await
        .body;
    assert_eq!(profile["formatItems"], json!([]));
    assert_eq!(
        send(&app, "GET", "/api/v5/customformat", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1,
        "the series format stays"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_language_conditions_take_radarrs_languages(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool, None);

    // The schema offers Radarr's list: Any first, Radarr's 45 is Telugu.
    let schema = send(&app, "GET", "/api/v3/customformat/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK, "{}", schema.body);
    let language = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["implementation"] == "LanguageSpecification")
        .expect("a language template");
    let options = language["fields"][0]["selectOptions"].as_array().unwrap();
    assert_eq!(options.len(), 61, "Radarr's 61 languages");
    assert_eq!(options[0]["value"], -1);
    assert_eq!(options[0]["name"], "Any");
    let named = |value: i64| {
        options
            .iter()
            .find(|option| option["value"] == value)
            .map(|option| option["name"].clone())
    };
    assert_eq!(named(45), Some(json!("Telugu")));
    assert_eq!(named(56), Some(json!("Mongolian")));

    // Mongolian (56) is Radarr's only: the movies take it, the shows don't.
    let format = |value: i64| {
        json!({
            "name": "Mongolian", "includeCustomFormatWhenRenaming": false,
            "specifications": [{"name": "Language", "implementation": "LanguageSpecification",
                "negate": false, "required": false,
                "fields": [{"name": "value", "value": value}, {"name": "exceptLanguage", "value": false}]}]
        })
    };
    let created = send(&app, "POST", "/api/v3/customformat", Some(format(56))).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/customformat",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    let read = send(&app, "GET", &format!("/api/v3/customformat/{id}"), None).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    assert_eq!(read.body["specifications"][0]["fields"][0]["value"], 56);
    let series = send(&app, "POST", "/api/v5/customformat", Some(format(56))).await;
    assert_eq!(series.status, StatusCode::BAD_REQUEST, "{}", series.body);
    assert_eq!(
        series.body[0]["errorMessage"],
        "Invalid Language condition value: 56"
    );
    let nobodys = send(&app, "POST", "/api/v3/customformat", Some(format(59))).await;
    assert_eq!(nobodys.status, StatusCode::BAD_REQUEST, "{}", nobodys.body);
    // Sonarr's ids are all Radarr's too: the shows still take theirs.
    let series = send(&app, "POST", "/api/v5/customformat", Some(format(53))).await;
    assert_eq!(series.status, StatusCode::CREATED, "{}", series.body);

    // A Mongolian release matches it, by Radarr's id.
    let parsed = send(
        &app,
        "GET",
        "/api/v3/parse?title=Movie.Title.2025.Mongolian.WEB-DL.h264",
        None,
    )
    .await;
    assert_eq!(parsed.status, StatusCode::OK, "{}", parsed.body);
    assert_eq!(
        parsed.body["languages"],
        json!([{"id": 56, "name": "Mongolian"}])
    );
    assert_eq!(
        parsed.body["customFormats"],
        json!([{"id": id, "name": "Mongolian"}])
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_delay_and_release_profiles_are_their_own(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool, None);
    let tag = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "kids"}))).await;
    let tag_id = tag.body["id"].as_i64().unwrap();

    // Each library has its own default, id 1.
    let defaults = send(&app, "GET", "/api/v3/delayprofile", None).await;
    spec.check(
        "get",
        "/api/v3/delayprofile",
        defaults.status,
        &defaults.body,
    );
    assert_eq!(defaults.body.as_array().unwrap().len(), 1);
    assert_eq!(defaults.body[0]["id"], 1);
    assert_eq!(defaults.body[0]["order"], i32::MAX);
    let refused = send(&app, "DELETE", "/api/v3/delayprofile/1", None).await;
    assert_eq!(refused.status, StatusCode::METHOD_NOT_ALLOWED);

    // A tag may pick one delay profile in each library.
    let delay = json!({"enableUsenet": true, "enableTorrent": false, "preferredProtocol": "usenet",
        "usenetDelay": 60, "torrentDelay": 0, "tags": [tag_id]});
    let shows = send(&app, "POST", "/api/v5/delayprofile", Some(delay.clone())).await;
    assert_eq!(shows.status, StatusCode::CREATED, "{}", shows.body);
    let first = send(&app, "POST", "/api/v3/delayprofile", Some(delay.clone())).await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    spec.check("post", "/api/v3/delayprofile", first.status, &first.body);
    let first_id = first.body["id"].as_i64().unwrap();
    assert_eq!(first.body["order"], 1);
    let taken = send(&app, "POST", "/api/v3/delayprofile", Some(delay)).await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        taken.body[0]["errorMessage"],
        "One or more tags is used in another profile"
    );
    let other = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "4k"}))).await;
    let second = send(
        &app,
        "POST",
        "/api/v3/delayprofile",
        Some(
            json!({"enableUsenet": false, "enableTorrent": true, "preferredProtocol": "torrent",
            "usenetDelay": 0, "torrentDelay": 30, "tags": [other.body["id"]]}),
        ),
    )
    .await;
    let second_id = second.body["id"].as_i64().unwrap();
    let reordered = send(
        &app,
        "PUT",
        &format!("/api/v3/delayprofile/reorder/{second_id}"),
        None,
    )
    .await;
    assert_eq!(reordered.status, StatusCode::OK);
    spec.check(
        "put",
        "/api/v3/delayprofile/reorder/{id}",
        reordered.status,
        &reordered.body,
    );
    let order_of = |body: &Value, id: i64| {
        body.as_array()
            .unwrap()
            .iter()
            .find(|profile| profile["id"] == id)
            .unwrap()["order"]
            .clone()
    };
    assert_eq!(order_of(&reordered.body, second_id), 1);
    assert_eq!(order_of(&reordered.body, first_id), 2);
    let mut edited = first.body.clone();
    edited["usenetDelay"] = json!(120);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/delayprofile/{first_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/delayprofile/{id}",
        saved.status,
        &saved.body,
    );
    let shows_list = send(&app, "GET", "/api/v5/delayprofile", None).await.body;
    assert_eq!(
        shows_list.as_array().unwrap().len(),
        2,
        "the shows' stay apart"
    );

    // Release profiles: Radarr's shape, terms as a list or one string.
    let created = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(
            json!({"enabled": true, "required": "x265, HEVC", "ignored": [],
            "indexerId": 0, "tags": [tag_id]}),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/releaseprofile",
        created.status,
        &created.body,
    );
    assert_eq!(created.body["required"], json!(["x265", "HEVC"]));
    assert!(
        created.body.get("name").is_none(),
        "a null name is left out"
    );
    let release_id = created.body["id"].as_i64().unwrap();
    let empty = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(json!({"enabled": true, "required": [], "ignored": []})),
    )
    .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        empty.body[0]["errorMessage"],
        "'Must contain' or 'Must not contain' is required"
    );
    let no_indexer = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(json!({"enabled": true, "ignored": ["cam"], "indexerId": 99})),
    )
    .await;
    assert_eq!(no_indexer.status, StatusCode::BAD_REQUEST);
    assert_eq!(no_indexer.body[0]["propertyName"], "IndexerId");
    let bad = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(json!({"enabled": true, "ignored": 5})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let list = send(&app, "GET", "/api/v3/releaseprofile", None).await;
    spec.check("get", "/api/v3/releaseprofile", list.status, &list.body);
    assert_eq!(list.body.as_array().unwrap().len(), 1);
    assert_eq!(
        send(&app, "GET", "/api/v5/releaseprofile", None).await.body,
        json!([])
    );

    // The tag's details name the movies' profiles; it can't go while used.
    let details = send(&app, "GET", &format!("/api/v3/tag/detail/{tag_id}"), None).await;
    assert_eq!(details.body["delayProfileIds"], json!([first_id]));
    assert_eq!(details.body["releaseProfileIds"], json!([release_id]));
    let in_use = send(&app, "DELETE", &format!("/api/v3/tag/{tag_id}"), None).await;
    assert_eq!(in_use.status, StatusCode::CONFLICT, "{}", in_use.body);

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/releaseprofile/{release_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/delayprofile/{second_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    let left = send(&app, "GET", "/api/v3/delayprofile", None).await.body;
    assert_eq!(order_of(&left, first_id), 1);
}

/// The value of the field `name` in a provider resource.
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
async fn indexers_are_each_librarys_copy_linked(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool, None);

    // Radarr's fields, presets and info link.
    let schema = send(&app, "GET", "/api/v3/indexer/schema", None).await;
    spec.check("get", "/api/v3/indexer/schema", schema.status, &schema.body);
    let newznab = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["implementation"] == "Newznab")
        .unwrap();
    assert_eq!(
        newznab["infoLink"],
        "https://wiki.servarr.com/radarr/supported#newznab"
    );
    assert_eq!(
        field(newznab, "categories"),
        json!([2000, 2010, 2020, 2030, 2040, 2045, 2050, 2060])
    );
    assert_eq!(field(newznab, "removeYear"), json!(false));
    assert_eq!(newznab.get("seasonSearchMaximumSingleEpisodeAge"), None);
    assert!(
        newznab["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|field| field["name"] != "animeCategories")
    );
    assert_eq!(newznab["presets"].as_array().unwrap().len(), 10);
    let languages = newznab["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == "multiLanguages")
        .unwrap();
    assert_eq!(languages["selectOptions"][0]["name"], "Original");
    assert_eq!(languages["selectOptions"][0]["dividerAfter"], true);
    assert_eq!(languages["selectOptions"][1]["dividerAfter"], false);
    let shows_schema = send(&app, "GET", "/api/v5/indexer/schema", None).await;
    let shows_languages = shows_schema.body[0]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == "multiLanguages")
        .unwrap()
        .clone();
    assert_eq!(
        shows_languages["selectOptions"][0].get("dividerAfter"),
        None,
        "v5 has none"
    );

    // A movie indexer is the movies' only.
    let movies = send(
        &app,
        "POST",
        "/api/v3/indexer",
        Some(torznab("Tracker", json!([2000]))),
    )
    .await;
    assert_eq!(movies.status, StatusCode::CREATED, "{}", movies.body);
    spec.check("post", "/api/v3/indexer", movies.status, &movies.body);
    let movie_id = movies.body["id"].as_i64().unwrap();
    assert_eq!(
        movies.location.as_deref(),
        Some(format!("/api/v3/indexer/{movie_id}").as_str())
    );
    assert_eq!(field(&movies.body, "requiredFlags"), json!([]));
    let shows = send(&app, "GET", "/api/v5/indexer", None).await;
    assert_eq!(shows.body, json!([]));
    let wrong = send(&app, "GET", &format!("/api/v5/indexer/{movie_id}"), None).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);

    // The same indexer added to the shows (as Prowlarr adds it to each
    // app) links to it; the name is unique per library only.
    let mut show_body = torznab("Tracker", json!([5030]));
    show_body["seasonSearchMaximumSingleEpisodeAge"] = json!(7);
    let show = send(&app, "POST", "/api/v5/indexer", Some(show_body)).await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();
    assert_ne!(show_id, movie_id);
    let duplicate = send(
        &app,
        "POST",
        "/api/v3/indexer",
        Some(torznab("tracker", json!([2000]))),
    )
    .await;
    assert_eq!(duplicate.status, StatusCode::BAD_REQUEST);
    assert_eq!(duplicate.body[0]["errorMessage"], "Should be unique");

    // A change to the shared fields reaches the other copy; categories and
    // the shows' own fields stay.
    let mut edited = movies.body.clone();
    edited["name"] = json!("Tracker 2");
    edited["priority"] = json!(10);
    for field in edited["fields"].as_array_mut().unwrap() {
        match field["name"].as_str().unwrap() {
            "baseUrl" => field["value"] = json!("http://127.0.0.1:1/8/"),
            "categories" => field["value"] = json!([2000, 2040]),
            // Radarr's Hindi; Sonarr's 26 is Arabic, so it stays here.
            "multiLanguages" => field["value"] = json!([26]),
            _ => {}
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/indexer/{movie_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v3/indexer/{id}", saved.status, &saved.body);
    let show = send(&app, "GET", &format!("/api/v5/indexer/{show_id}"), None).await;
    assert_eq!(show.body["name"], "Tracker 2");
    assert_eq!(show.body["priority"], 10);
    assert_eq!(field(&show.body, "baseUrl"), "http://127.0.0.1:1/8/");
    assert_eq!(field(&show.body, "categories"), json!([5030]));
    assert_eq!(field(&show.body, "multiLanguages"), json!([]));
    assert_eq!(show.body["seasonSearchMaximumSingleEpisodeAge"], 7);
    let mut back = show.body.clone();
    back["enableRss"] = json!(false);
    back["priority"] = json!(30);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/indexer/{show_id}"),
        Some(back),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let movie = send(&app, "GET", &format!("/api/v3/indexer/{movie_id}"), None).await;
    spec.check("get", "/api/v3/indexer/{id}", movie.status, &movie.body);
    assert_eq!(movie.body["priority"], 30);
    assert_eq!(field(&movie.body, "categories"), json!([2000, 2040]));

    // A release profile picks among the movies' indexers.
    let profile = |indexer: i64| json!({"name": "Only here", "enabled": true, "required": ["x"], "ignored": [], "indexerId": indexer, "tags": []});
    let refused = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(profile(show_id)),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["errorMessage"], "Indexer does not exist");
    let taken = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(profile(movie_id)),
    )
    .await;
    assert_eq!(taken.status, StatusCode::CREATED, "{}", taken.body);

    // Radarr's validator and options: categories required; forceTest lets
    // the settings' warnings through, so the test itself then fails.
    let mut empty = torznab("Other", json!([]));
    empty["enableRss"] = json!(true);
    let refused = send(&app, "POST", "/api/v3/indexer/test", Some(empty)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["errorMessage"],
        "'Categories' must be provided"
    );
    let mut warned = torznab("Other", json!([2000]));
    warned["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "seedCriteria.seedRatio", "value": 0}));
    let refused = send(&app, "POST", "/api/v3/indexer/test", Some(warned.clone())).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "SeedCriteria.SeedRatio");
    assert_eq!(refused.body[0]["severity"], "warning");
    let forced = send(
        &app,
        "POST",
        "/api/v3/indexer/test?forceTest=true",
        Some(warned),
    )
    .await;
    assert_eq!(forced.status, StatusCode::BAD_REQUEST);
    assert_ne!(
        forced.body[0]["propertyName"], "SeedCriteria.SeedRatio",
        "{}",
        forced.body
    );

    // Deleting a copy leaves the other library's; v3 answers 200 `{}`.
    let deleted = send(&app, "DELETE", &format!("/api/v3/indexer/{movie_id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    let left = send(&app, "GET", "/api/v5/indexer", None).await;
    assert_eq!(left.body.as_array().unwrap().len(), 1);
    let none = send(&app, "GET", "/api/v3/indexer", None).await;
    spec.check("get", "/api/v3/indexer", none.status, &none.body);
    assert_eq!(none.body, json!([]));
}

/// A copy saved disabled still brings its shared fields to its linked
/// copies (D129): while one of those is enabled, the settings are
/// validated, so a partial `fields` body can't write defaults (no URL, no
/// API key) into it unchecked. A valid save that turns both off isn't
/// tested, as a disabled copy's isn't.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_disabled_indexer_copy_is_validated_for_its_enabled_link(pool: PgPool) {
    let app = app(pool.clone(), None);
    let movies = send(
        &app,
        "POST",
        "/api/v3/indexer",
        Some(torznab("Tracker", json!([2000]))),
    )
    .await;
    assert_eq!(movies.status, StatusCode::CREATED, "{}", movies.body);
    let movie_id = movies.body["id"].as_i64().unwrap();
    let show = send(
        &app,
        "POST",
        "/api/v5/indexer",
        Some(torznab("Tracker", json!([5030]))),
    )
    .await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = i32::try_from(show.body["id"].as_i64().unwrap()).unwrap();
    // The shows' copy is on, the movies' off (as separate adds leave them).
    sqlx::query("UPDATE indexers SET enable_rss = true WHERE id = $1")
        .bind(show_id)
        .execute(&pool)
        .await
        .unwrap();
    let stored = |id: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (Option<String>, Option<String>, bool)>(
                "SELECT settings->>'baseUrl', settings->>'apiKey', enable_rss
                 FROM indexers WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    let mut partial = movies.body.clone();
    partial["fields"] = json!([{"name": "categories", "value": [2000]}]);
    let refused = send(
        &app,
        "PUT",
        &format!("/api/v3/indexer/{movie_id}"),
        Some(partial),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(
        refused.body[0]["propertyName"], "BaseUrl",
        "{}",
        refused.body
    );
    assert_eq!(
        stored(show_id).await,
        (
            Some("http://127.0.0.1:1/7/".to_owned()),
            Some("abc123".to_owned()),
            true
        ),
        "the shows' copy keeps its settings"
    );

    // A whole, valid body saves without a test (the port is closed) and
    // turns the linked copy off with it, the switches being shared.
    let mut whole = movies.body.clone();
    whole["priority"] = json!(30);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/indexer/{movie_id}"),
        Some(whole),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let show = send(&app, "GET", &format!("/api/v5/indexer/{show_id}"), None).await;
    assert_eq!(show.body["priority"], 30, "{}", show.body);
    assert_eq!(
        stored(show_id).await,
        (
            Some("http://127.0.0.1:1/7/".to_owned()),
            Some("abc123".to_owned()),
            false
        ),
        "the shows' copy is off, its settings kept"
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
async fn download_clients_are_each_librarys_copy_linked(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool, None);

    // Radarr's names, defaults and help texts.
    let schema = send(&app, "GET", "/api/v3/downloadclient/schema", None).await;
    spec.check(
        "get",
        "/api/v3/downloadclient/schema",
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
        "https://wiki.servarr.com/radarr/supported#qbittorrent"
    );
    assert_eq!(field(&qbittorrent, "movieCategory"), "radarr");
    assert_eq!(field(&template("Sabnzbd"), "movieCategory"), "movies");
    assert_eq!(field(&template("Nzbget"), "movieCategory"), "Movies");
    let names: Vec<&str> = qbittorrent["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"recentMoviePriority"));
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("tv") || *name == "addSeriesTags")
    );
    let older = qbittorrent["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == "olderMoviePriority")
        .unwrap()
        .clone();
    assert_eq!(
        older["helpText"],
        "Priority to use when grabbing movies that aired over 21 days ago"
    );

    // A movie client is the movies' only; the same client added to the
    // shows links to it.
    let movies = send(
        &app,
        "POST",
        "/api/v3/downloadclient",
        Some(transmission("Box", ("movieCategory", "films"))),
    )
    .await;
    assert_eq!(movies.status, StatusCode::CREATED, "{}", movies.body);
    spec.check(
        "post",
        "/api/v3/downloadclient",
        movies.status,
        &movies.body,
    );
    let movie_id = movies.body["id"].as_i64().unwrap();
    assert_eq!(field(&movies.body, "movieCategory"), "films");
    assert_eq!(
        send(&app, "GET", "/api/v5/downloadclient", None).await.body,
        json!([])
    );
    let wrong = send(
        &app,
        "GET",
        &format!("/api/v5/downloadclient/{movie_id}"),
        None,
    )
    .await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
    let show = send(
        &app,
        "POST",
        "/api/v5/downloadclient",
        Some(transmission("Box", ("tvCategory", "shows"))),
    )
    .await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();

    // Shared fields reach the other copy; the category stays its own.
    let mut edited = show.body.clone();
    edited["priority"] = json!(5);
    for field in edited["fields"].as_array_mut().unwrap() {
        if field["name"] == "host" {
            field["value"] = json!("127.0.0.2");
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/downloadclient/{show_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let movie = send(
        &app,
        "GET",
        &format!("/api/v3/downloadclient/{movie_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/downloadclient/{id}",
        movie.status,
        &movie.body,
    );
    assert_eq!(movie.body["priority"], 5);
    assert_eq!(field(&movie.body, "host"), "127.0.0.2");
    assert_eq!(field(&movie.body, "movieCategory"), "films");

    // An indexer's client is one of its own library's.
    let mut indexer = torznab("Tracker", json!([2000]));
    indexer["downloadClientId"] = json!(show_id);
    let refused = send(&app, "POST", "/api/v3/indexer", Some(indexer.clone())).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["errorMessage"],
        "Download Client does not exist"
    );
    indexer["downloadClientId"] = json!(movie_id);
    let added = send(&app, "POST", "/api/v3/indexer", Some(indexer)).await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let indexer_id = added.body["id"].as_i64().unwrap();

    // Radarr's validator under Radarr's names.
    let mut bad = transmission("Other", ("movieCategory", "no spaces"));
    bad["enable"] = json!(true);
    let refused = send(&app, "POST", "/api/v3/downloadclient", Some(bad)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "MovieCategory");

    // Deleting the movies' copy leaves the shows' and clears the indexer's
    // choice.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/downloadclient/{movie_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    assert_eq!(
        send(&app, "GET", "/api/v5/downloadclient", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let indexer = send(&app, "GET", &format!("/api/v3/indexer/{indexer_id}"), None).await;
    assert_eq!(indexer.body["downloadClientId"], 0);
    let none = send(&app, "GET", "/api/v3/downloadclient", None).await;
    spec.check("get", "/api/v3/downloadclient", none.status, &none.body);
    assert_eq!(none.body, json!([]));
}

/// A Discord connection with nothing turned on (so saving doesn't test it).
fn discord(name: &str, grab_fields: Value) -> Value {
    json!({
        "name": name, "implementation": "Discord", "configContract": "DiscordSettings",
        "tags": [],
        "fields": [
            {"name": "webHookUrl", "value": "http://127.0.0.1:1/hook"},
            {"name": "username", "value": "bot"},
            {"name": "grabFields", "value": grab_fields},
        ]
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn connections_are_each_librarys_copy_linked(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool, None);

    // Radarr's events and fields.
    let schema = send(&app, "GET", "/api/v3/notification/schema", None).await;
    spec.check(
        "get",
        "/api/v3/notification/schema",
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
    assert_eq!(emby["supportsOnMovieDelete"], true);
    assert_eq!(emby["supportsOnMovieAdded"], false);
    assert_eq!(emby.get("onSeriesAdd"), None);
    assert_eq!(emby.get("onImportComplete"), None);
    let telegram = template("Telegram");
    assert_eq!(telegram["supportsOnRename"], false);
    assert!(
        telegram["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|field| field["name"] != "linkPreview")
    );
    let discord_template = template("Discord");
    assert_eq!(
        discord_template["infoLink"],
        "https://wiki.servarr.com/radarr/supported#discord"
    );
    assert_eq!(
        field(&discord_template, "grabFields"),
        json!((0..14).collect::<Vec<i32>>())
    );

    // A movie connection, and the same one added to the shows, linked.
    // An event turned on makes it enabled: Radarr's `forceSave` skips the
    // test on `PUT` only.
    let movies = send(
        &app,
        "POST",
        "/api/v3/notification",
        Some(discord("Chat", json!([13]))),
    )
    .await;
    assert_eq!(movies.status, StatusCode::CREATED, "{}", movies.body);
    spec.check("post", "/api/v3/notification", movies.status, &movies.body);
    let movie_id = movies.body["id"].as_i64().unwrap();
    assert_eq!(
        movies.location.as_deref(),
        Some(format!("/api/v3/notification/{movie_id}").as_str())
    );
    let mut enabled = movies.body.clone();
    enabled["onMovieAdded"] = json!(true);
    let refused = send(
        &app,
        "PUT",
        &format!("/api/v3/notification/{movie_id}"),
        Some(enabled.clone()),
    )
    .await;
    assert_eq!(
        refused.status,
        StatusCode::BAD_REQUEST,
        "tested: nothing listens on port 1"
    );
    let forced = send(
        &app,
        "PUT",
        &format!("/api/v3/notification/{movie_id}?forceSave=true"),
        Some(enabled),
    )
    .await;
    assert_eq!(forced.status, StatusCode::ACCEPTED, "{}", forced.body);
    assert_eq!(forced.body["onMovieAdded"], true);
    assert_eq!(
        send(&app, "GET", "/api/v5/connection", None).await.body,
        json!([])
    );
    let show = send(
        &app,
        "POST",
        "/api/v5/connection",
        Some(discord("Chat", json!([0]))),
    )
    .await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();
    let wrong = send(
        &app,
        "GET",
        &format!("/api/v3/notification/{show_id}"),
        None,
    )
    .await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);

    // The name and shared settings reach the other copy; the field lists
    // and events stay each copy's.
    let mut edited = show.body.clone();
    edited["name"] = json!("Chat 2");
    for field in edited["fields"].as_array_mut().unwrap() {
        if field["name"] == "username" {
            field["value"] = json!("robot");
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/connection/{show_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let movie = send(
        &app,
        "GET",
        &format!("/api/v3/notification/{movie_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/notification/{id}",
        movie.status,
        &movie.body,
    );
    assert_eq!(movie.body["name"], "Chat 2");
    assert_eq!(field(&movie.body, "username"), "robot");
    assert_eq!(field(&movie.body, "grabFields"), json!([13]));
    assert_eq!(movie.body["onMovieAdded"], true);

    // Deleting the movies' copy leaves the shows'.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/notification/{movie_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    assert_eq!(
        send(&app, "GET", "/api/v5/connection", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let none = send(&app, "GET", "/api/v3/notification", None).await;
    spec.check("get", "/api/v3/notification", none.status, &none.body);
    assert_eq!(none.body, json!([]));
}

/// Radarr's import lists are the movies' own (D160).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_import_lists_are_radarrs(pool: PgPool) {
    let app = app(pool.clone(), None);
    let spec = Spec::load();
    let schema = send(&app, "GET", "/api/v3/importlist/schema", None).await;
    spec.check(
        "get",
        "/api/v3/importlist/schema",
        schema.status,
        &schema.body,
    );
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["implementationName"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Custom Lists",
            "Plex Watchlist RSS",
            "Radarr",
            "RSS List",
            "StevenLu Custom",
            "TMDb Company",
            "TMDb Keyword",
            "TMDb List",
            "TMDb Person",
            "TMDb Popular"
        ]
    );
    let radarr = &schema.body[2];
    assert_eq!(
        (
            &radarr["enabled"],
            &radarr["enableAuto"],
            &radarr["listType"],
            &radarr["listOrder"],
            &radarr["minRefreshInterval"],
            &radarr["infoLink"],
        ),
        (
            &json!(false),
            &json!(true),
            &json!("program"),
            &json!(0),
            &json!("00:15:00"),
            &json!("https://wiki.servarr.com/radarr/supported#radarrimport"),
        )
    );
    let stevenlu = &schema.body[4];
    assert_eq!(stevenlu["enabled"], true, "its default URL is valid");
    assert_eq!(stevenlu["listOrder"], 6);
    assert_eq!(stevenlu["minRefreshInterval"], "24:00:00");
    assert_eq!(
        stevenlu["fields"][0]["value"],
        "https://popular-movies-data.stevenlu.com/movies.json"
    );
    let presets: Vec<&str> = schema.body[3]["presets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|preset| preset["name"].as_str().unwrap())
        .collect();
    assert_eq!(presets, ["IMDb List", "IMDb Watchlist"]);

    // A list of its own, read through HTTP from a local server.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let router = Router::new().route(
            "/list",
            axum::routing::get(|| async { axum::Json(json!([{"id": 603}])) }),
        );
        axum::serve(listener, router).await.unwrap();
    });
    let list_url = format!("http://127.0.0.1:{port}/list");
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let profiles = send(&app, "GET", "/api/v3/qualityprofile", None).await;
    let profile = profiles.body[0]["id"].as_i64().unwrap();
    let tag = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "lists"}))).await;
    let tag_id = tag.body["id"].as_i64().unwrap();

    let body = |root: &str, profile: i64, url: &str| {
        json!({
            "name": "Mine", "implementation": "RadarrListImport",
            "configContract": "RadarrListSettings", "enabled": true, "enableAuto": true,
            "monitor": "movieAndCollection", "rootFolderPath": root,
            "qualityProfileId": profile, "searchOnAdd": true,
            "minimumAvailability": "released", "tags": [tag_id],
            "fields": [{"name": "url", "value": url}]
        })
    };
    let refused = send(
        &app,
        "POST",
        "/api/v3/importlist",
        Some(body("/nowhere", 0, &list_url)),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let properties: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(properties, ["RootFolderPath", "QualityProfileId"]);

    let created = send(
        &app,
        "POST",
        "/api/v3/importlist",
        Some(body(&movies_path, profile, &list_url)),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v3/importlist", created.status, &created.body);
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/importlist/{id}").as_str())
    );
    assert_eq!(created.body["monitor"], "movieAndCollection");
    assert_eq!(created.body["minimumAvailability"], "released");
    assert_eq!(created.body["listType"], "advanced");
    assert_eq!(created.body["minRefreshInterval"], "12:00:00");
    assert_eq!(created.body["tags"], json!([tag_id]));

    let tested = send(
        &app,
        "POST",
        "/api/v3/importlist/test",
        Some(body(
            &movies_path,
            profile,
            &format!("http://127.0.0.1:{port}/gone"),
        )),
    )
    .await;
    assert_eq!(tested.status, StatusCode::BAD_REQUEST, "{}", tested.body);
    assert!(
        tested.body[0]["errorMessage"]
            .as_str()
            .unwrap()
            .contains("unexpected StatusCode [404]"),
        "{}",
        tested.body
    );
    let all = send(&app, "POST", "/api/v3/importlist/testall", None).await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.body);
    assert_eq!(
        all.body,
        json!([{"id": id, "isValid": true, "validationFailures": []}])
    );

    let bulk = send(
        &app,
        "PUT",
        "/api/v3/importlist/bulk",
        Some(json!({"ids": [id], "enabled": false, "minimumAvailability": "inCinemas"})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    let shown = send(&app, "GET", &format!("/api/v3/importlist/{id}"), None).await;
    spec.check("get", "/api/v3/importlist/{id}", shown.status, &shown.body);
    assert_eq!(
        (&shown.body["enabled"], &shown.body["minimumAvailability"]),
        (&json!(false), &json!("inCinemas"))
    );
    let details = send(&app, "GET", &format!("/api/v3/tag/detail/{tag_id}"), None).await;
    assert_eq!(details.body["importListIds"], json!([id]));
    let shows = send(&app, "GET", "/api/v5/importlist", None).await;
    assert_eq!(shows.body, json!([]), "the shows' lists are apart");

    let config = send(&app, "GET", "/api/v3/config/importlist", None).await;
    spec.check(
        "get",
        "/api/v3/config/importlist",
        config.status,
        &config.body,
    );
    assert_eq!(config.body, json!({"id": 1, "listSyncLevel": "disabled"}));
    let saved = send(
        &app,
        "PUT",
        "/api/v3/config/importlist/1",
        Some(json!({"id": 1, "listSyncLevel": "removeAndKeep"})),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/importlist/{id}",
        saved.status,
        &saved.body,
    );
    let by_id = send(&app, "GET", "/api/v3/config/importlist/1", None).await;
    assert_eq!(by_id.body["listSyncLevel"], "removeAndKeep");
    let wrong = send(
        &app,
        "PUT",
        "/api/v3/config/importlist/1",
        Some(json!({"listSyncLevel": "everything"})),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);

    let deleted = send(&app, "DELETE", &format!("/api/v3/importlist/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    let listed = send(&app, "GET", "/api/v3/importlist", None).await;
    spec.check("get", "/api/v3/importlist", listed.status, &listed.body);
    assert_eq!(listed.body, json!([]));
}

/// Radarr's TMDb lists (D165): validated as Radarr's, tested and synced
/// through the server's TMDB client, every page read.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn tmdb_lists_are_read_through_tmdb(pool: PgPool) {
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 88000)")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::media_cover::use_root(tempfile::tempdir().unwrap().keep());
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(
        "/discover/movie",
        json!({"page": 1, "total_pages": 2, "results": [
            {"id": 920_040, "title": "Company Heist", "release_date": "2023-01-01"},
            {"id": 920_041, "title": "Undated Heist", "release_date": ""}
        ]}),
    );
    let mut details = movie_details();
    details["id"] = json!(920_040);
    details["imdb_id"] = json!("tt9200040");
    details["title"] = json!("Company Heist");
    details["original_title"] = json!("Company Heist");
    details["release_date"] = json!("2023-01-01");
    details["belongs_to_collection"] = Value::Null;
    details["release_dates"] = json!({"results": []});
    tmdb.serve("/movie/920040", details);
    let client = tmdb_client(&tmdb);
    let app = app(pool.clone(), Some(client.clone()));
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);
    let spec = Spec::load();
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let profiles = send(&app, "GET", "/api/v3/qualityprofile", None).await;
    let profile = profiles.body[0]["id"].as_i64().unwrap();

    let schema = send(&app, "GET", "/api/v3/importlist/schema", None).await;
    let popular = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["implementation"] == "TMDbPopularImport")
        .unwrap();
    assert_eq!(popular["listType"], "tmdb");
    assert_eq!(popular["minRefreshInterval"], "12:00:00");
    let names: Vec<&str> = popular["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["name"].as_str().unwrap())
        .collect();
    assert_eq!(names[0], "tMDbListType");
    assert_eq!(names[1], "filterCriteria.minVoteAverage");
    let language = &popular["fields"][8];
    assert_eq!(language["selectOptions"][2]["name"], "en");
    assert_eq!(language["selectOptions"][2]["hint"], "English");

    let list = |implementation: &str, contract: &str, fields: Value| {
        json!({
            "name": format!("{implementation} list"), "implementation": implementation,
            "configContract": contract, "enabled": true, "enableAuto": true,
            "monitor": "movieOnly", "rootFolderPath": movies_path,
            "qualityProfileId": profile, "searchOnAdd": false,
            "minimumAvailability": "released", "fields": fields
        })
    };
    let refused = send(
        &app,
        "POST",
        "/api/v3/importlist",
        Some(list(
            "TMDbCompanyImport",
            "TMDbCompanySettings",
            json!([{"name": "companyId", "value": "0"}]),
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.body[0]["propertyName"], "CompanyId");
    assert_eq!(
        refused.body[0]["errorMessage"],
        "'Company Id' is not in the correct format."
    );
    let person = send(
        &app,
        "POST",
        "/api/v3/importlist/test",
        Some(list(
            "TMDbPersonImport",
            "TMDbPersonSettings",
            json!([{"name": "personId", "value": "287"}, {"name": "personCast", "value": true}]),
        )),
    )
    .await;
    assert_eq!(person.status, StatusCode::BAD_REQUEST, "{}", person.body);
    assert!(
        person.body[0]["errorMessage"]
            .as_str()
            .unwrap()
            .starts_with("Unable to connect to import list:"),
        "TMDB has no such person: {}",
        person.body
    );
    let company = list(
        "TMDbCompanyImport",
        "TMDbCompanySettings",
        json!([{"name": "companyId", "value": "3"}]),
    );
    let tested = send(
        &app,
        "POST",
        "/api/v3/importlist/test",
        Some(company.clone()),
    )
    .await;
    assert_eq!(tested.status, StatusCode::NO_CONTENT, "{}", tested.body);
    let created = send(&app, "POST", "/api/v3/importlist", Some(company)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/importlist",
        StatusCode::CREATED,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();

    let before = tmdb.seen().len();
    let synced = registry
        .get("ImportListSync")
        .unwrap()
        .start(command("ImportListSync", json!({"movieDefinitionId": id})))
        .await
        .unwrap();
    assert_eq!(
        synced.as_deref(),
        Some("Import List Sync Completed. Items found: 1, Movies added: 1")
    );
    let pages: Vec<String> = tmdb.seen()[before..]
        .iter()
        .filter(|seen| seen.path == "/discover/movie")
        .map(|seen| seen.query.clone())
        .collect();
    assert_eq!(pages.len(), 2, "both pages: {pages:?}");
    assert!(pages.iter().all(|query| query.contains("with_companies=3")));
    assert!(pages[1].contains("page=2"), "{pages:?}");
    let library = send(&app, "GET", "/api/v3/movie", None).await;
    assert_eq!(library.body[0]["tmdbId"], 920_040);
    assert_eq!(library.body[0]["addOptions"]["addMethod"], "list");
}

/// The movie lists' sync: matched by TMDB, IMDb id, added with the
/// list's options unless in the library or excluded, and the library
/// cleaned by the sync level (D161).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_lists_sync_add_and_clean(pool: PgPool) {
    // Movie ids no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 87000)")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::media_cover::use_root(tempfile::tempdir().unwrap().keep());
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let other = |id: i64, imdb: &str, title: &str| {
        let mut details = movie_details();
        details["id"] = json!(id);
        details["imdb_id"] = json!(imdb);
        details["title"] = json!(title);
        details["original_title"] = json!(title);
        details["release_date"] = json!("2022-07-01");
        details["belongs_to_collection"] = Value::Null;
        details["release_dates"] = json!({"results": []});
        details
    };
    tmdb.serve(
        &format!("/movie/{}", MOVIE + 1),
        other(MOVIE + 1, "tt9100011", "Probable Heist"),
    );
    tmdb.serve("/movie/920020", other(920_020, "tt9200020", "Second Heist"));
    tmdb.serve(
        "/movie/920021",
        other(920_021, "tt9200021", "Excluded Heist"),
    );
    tmdb.serve(
        "/find/tt9200020",
        json!({"movie_results": [{"id": 920_020, "title": "Second Heist"}]}),
    );
    let client = tmdb_client(&tmdb);
    let app = app(pool.clone(), Some(client.clone()));
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let router = Router::new()
            .route(
                "/custom",
                axum::routing::get(|| async {
                    axum::Json(json!([{"id": 920_021}, {"id": MOVIE}]))
                }),
            )
            .route(
                "/stevenlu",
                axum::routing::get(|| async {
                    axum::Json(json!([
                        {"title": "Second Heist", "imdb_id": "tt9200020"},
                        {"title": "Nobody Knows", "imdb_id": "tt0000001"}
                    ]))
                }),
            );
        axum::serve(listener, router).await.unwrap();
    });
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let profiles = send(&app, "GET", "/api/v3/qualityprofile", None).await;
    let profile = profiles.body[0]["id"].as_i64().unwrap();
    for tmdb_id in [MOVIE, MOVIE + 1] {
        let added = send(
            &app,
            "POST",
            "/api/v3/movie",
            Some(json!({"tmdbId": tmdb_id, "qualityProfileId": profile,
                        "rootFolderPath": movies_path, "monitored": true})),
        )
        .await;
        assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    }
    send(
        &app,
        "POST",
        "/api/v3/exclusions",
        Some(json!({"tmdbId": 920_021, "movieTitle": "Excluded Heist"})),
    )
    .await;
    let list = |name: &str, implementation: &str, contract: &str, key: &str, path: &str| {
        json!({
            "name": name, "implementation": implementation, "configContract": contract,
            "enabled": true, "enableAuto": true, "monitor": "none",
            "rootFolderPath": movies_path, "qualityProfileId": profile,
            "searchOnAdd": true, "minimumAvailability": "released",
            "fields": [{"name": key, "value": format!("http://127.0.0.1:{port}{path}")}]
        })
    };
    let mut ids = Vec::new();
    for body in [
        list(
            "Custom",
            "RadarrListImport",
            "RadarrListSettings",
            "url",
            "/custom",
        ),
        list(
            "Popular",
            "StevenLuImport",
            "StevenLuSettings",
            "link",
            "/stevenlu",
        ),
    ] {
        let created = send(&app, "POST", "/api/v3/importlist", Some(body)).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
        ids.push(created.body["id"].as_i64().unwrap());
    }
    let queued: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'ImportListSync' ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        queued,
        ids.iter()
            .map(|id| json!({"movieDefinitionId": id}))
            .collect::<Vec<_>>(),
        "a saved list syncs"
    );
    send(
        &app,
        "PUT",
        "/api/v3/config/importlist/1",
        Some(json!({"listSyncLevel": "keepAndUnmonitor"})),
    )
    .await;

    let sync = |body: Value| {
        registry
            .get("ImportListSync")
            .unwrap()
            .start(command("ImportListSync", body))
    };
    assert_eq!(
        sync(json!({})).await.unwrap().as_deref(),
        Some("Import List Sync Completed. Items found: 3, Movies added: 1")
    );
    let library = send(&app, "GET", "/api/v3/movie", None).await;
    let shown: Vec<(i64, bool)> = library
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|movie| {
            (
                movie["tmdbId"].as_i64().unwrap(),
                movie["monitored"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [(MOVIE, true), (MOVIE + 1, false), (920_020, false)],
        "the list's movie kept, the other unmonitored, the new one unmonitored by `none`"
    );
    let new = library
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|movie| movie["tmdbId"] == 920_020)
        .unwrap();
    assert_eq!(new["minimumAvailability"], "released");
    assert_eq!(new["path"], format!("{movies_path}/Second Heist (2022)"));
    assert_eq!(new["addOptions"]["addMethod"], "list");
    assert_eq!(new["addOptions"]["searchForMovie"], false);

    // Not due again for hours; one list named syncs now, without a clean.
    assert_eq!(
        sync(json!({})).await.unwrap().as_deref(),
        Some("Import List Sync Completed. Items found: 0, Movies added: 0")
    );
    let finds = || {
        tmdb.seen()
            .iter()
            .filter(|seen| seen.path.starts_with("/find/"))
            .count()
    };
    let before = finds();
    assert_eq!(
        sync(json!({"movieDefinitionId": ids[1]}))
            .await
            .unwrap()
            .as_deref(),
        Some("Import List Sync Completed. Items found: 1, Movies added: 0")
    );
    assert_eq!(finds(), before, "matches and misses are kept");

    // Discover: TMDB's trending first, then the lists' movies, once each
    // (D162).
    tmdb.serve(
        "/trending/movie/week",
        json!({"results": [
            {"id": 920_030, "title": "Trendy Heist", "release_date": "2024-01-01"},
            {"id": 920_020, "title": "Second Heist", "release_date": "2022-07-01"}
        ]}),
    );
    let spec = Spec::load();
    let discover = send(
        &app,
        "GET",
        "/api/v3/importlist/movie?includeTrending=true&includeRecommendations=true",
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/importlist/movie",
        discover.status,
        &discover.body,
    );
    let shown: Vec<(i64, bool, bool, bool, Value)> = discover
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|movie| {
            (
                movie["tmdbId"].as_i64().unwrap(),
                movie["isTrending"].as_bool().unwrap(),
                movie["isExisting"].as_bool().unwrap(),
                movie["isExcluded"].as_bool().unwrap(),
                movie["lists"].clone(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (920_030, true, false, false, json!([])),
            (920_020, true, true, false, json!([ids[1]])),
            (920_021, false, false, true, json!([ids[0]])),
            (MOVIE, false, true, false, json!([ids[0]])),
        ]
    );
    let excluded = &discover.body[2];
    assert_eq!(excluded["title"], "Excluded Heist", "TMDB's details kept");
    assert_eq!(excluded["folder"], "Excluded Heist (2022)");
    let plain = send(&app, "GET", "/api/v3/importlist/movie", None).await;
    assert_eq!(plain.body.as_array().unwrap().len(), 3, "the lists' only");

    tmdb.serve("/movie/920030", other(920_030, "tt9200030", "Trendy Heist"));
    let added = send(
        &app,
        "POST",
        "/api/v3/importlist/movie",
        Some(json!([
            {"tmdbId": 920_030, "qualityProfileId": profile, "rootFolderPath": movies_path,
             "monitored": true, "minimumAvailability": "released",
             "addOptions": {"searchForMovie": false}},
            {"tmdbId": MOVIE, "qualityProfileId": profile, "rootFolderPath": movies_path}
        ])),
    )
    .await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    spec.check(
        "post",
        "/api/v3/importlist/movie",
        added.status,
        &added.body,
    );
    let titles: Vec<&str> = added
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|movie| movie["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        ["Trendy Heist"],
        "the one in the library is skipped"
    );
}

/// Radarr's metadata consumers are the movies' own (D148).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_metadata_consumers_are_radarrs(pool: PgPool) {
    let app = app(pool.clone(), None);
    let spec = Spec::load();
    let schema = send(&app, "GET", "/api/v3/metadata/schema", None).await;
    spec.check(
        "get",
        "/api/v3/metadata/schema",
        schema.status,
        &schema.body,
    );
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["implementationName"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["Emby (Legacy)", "Kodi (XBMC) / Emby", "Roksbox", "WDTV"]
    );
    let kodi = &schema.body[1];
    assert_eq!(
        kodi["infoLink"],
        "https://wiki.servarr.com/radarr/supported#xbmcmetadata"
    );
    let fields: Vec<(&str, &str)> = kodi["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| {
            (
                field["name"].as_str().unwrap(),
                field["section"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        fields,
        [
            ("movieMetadata", "metadata"),
            ("useMovieNfo", "metadata"),
            ("movieMetadataLanguage", "metadata"),
            ("movieMetadataURL", "metadata"),
            ("addCollectionName", "metadata"),
            ("movieImages", "image"),
        ]
    );
    let language = &kodi["fields"][2];
    assert_eq!(language["value"], 1);
    assert_eq!(
        language["selectOptions"][0],
        json!({"value": -2, "name": "Original", "order": 0, "dividerAfter": true})
    );

    let listed = send(&app, "GET", "/api/v3/metadata", None).await;
    spec.check("get", "/api/v3/metadata", listed.status, &listed.body);
    let consumers = listed.body.as_array().unwrap();
    assert_eq!(consumers.len(), 4, "Radarr's four, seeded");
    assert!(consumers.iter().all(|consumer| consumer["enable"] == false));
    let emby = consumers
        .iter()
        .find(|consumer| consumer["implementation"] == "MediaBrowserMetadata")
        .unwrap();
    assert_eq!(
        emby["message"],
        json!({"message": "Media Browser metadata is deprecated, support will be removed completely in v6.",
               "type": "warning"})
    );
    let mut kodi = consumers
        .iter()
        .find(|consumer| consumer["implementation"] == "XbmcMetadata")
        .unwrap()
        .clone();
    assert!(kodi.get("message").is_none());
    let kodi_id = kodi["id"].as_i64().unwrap();
    kodi["enable"] = json!(true);
    for field in kodi["fields"].as_array_mut().unwrap() {
        if field["name"] == "useMovieNfo" {
            field["value"] = json!(true);
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/metadata/{kodi_id}"),
        Some(kodi),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v3/metadata/{id}", saved.status, &saved.body);
    let shown = send(&app, "GET", &format!("/api/v3/metadata/{kodi_id}"), None).await;
    assert_eq!(shown.body["enable"], true);
    assert_eq!(shown.body["fields"][1]["value"], true);

    // The shows' consumers are apart: still off, with Sonarr's fields.
    let shows = send(&app, "GET", "/api/v5/metadata", None).await;
    let show_kodi = shows
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|consumer| consumer["implementation"] == "XbmcMetadata")
        .unwrap();
    assert_eq!(show_kodi["enable"], false);
    assert_eq!(show_kodi["fields"][0]["name"], "seriesMetadata");
    assert!(show_kodi["fields"][0].get("section").is_none());
    let show_id = show_kodi["id"].as_i64().unwrap();
    let wrong = send(&app, "GET", &format!("/api/v3/metadata/{show_id}"), None).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
    let wrong = send(&app, "GET", &format!("/api/v5/metadata/{kodi_id}"), None).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_indexer_options_share_the_shows_and_add_radarrs(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool, None);
    let config = send(&app, "GET", "/api/v3/config/indexer", None).await;
    spec.check("get", "/api/v3/config/indexer", config.status, &config.body);
    assert_eq!(
        config.body,
        json!({
            "id": 1, "minimumAge": 0, "maximumSize": 0, "retention": 0,
            "rssSyncInterval": 15, "preferIndexerFlags": false, "availabilityDelay": 0,
            "allowHardcodedSubs": false, "whitelistedHardcodedSubs": "",
        })
    );
    let mut changed = config.body.clone();
    changed["retention"] = json!(1500);
    changed["availabilityDelay"] = json!(-2);
    changed["allowHardcodedSubs"] = json!(true);
    changed["whitelistedHardcodedSubs"] = json!("eng,fr");
    let saved = send(
        &app,
        "PUT",
        "/api/v3/config/indexer/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED);
    spec.check(
        "put",
        "/api/v3/config/indexer/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body, changed);
    let again = send(&app, "GET", "/api/v3/config/indexer/1", None).await;
    assert_eq!(again.body, changed);
    let shows = send(&app, "GET", "/api/v5/settings/indexer", None).await;
    assert_eq!(shows.body["retention"], 1500, "the shows share it");

    let mut wrong = changed;
    wrong["rssSyncInterval"] = json!(5);
    wrong["minimumAge"] = json!(-1);
    let refused = send(&app, "PUT", "/api/v3/config/indexer/1", Some(wrong)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let properties: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(properties, ["MinimumAge", "RssSyncInterval"]);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_naming_is_radarrs(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool, None);

    let config = send(&app, "GET", "/api/v3/config/naming", None).await;
    spec.check("get", "/api/v3/config/naming", config.status, &config.body);
    assert_eq!(
        config.body,
        json!({"id": 1, "renameMovies": false, "replaceIllegalCharacters": true,
               "colonReplacementFormat": "smart",
               "standardMovieFormat": "{Movie Title} ({Release Year}) {Quality Full}",
               "movieFolderFormat": "{Movie Title} ({Release Year})"})
    );
    let by_id = send(&app, "GET", "/api/v3/config/naming/1", None).await;
    spec.check(
        "get",
        "/api/v3/config/naming/{id}",
        by_id.status,
        &by_id.body,
    );
    assert_eq!(by_id.body, config.body);

    // The saved settings' examples, from Radarr's sample movie: renaming is
    // off, so the file keeps its scene name.
    let examples = send(&app, "GET", "/api/v3/config/naming/examples", None).await;
    spec.check(
        "get",
        "/api/v3/config/naming/examples",
        examples.status,
        &examples.body,
    );
    assert_eq!(
        examples.body,
        json!({"movieExample": "The.Movie.Title.2010.1080p.BluRay.DTS.x264-EVOLVE",
               "movieFolderExample": "The Movie - Title (2010)"})
    );
    let asked = send(
        &app,
        "GET",
        "/api/v3/config/naming/examples?id=1&renameMovies=true&replaceIllegalCharacters=true\
         &colonReplacementFormat=dash&standardMovieFormat=%7BMovie.Title%7D.%7BRelease.Year%7D\
         %7B.Edition.Tags%7D.%7BQuality.Title%7D-%7BRelease%20Group%7D\
         &movieFolderFormat=%7BMovie%20CleanTitle%7D%20%7Bimdb-%7BImdbId%7D%7D",
        None,
    )
    .await;
    assert_eq!(
        asked.body,
        json!({"movieExample": "The.Movie-.Title.2010.Ultimate.Extended.Edition.Bluray-1080p-EVOLVE",
               "movieFolderExample": "The Movie Title {imdb-tt0066921}"})
    );

    let mut wanted = config.body.clone();
    wanted["renameMovies"] = json!(true);
    wanted["colonReplacementFormat"] = json!("spaceDashSpace");
    wanted["standardMovieFormat"] =
        json!("{Movie Title} ({Release Year}) {Edition Tags} {Quality Full}");
    let saved = send(&app, "PUT", "/api/v3/config/naming/1", Some(wanted.clone())).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/naming/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body, wanted);
    let numbered = send(
        &app,
        "PUT",
        "/api/v3/config/naming/1",
        Some(
            json!({"renameMovies": true, "replaceIllegalCharacters": true,
                    "colonReplacementFormat": 1,
                    "standardMovieFormat": "{Movie Title} {Release Year}",
                    "movieFolderFormat": "{Movie Title}"}),
        ),
    )
    .await;
    assert_eq!(numbered.body["colonReplacementFormat"], "dash");

    // Radarr's rules: each property's, every one that fails.
    let refused = send(
        &app,
        "PUT",
        "/api/v3/config/naming/1",
        Some(
            json!({"renameMovies": true, "colonReplacementFormat": "smart",
                    "standardMovieFormat": "{Movie Title}",
                    "movieFolderFormat": "{Quality Full}"}),
        ),
    )
    .await;
    // Radarr's spec lists no 400 here; the body is its failure list.
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let failures: Vec<(&str, &str)> = refused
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
        failures,
        [
            (
                "StandardMovieFormat",
                "Must contain either movie title and release year OR Original Title/Filename"
            ),
            (
                "MovieFolderFormat",
                "Must not contain deprecated tokens derived from file properties: {Quality Full}"
            ),
            ("MovieFolderFormat", "Must contain movie title"),
        ]
    );
    let unknown = send(
        &app,
        "PUT",
        "/api/v3/config/naming/1",
        Some(json!({"colonReplacementFormat": "custom",
                    "standardMovieFormat": "{Movie Title} {Release Year}",
                    "movieFolderFormat": "{Movie Title}"})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    let kept = send(&app, "GET", "/api/v3/config/naming", None).await;
    assert_eq!(kept.body["colonReplacementFormat"], "dash");
    assert_eq!(
        kept.body["standardMovieFormat"],
        "{Movie Title} {Release Year}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_files_are_shown_edited_and_deleted(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeTmdb::start().await;
    fake.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&fake)));
    let movies_folder = tempfile::tempdir().unwrap();
    let movies_path = movies_folder.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    // The folder format names the folder of a movie added without a path.
    let naming = send(
        &app,
        "PUT",
        "/api/v3/config/naming/1",
        Some(
            json!({"renameMovies": true, "replaceIllegalCharacters": true,
                    "colonReplacementFormat": "smart",
                    "standardMovieFormat": "{Movie Title} ({Release Year}) {Quality Full}",
                    "movieFolderFormat": "{Movie Title} ({Release Year}) {tmdb-{TmdbId}}"}),
        ),
    )
    .await;
    assert_eq!(naming.status, StatusCode::ACCEPTED, "{}", naming.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    let movie_path = format!("{movies_path}/Possible Heist (2021) {{tmdb-{MOVIE}}}");
    assert_eq!(added.body["path"], movie_path.as_str());
    assert_eq!(added.body["hasFile"], false);

    let missing = send(&app, "GET", "/api/v3/moviefile", None).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    let none = send(
        &app,
        "GET",
        &format!("/api/v3/moviefile?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(none.body, json!([]));

    // A file on disk and its record, as an import leaves them.
    std::fs::create_dir_all(&movie_path).unwrap();
    let name = "Possible Heist (2021) Bluray-1080p.mkv";
    std::fs::write(format!("{movie_path}/{name}"), b"movie").unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let file_id = denkeeper_db::movies::NewMovieFile {
        movie_id: i32::try_from(movie_id).unwrap(),
        relative_path: name.to_owned(),
        size: 5,
        scene_name: Some("Possible.Heist.2021.1080p.BluRay.x264-GRP".to_owned()),
        release_group: Some("GRP".to_owned()),
        edition: None,
        original_file_path: Some("Possible.Heist.2021.1080p.BluRay.x264-GRP.mkv".to_owned()),
        indexer_flags: 1,
        indexer: None,
        quality_id: 7,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);

    let listed = send(
        &app,
        "GET",
        &format!("/api/v3/moviefile?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK);
    spec.check("get", "/api/v3/moviefile", listed.status, &listed.body);
    let file = &listed.body[0];
    assert_eq!(file["id"], file_id);
    assert_eq!(file["path"], format!("{movie_path}/{name}").as_str());
    assert_eq!(file["quality"]["quality"]["name"], "Bluray-1080p");
    assert_eq!(file["languages"], json!([{"id": 1, "name": "English"}]));
    assert_eq!(file["indexerFlags"], 1);
    assert!(file.get("edition").is_none(), "nulls are left out");
    let by_ids = send(
        &app,
        "GET",
        &format!("/api/v3/moviefile?movieFileIds={file_id}"),
        None,
    )
    .await;
    assert_eq!(by_ids.body, listed.body);
    let one = send(&app, "GET", &format!("/api/v3/moviefile/{file_id}"), None).await;
    spec.check("get", "/api/v3/moviefile/{id}", one.status, &one.body);
    assert_eq!(&one.body, file);
    let gone = send(&app, "GET", "/api/v3/moviefile/999", None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    // The automatic searches: no longer missing; its Bluray-1080p meets
    // the HD-1080p profile's cutoff.
    let searched = |name: &'static str| {
        let pool = pool.clone();
        async move {
            let command = command(name, json!({}));
            let found = if name == "MissingMoviesSearch" {
                denkeeper_server::movie_search::movie_search_commands::missing_movies_search(
                    &pool, &command,
                )
                .await
            } else {
                denkeeper_server::movie_search::movie_search_commands::cutoff_unmet_movies_search(
                    &pool, &command,
                )
                .await
            };
            found.unwrap().unwrap()
        }
    };
    assert!(
        searched("MissingMoviesSearch")
            .await
            .starts_with("Completed search for 0 movies.")
    );
    assert!(
        searched("CutoffUnmetMoviesSearch")
            .await
            .starts_with("Completed search for 0 movies.")
    );

    // Its releases are judged against it: the upgrade specifications read
    // its quality and its formats' score.
    let judged = denkeeper_server::movie_search::movie_release_search::load_movie(
        &pool,
        i32::try_from(movie_id).unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    let judged_file = judged.judge.file.unwrap();
    assert_eq!(judged_file.quality.quality.id, 7);
    assert_eq!(judged_file.release_group.as_deref(), Some("GRP"));

    // The movie shows its file.
    let movie = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    spec.check("get", "/api/v3/movie/{id}", movie.status, &movie.body);
    assert_eq!(movie.body["hasFile"], true);
    assert_eq!(movie.body["movieFileId"], file_id);
    assert_eq!(movie.body["sizeOnDisk"], 5);
    assert_eq!(&movie.body["movieFile"], file);
    assert_eq!(
        movie.body["statistics"],
        json!({"movieFileCount": 1, "sizeOnDisk": 5, "releaseGroups": ["GRP"]})
    );

    // One file's edit: what Radarr sets, a scene name only when it is one.
    let mut edited = file.clone();
    edited["quality"] =
        json!({"quality": {"id": 4}, "revision": {"version": 2, "real": 0, "isRepack": false}});
    edited["edition"] = json!("Director's Cut");
    edited["sceneName"] = json!("not a scene name");
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/moviefile/{file_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v3/moviefile/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["quality"]["quality"]["name"], "HDTV-720p");
    assert_eq!(saved.body["quality"]["revision"]["version"], 2);
    assert_eq!(saved.body["edition"], "Director's Cut");
    assert_eq!(
        saved.body["sceneName"],
        "Possible.Heist.2021.1080p.BluRay.x264-GRP"
    );
    // HDTV-720p is below it: upgrades are off in Radarr's default
    // profiles, so the cutoff is the first allowed quality, HDTV-1080p.
    assert!(
        searched("CutoffUnmetMoviesSearch")
            .await
            .starts_with("Completed search for 1 movies.")
    );

    // The editors: only what is sent; never Any or Original.
    let editor = send(
        &app,
        "PUT",
        "/api/v3/moviefile/editor",
        Some(json!({"movieFileIds": [file_id], "releaseGroup": "OTHER",
                    "languages": [{"id": -2}, {"id": 4}]})),
    )
    .await;
    assert_eq!(editor.status, StatusCode::OK, "{}", editor.body);
    spec.check(
        "put",
        "/api/v3/moviefile/editor",
        editor.status,
        &editor.body,
    );
    assert_eq!(editor.body[0]["releaseGroup"], "OTHER");
    assert_eq!(
        editor.body[0]["languages"],
        json!([{"id": 4, "name": "German"}])
    );
    assert_eq!(editor.body[0]["edition"], "Director's Cut");
    let bulk = send(
        &app,
        "PUT",
        "/api/v3/moviefile/bulk",
        Some(json!([{"id": file_id, "indexerFlags": 0, "edition": "IMAX"}, {"id": 999}])),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v3/moviefile/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body.as_array().unwrap().len(), 1);
    assert_eq!(bulk.body[0]["indexerFlags"], 0);
    assert_eq!(bulk.body[0]["edition"], "IMAX");
    assert_eq!(bulk.body[0]["releaseGroup"], "OTHER");
    // An unknown language is refused, not stored as none.
    for (uri, body) in [
        (
            "/api/v3/moviefile/bulk",
            json!([{"id": file_id, "languages": [{"id": 9999}]}]),
        ),
        (
            "/api/v3/moviefile/editor",
            json!({"movieFileIds": [file_id], "languages": [{"id": 4}, {"id": 9999}]}),
        ),
    ] {
        let refused = send(&app, "PUT", uri, Some(body)).await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{uri}: {}",
            refused.body
        );
    }
    let mut unknown = bulk.body[0].clone();
    unknown["languages"] = json!([{"id": 9999, "name": "Klingon"}]);
    let refused = send(
        &app,
        "PUT",
        &format!("/api/v3/moviefile/{file_id}"),
        Some(unknown),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let kept = send(&app, "GET", &format!("/api/v3/moviefile/{file_id}"), None).await;
    assert_eq!(
        kept.body["languages"],
        json!([{"id": 4, "name": "German"}]),
        "{}",
        kept.body
    );

    // Deleting: refused with no ids; the file goes from disk and from the
    // movie, with Radarr's history row.
    let empty = send(
        &app,
        "DELETE",
        "/api/v3/moviefile/bulk",
        Some(json!({"movieFileIds": []})),
    )
    .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    // Radarr's own "unmonitor deleted movies" (D171), not the shows'.
    let before = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(before.body["monitored"], true);
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"autoUnmonitorPreviouslyDownloadedMovies": true}),
    )
    .await
    .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/moviefile/{file_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert!(!std::path::Path::new(&format!("{movie_path}/{name}")).exists());
    let movie = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(movie.body["hasFile"], false);
    assert_eq!(movie.body["monitored"], false, "unmonitored on delete");
    assert!(movie.body.get("movieFile").is_none());
    let history = send(
        &app,
        "GET",
        &format!("/api/v3/history/movie?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(history.body[0]["eventType"], "movieFileDeleted");
    assert_eq!(
        history.body[0]["sourceTitle"],
        format!("{movie_path}/{name}").as_str()
    );
    assert_eq!(history.body[0]["data"]["reason"], "Manual");
    assert_eq!(history.body[0]["data"]["releaseGroup"], "OTHER");
    let again = send(
        &app,
        "DELETE",
        &format!("/api/v3/moviefile/{file_id}"),
        None,
    )
    .await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);

    // A record whose movie's root folder is gone stays.
    let mut connection = pool.acquire().await.unwrap();
    let second = denkeeper_db::movies::NewMovieFile {
        movie_id: i32::try_from(movie_id).unwrap(),
        relative_path: name.to_owned(),
        size: 5,
        scene_name: None,
        release_group: None,
        edition: None,
        original_file_path: None,
        indexer_flags: 0,
        indexer: None,
        quality_id: 7,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    drop(movies_folder);
    let refused = send(
        &app,
        "DELETE",
        "/api/v3/moviefile/bulk",
        Some(json!({"movieFileIds": [second]})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    let kept = send(&app, "GET", &format!("/api/v3/moviefile/{second}"), None).await;
    assert_eq!(kept.status, StatusCode::OK);
}

/// Radarr's script import (D96): the media management settings' script
/// runs for an imported movie file with Radarr's environment; the file it
/// placed is renamed when it asks and recorded, the extra file it named
/// follows the file's name, `[PreventExtraImport]` keeps the download's
/// extras out, and a script that fails blocks the import.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_import_script_places_the_file_and_can_refuse(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    use denkeeper_server::import::movie_import_download::process_movie_imports;

    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    sqlx::query("UPDATE movie_naming_config SET rename_movies = true")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        r#"UPDATE general_config SET settings = '{"applicationUrl": "https://movies.example"}'"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();

    // The script refuses WEB-DLs; otherwise it copies the file in under
    // its own name with a subtitle, and asks for the naming settings'.
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("import.sh");
    let seen = scripts.path().join("seen.txt");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$1\" in *WEB-DL*) echo refused; exit 3;; esac\n\
             env | grep ^Radarr_ | sort > '{seen}'\n\
             folder=\"$(dirname \"$2\")\"\n\
             mkdir -p \"$folder\" && cp \"$1\" \"$folder/scripted.mkv\"\n\
             subtitle=\"$folder/$(basename \"$1\" .mkv).en.srt\"\n\
             echo subtitle > \"$subtitle\"\n\
             echo \"[MediaFile] $folder/scripted.mkv\"\n\
             echo \"[ExtraFile] $subtitle\"\n\
             echo '[PreventExtraImport]'\necho '[MoveStatus] RenameRequested'\n",
            seen = seen.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Saved through Radarr's resource, which has the shared fields.
    let spec = Spec::load();
    let mut media = send(&app, "GET", "/api/v3/config/mediamanagement", None)
        .await
        .body;
    assert_eq!(media["useScriptImport"], false, "off by default: {media}");
    media["useScriptImport"] = json!(true);
    media["scriptImportPath"] = json!(script.to_string_lossy());
    media["importExtraFiles"] = json!(true);
    media["extraFileExtensions"] = json!("srt, nfo");
    let saved = send(&app, "PUT", "/api/v3/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/mediamanagement/{id}",
        saved.status,
        &saved.body,
    );
    let again = send(&app, "GET", "/api/v3/config/mediamanagement", None).await;
    assert_eq!(again.body["useScriptImport"], true, "{}", again.body);
    assert_eq!(
        again.body["scriptImportPath"],
        script.to_string_lossy().as_ref(),
        "{}",
        again.body
    );

    let finish = |title: &'static str| {
        let pool = pool.clone();
        let folder = watch_folder.path().join(title);
        async move {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(format!("{title}.mkv")), vec![7_u8; 2048]).unwrap();
            std::fs::write(folder.join(format!("{title}.nfo")), b"nfo").unwrap();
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
    let state = |tracked_id: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, Value)>(
                "SELECT state, status_messages FROM tracked_downloads WHERE id = $1",
            )
            .bind(tracked_id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let import = || {
        let pool = pool.clone();
        async move { process_movie_imports(&pool, client_id).await.unwrap() }
    };

    // A script that fails blocks the import with its exit code.
    let web = "Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-GRP";
    let (tracked_id, folder) = finish(web).await;
    assert_eq!(import().await, 0, "nothing imported");
    let (blocked, messages) = state(tracked_id).await;
    assert_eq!(blocked, "importBlocked", "{messages}");
    assert!(
        messages
            .to_string()
            .contains("Script exited with non-zero exit code: 3"),
        "{messages}"
    );
    assert!(folder.join(format!("{web}.mkv")).exists(), "left in place");
    assert!(!seen.exists(), "the script stopped first");
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["hasFile"], false, "{}", shown.body);

    // The script's file, renamed by the naming settings and recorded.
    let bluray = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    let (tracked_id, folder) = finish(bluray).await;
    assert_eq!(import().await, 1, "the Bluray imported");
    let (imported, messages) = state(tracked_id).await;
    assert_eq!(imported, "imported", "{messages}");
    let named = "Possible Heist (2021) Bluray-1080p.mkv";
    assert!(movie_folder.join(named).is_file(), "named by the settings");
    assert!(
        !movie_folder.join("scripted.mkv").exists(),
        "the script's name is gone"
    );
    assert!(
        folder.join(format!("{bluray}.mkv")).exists(),
        "the script copied it; the source is the script's to remove"
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["hasFile"], true, "{}", shown.body);
    assert_eq!(
        shown.body["movieFile"]["relativePath"], named,
        "{}",
        shown.body
    );
    let seen = std::fs::read_to_string(&seen).unwrap();
    let source = folder.join(format!("{bluray}.mkv"));
    for line in [
        format!("Radarr_SourcePath={}", source.display()),
        format!(
            "Radarr_DestinationPath={}",
            movie_folder.join(named).display()
        ),
        format!("Radarr_Movie_Id={movie_id}"),
        format!("Radarr_Movie_TmdbId={MOVIE}"),
        format!("Radarr_MovieFile_RelativePath={named}"),
        "Radarr_InstanceName=Denkeeper".to_owned(),
        "Radarr_ApplicationUrl=https://movies.example".to_owned(),
        "Radarr_TransferMode=Move".to_owned(),
        "Radarr_Movie_Title=Possible Heist".to_owned(),
        "Radarr_Movie_Year=2021".to_owned(),
        "Radarr_Movie_ImdbId=tt9100010".to_owned(),
        "Radarr_Movie_OriginalLanguage=eng".to_owned(),
        "Radarr_Movie_Genres=Crime".to_owned(),
        "Radarr_MovieFile_Id=0".to_owned(),
        "Radarr_MovieFile_Quality=Bluray-1080p".to_owned(),
        "Radarr_MovieFile_ReleaseGroup=GRP".to_owned(),
        "Radarr_Download_Client=Film drop".to_owned(),
        "Radarr_Download_Client_Type=UsenetBlackhole".to_owned(),
    ] {
        assert!(seen.lines().any(|seen| seen == line), "{line} in {seen}");
    }
    assert!(
        !seen.contains("Radarr_DeletedPaths="),
        "no file replaced: {seen}"
    );

    // The script's subtitle follows the file's name; the download's .nfo
    // stays out.
    let extras = send(
        &app,
        "GET",
        &format!("/api/v3/extrafile?movieId={movie_id}"),
        None,
    )
    .await;
    spec.check("get", "/api/v3/extrafile", extras.status, &extras.body);
    let extras = extras.body.as_array().unwrap().clone();
    assert_eq!(extras.len(), 1, "{extras:?}");
    assert_eq!(extras[0]["type"], "subtitle", "{extras:?}");
    let subtitle = extras[0]["relativePath"].as_str().unwrap();
    assert!(
        subtitle.starts_with("Possible Heist (2021) Bluray-1080p.") && subtitle.ends_with(".srt"),
        "{subtitle}"
    );
    assert!(movie_folder.join(subtitle).is_file(), "{subtitle} on disk");
    assert!(
        !movie_folder.join(format!("{bluray}.en.srt")).exists(),
        "moved after the file"
    );
    assert!(
        !movie_folder
            .join("Possible Heist (2021) Bluray-1080p.nfo")
            .exists(),
        "[PreventExtraImport]"
    );
}

/// Radarr's completed download handling (D142): a finished download's
/// movie file is named by the naming settings and moved in; a better one
/// replaces it, a worse one is skipped and the download still leaves the
/// queue (D8).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn finished_movie_downloads_are_imported(pool: PgPool) {
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    sqlx::query("UPDATE movie_naming_config SET rename_movies = true")
        .execute(&pool)
        .await
        .unwrap();

    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    // Extras come in with the movie file (D146).
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["importExtraFiles"] = json!(true);
    settings["extraFileExtensions"] = json!("srt, nfo");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let extras = |movie_id: i64| {
        let app = app.clone();
        async move {
            let listed = send(
                &app,
                "GET",
                &format!("/api/v3/extrafile?movieId={movie_id}"),
                None,
            )
            .await;
            Spec::load().check("get", "/api/v3/extrafile", listed.status, &listed.body);
            listed.body
        }
    };
    // A download in the watch folder, tracked by the poll, then finished.
    let finish = |title: &'static str| {
        let pool = pool.clone();
        let folder = watch_folder.path().join(title);
        async move {
            std::fs::create_dir_all(folder.join("Sample")).unwrap();
            std::fs::write(folder.join(format!("{title}.mkv")), vec![7_u8; 2048]).unwrap();
            std::fs::write(folder.join("Sample").join("sample.mkv"), b"s").unwrap();
            denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
                .await
                .unwrap();
            let (tracked_id, download_id): (i32, String) = sqlx::query_as(
                "UPDATE tracked_downloads SET state = 'importPending' WHERE title = $1
                 RETURNING id, download_id",
            )
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap();
            (tracked_id, download_id, folder)
        }
    };
    let state = |tracked_id: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT state FROM tracked_downloads WHERE id = $1")
                .bind(tracked_id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };

    let web = "Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-GRP";
    let (tracked_id, download_id, folder) = finish(web).await;
    std::fs::write(folder.join(format!("{web}.en.srt")), b"subtitle").unwrap();
    std::fs::write(folder.join(format!("{web}.nfo")), b"nfo").unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::NewMovieHistory {
        movie_id: i32::try_from(movie_id).unwrap(),
        event_type: MovieHistoryEvent::Grabbed,
        quality_id: 3,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        source_title: web.to_owned(),
        download_id: Some(download_id.clone()),
        languages: vec![1],
        data: json!({"indexer": "Usenet films", "indexerFlags": "G_Freeleech"}),
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    // D181: a database error on one download is shown on it and tried
    // again at the next poll, not the whole poll's failure.
    for statement in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'refused for the test'; END $$",
        "CREATE TRIGGER refuse BEFORE INSERT ON movie_files \
         FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    let imported =
        denkeeper_server::import::movie_import_download::process_movie_imports(&pool, client_id)
            .await
            .unwrap();
    assert_eq!(imported, 0);
    assert_eq!(state(tracked_id).await, "importPending");
    let shown: String =
        sqlx::query_scalar("SELECT status_messages::text FROM tracked_downloads WHERE id = $1")
            .bind(tracked_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(shown.contains("Import failed"), "{shown}");
    assert!(folder.join(format!("{web}.mkv")).exists(), "left in place");
    sqlx::query("DROP TRIGGER refuse ON movie_files")
        .execute(&pool)
        .await
        .unwrap();

    let imported =
        denkeeper_server::import::movie_import_download::process_movie_imports(&pool, client_id)
            .await
            .unwrap();
    assert_eq!(imported, 1);
    assert_eq!(state(tracked_id).await, "imported");
    let first = movie_folder.join("Possible Heist (2021) WEBDL-1080p.mkv");
    assert!(first.exists(), "{}", first.display());
    assert!(
        !folder.join(format!("{web}.mkv")).exists(),
        "a usenet download's file is moved"
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["hasFile"], true, "{}", shown.body);
    let file = &shown.body["movieFile"];
    assert_eq!(file["quality"]["quality"]["name"], "WEBDL-1080p");
    assert_eq!(
        file["relativePath"],
        "Possible Heist (2021) WEBDL-1080p.mkv"
    );
    assert_eq!(file["sceneName"], web);
    assert_eq!(file["releaseGroup"], "GRP");
    assert_eq!(file["indexerFlags"], 1);
    assert_eq!(file["originalFilePath"], format!("{web}/{web}.mkv"));
    // The grab's indexer is kept on the file (D191).
    let indexer: Option<String> = sqlx::query_scalar("SELECT indexer FROM movie_files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(indexer.as_deref(), Some("Usenet films"));
    let history: (String, Value) = sqlx::query_as(
        "SELECT source_title, data FROM movie_history
         WHERE event_type = 'downloadFolderImported'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(history.0, web);
    assert_eq!(history.1["importedPath"], first.to_string_lossy().as_ref());
    assert_eq!(history.1["downloadClientName"], "Film drop");
    assert_eq!(history.1["indexerFlags"], "G_Freeleech");
    let files: Vec<(String, String, Option<i32>)> = sqlx::query_as(
        "SELECT relative_path, state, movie_file_id FROM download_files
         WHERE tracked_download_id = $1",
    )
    .bind(tracked_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        files.len(),
        1,
        "the sample's folder isn't listed: {files:?}"
    );
    assert_eq!(files[0].1, "imported");
    assert_eq!(
        files[0].2.map(i64::from),
        file["id"].as_i64(),
        "the download's file row names the movie file"
    );
    let listed = extras(movie_id).await;
    assert_eq!(
        listed,
        json!([{"id": listed[0]["id"], "movieId": movie_id, "movieFileId": file["id"],
                "relativePath": "Possible Heist (2021) WEBDL-1080p.en.srt",
                "extension": ".srt", "languageTags": [], "type": "subtitle"},
               {"id": listed[1]["id"], "movieId": movie_id, "movieFileId": file["id"],
                "relativePath": "Possible Heist (2021) WEBDL-1080p.nfo",
                "extension": ".nfo", "type": "other"}])
    );
    assert!(
        movie_folder
            .join("Possible Heist (2021) WEBDL-1080p.en.srt")
            .exists()
    );

    // A Bluray replaces it: the old file's record goes with an Upgrade.
    let bluray = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    let (tracked_id, _, folder) = finish(bluray).await;
    std::fs::write(folder.join(format!("{bluray}.en.forced.srt")), b"forced").unwrap();
    denkeeper_server::import::movie_import_download::process_movie_imports(&pool, client_id)
        .await
        .unwrap();
    assert_eq!(state(tracked_id).await, "imported");
    assert!(!first.exists(), "the replaced file is gone");
    assert!(
        movie_folder
            .join("Possible Heist (2021) Bluray-1080p.mkv")
            .exists()
    );
    let deleted: String = sqlx::query_scalar(
        "SELECT data->>'reason' FROM movie_history WHERE event_type = 'movieFileDeleted'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(deleted, "Upgrade");
    assert!(
        !movie_folder
            .join("Possible Heist (2021) WEBDL-1080p.en.srt")
            .exists(),
        "the replaced file's extras go with it"
    );
    let listed = extras(movie_id).await;
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(
        listed[0]["relativePath"],
        "Possible Heist (2021) Bluray-1080p.en.forced.srt"
    );
    assert_eq!(listed[0]["languageTags"], json!(["forced"]));

    // A worse one is skipped, and the download leaves the queue all the same.
    let worse = "Possible.Heist.2021.1080p.HDTV.x264-GRP";
    let (tracked_id, _, folder) = finish(worse).await;
    denkeeper_server::import::movie_import_download::process_movie_imports(&pool, client_id)
        .await
        .unwrap();
    assert_eq!(state(tracked_id).await, "imported");
    assert!(folder.join(format!("{worse}.mkv")).exists(), "left alone");
    let reasons: Vec<String> =
        sqlx::query_scalar("SELECT reasons FROM download_files WHERE tracked_download_id = $1")
            .bind(tracked_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        reasons,
        [
            "Not an upgrade for existing movie file. Existing quality: Bluray-1080p. New Quality HDTV-1080p."
        ]
    );

    // Renaming (D143): a new format, previewed, then each command.
    let spec = Spec::load();
    sqlx::query(
        "UPDATE movie_naming_config SET standard_movie_format = '{Movie Title} [{Quality Title}]'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let none = send(&app, "GET", "/api/v3/rename", None).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let previews = send(
        &app,
        "GET",
        &format!("/api/v3/rename?movieId={movie_id}&movieId=999"),
        None,
    )
    .await;
    spec.check("get", "/api/v3/rename", previews.status, &previews.body);
    let file_id = previews.body[0]["movieFileId"].as_i64().unwrap();
    assert_eq!(
        previews.body,
        json!([{"id": 0, "movieId": movie_id, "movieFileId": file_id,
                "existingPath": "Possible Heist (2021) Bluray-1080p.mkv",
                "newPath": "Possible Heist [Bluray-1080p].mkv"}])
    );
    let registry = denkeeper_server::commands::registry(pool.clone(), None, None);
    let message = registry
        .get("RenameFiles")
        .unwrap()
        .start(command(
            "RenameFiles",
            json!({"movieId": movie_id, "files": [file_id]}),
        ))
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("1 selected movie files renamed for Possible Heist")
    );
    assert!(
        movie_folder
            .join("Possible Heist [Bluray-1080p].mkv")
            .exists()
    );
    assert!(
        movie_folder
            .join("Possible Heist [Bluray-1080p].en.forced.srt")
            .exists(),
        "the extras follow a rename"
    );
    let renamed: (String, Value) = sqlx::query_as(
        "SELECT source_title, data FROM movie_history WHERE event_type = 'movieFileRenamed'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        renamed.1["relativePath"], "Possible Heist [Bluray-1080p].mkv",
        "{renamed:?}"
    );
    assert_eq!(
        renamed.1["sourceRelativePath"],
        "Possible Heist (2021) Bluray-1080p.mkv"
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(
        shown.body["movieFile"]["relativePath"],
        "Possible Heist [Bluray-1080p].mkv"
    );
    sqlx::query("UPDATE movie_naming_config SET standard_movie_format = '{Movie.Title}'")
        .execute(&pool)
        .await
        .unwrap();
    let message = registry
        .get("RenameMovie")
        .unwrap()
        .start(command("RenameMovie", json!({"movieIds": [movie_id]})))
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("1 movie files renamed for Possible Heist")
    );
    assert!(movie_folder.join("Possible.Heist.mkv").exists());
    assert_eq!(
        extras(movie_id).await[0]["relativePath"],
        "Possible.Heist.en.forced.srt"
    );
    let previews = send(
        &app,
        "GET",
        &format!("/api/v3/rename?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(previews.body, json!([]), "nothing left to rename");

    // RescanMovie (D144): a size change is recorded, a vanished file's
    // record goes, and a file put in the folder by hand becomes the movie's.
    let rescan = |body: Value| {
        let registry = &registry;
        async move {
            registry
                .get("RescanMovie")
                .unwrap()
                .start(command("RescanMovie", body))
                .await
                .unwrap()
        }
    };
    std::fs::write(movie_folder.join("Possible.Heist.mkv"), vec![7_u8; 4096]).unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 0 removed")
    );
    let size: i64 = sqlx::query_scalar("SELECT size FROM movie_files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(size, 4096);
    std::fs::remove_file(movie_folder.join("Possible.Heist.mkv")).unwrap();
    assert_eq!(
        rescan(json!({})).await.as_deref(),
        Some("0 file(s) found, 1 removed")
    );
    let missing: String = sqlx::query_scalar(
        "SELECT data->>'reason' FROM movie_history WHERE event_type = 'movieFileDeleted'
         ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, "MissingFromDisk");
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["hasFile"], false, "{}", shown.body);
    // Radarr's `ExtraFileService` on `MovieFileDeletedEvent`: the gone
    // file's subtitle goes with it (no recycle bin: deleted).
    let subtitle = movie_folder.join("Possible.Heist.en.forced.srt");
    assert!(
        !subtitle.exists(),
        "the missing file's extra is recycled with it"
    );
    // One put back by hand, to be found beside the next file.
    std::fs::write(&subtitle, b"forced").unwrap();
    let by_hand = movie_folder.join("Possible.Heist.2021.720p.BluRay.x264-HAND.mkv");
    std::fs::write(&by_hand, vec![7_u8; 1024]).unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("1 file(s) found, 0 removed")
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    let file = &shown.body["movieFile"];
    assert_eq!(file["quality"]["quality"]["name"], "Bluray-720p", "{file}");
    assert_eq!(
        file["relativePath"],
        "Possible.Heist.2021.720p.BluRay.x264-HAND.mkv"
    );
    assert_eq!(file["releaseGroup"], "HAND");
    // The scan gives the found file the subtitles beside it (D146).
    let listed = extras(movie_id).await;
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed[0]["relativePath"], "Possible.Heist.en.forced.srt");
    assert_eq!(listed[0]["movieFileId"], file["id"]);
    assert!(by_hand.exists(), "a file found in place stays put");
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 0 removed"),
        "known now"
    );
    // D182: a second copy as good isn't recorded (the movie has one
    // file); the scan of every movie goes on. A better one replaces the
    // record, and the old file stays on disk.
    let twin = movie_folder.join("Possible.Heist.2021.720p.BluRay.x264-TWIN.mkv");
    std::fs::write(&twin, vec![7_u8; 2048]).unwrap();
    assert_eq!(
        rescan(json!({})).await.as_deref(),
        Some("0 file(s) found, 0 removed"),
        "the recorded one kept"
    );
    let better = movie_folder.join("Possible.Heist.2021.1080p.BluRay.x264-BIG.mkv");
    std::fs::write(&better, vec![7_u8; 1024]).unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("1 file(s) found, 0 removed")
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(
        shown.body["movieFile"]["relativePath"], "Possible.Heist.2021.1080p.BluRay.x264-BIG.mkv",
        "{}",
        shown.body
    );
    let replaced: String = sqlx::query_scalar(
        "SELECT data->>'reason' FROM movie_history WHERE event_type = 'movieFileDeleted'
         ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(replaced, "ManualOverride");
    assert!(by_hand.exists() && twin.exists(), "files stay put");
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 0 removed"),
        "settled"
    );
    // D186: a file named for one of the movie's versions is never taken
    // as the main file, better or not; without the version it would be.
    let extra = movie_folder.join("Possible.Heist.2021.1080p.BluRay.PROPER.x264-BIG - Extra.mkv");
    std::fs::write(&extra, vec![7_u8; 1024]).unwrap();
    let version = denkeeper_db::movies::add_movie_version(
        &pool,
        i32::try_from(movie_id).unwrap(),
        "extra",
        1,
        true,
    )
    .await
    .unwrap();
    let main_kept = denkeeper_db::movies::movie_files(&pool, None, None)
        .await
        .unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("1 file(s) found, 0 removed"),
        "found as the version's file (20c2)"
    );
    assert_eq!(
        denkeeper_db::movies::movie_files(&pool, None, None)
            .await
            .unwrap(),
        main_kept,
        "not the main's"
    );
    assert_eq!(
        denkeeper_db::movies::delete_movie_version(
            &pool,
            i32::try_from(movie_id).unwrap(),
            version
        )
        .await
        .unwrap(),
        denkeeper_db::movies::MovieVersionDeletion::Deleted
    );
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("1 file(s) found, 0 removed"),
        "with the version gone, the better file is the movie's"
    );
    std::fs::remove_file(&extra).unwrap();
    std::fs::remove_file(&twin).unwrap();
    std::fs::remove_file(&better).unwrap();
    // D186: a download grabbed for a version is imported into the
    // version's own file, named with the version's ending, beside the
    // main one; scans keep it, and drop its record once it's gone.
    rescan(json!({"movieId": movie_id})).await;
    rescan(json!({"movieId": movie_id})).await;
    let main_before = denkeeper_db::movies::movie_files(&pool, None, None)
        .await
        .unwrap();
    let version = denkeeper_db::movies::add_movie_version(
        &pool,
        i32::try_from(movie_id).unwrap(),
        "Extra Cut",
        1,
        true,
    )
    .await
    .unwrap();
    let versioned = "Possible.Heist.2021.720p.BluRay.x264-VER";
    let (version_download, _, version_folder) = finish(versioned).await;
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::link_download_version(&mut connection, version_download, Some(version))
        .await
        .unwrap();
    drop(connection);
    assert_eq!(
        denkeeper_server::import::movie_import_download::process_movie_imports(&pool, client_id)
            .await
            .unwrap(),
        1
    );
    assert_eq!(state(version_download).await, "imported");
    let version_files =
        denkeeper_db::movies::movie_version_files(&pool, &[i32::try_from(movie_id).unwrap()])
            .await
            .unwrap();
    assert_eq!(version_files.len(), 1);
    assert_eq!(version_files[0].version_id, version);
    let version_path = movie_folder.join(&version_files[0].file.relative_path);
    assert!(
        version_files[0]
            .file
            .relative_path
            .ends_with(" - Extra Cut.mkv")
            && version_path.exists(),
        "{}",
        version_files[0].file.relative_path
    );
    assert!(!version_folder.join(format!("{versioned}.mkv")).exists());
    assert_eq!(
        denkeeper_db::movies::movie_files(&pool, None, None)
            .await
            .unwrap(),
        main_before,
        "the main file as it was"
    );
    let imported_rows: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM movie_history WHERE event_type = 'downloadFolderImported'
         AND source_title = $1",
    )
    .bind(versioned)
    .fetch_all(&pool)
    .await
    .unwrap();
    let version_history = denkeeper_db::movies::movie_version_history(&pool, version)
        .await
        .unwrap();
    assert_eq!(
        version_history.iter().map(|row| row.id).collect::<Vec<_>>(),
        imported_rows
    );
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 0 removed"),
        "the version's file stays the version's"
    );
    std::fs::remove_file(&version_path).unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 1 removed")
    );
    assert!(
        denkeeper_db::movies::movie_version_files(&pool, &[i32::try_from(movie_id).unwrap()])
            .await
            .unwrap()
            .is_empty()
    );
    let missing: String = sqlx::query_scalar(
        "SELECT h.data->>'reason' FROM movie_history h
         JOIN movie_history_versions v ON v.history_id = h.id
         WHERE h.event_type = 'movieFileDeleted' AND v.version_id = $1",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, "MissingFromDisk");
    // 20c2: a file named for the version is found by a scan and becomes
    // its file; a rename names it as the main file with the version's
    // ending; a failed grab of the version fails as the version's and
    // doesn't search for the main one.
    let movie = i32::try_from(movie_id).unwrap();
    let by_hand_version =
        movie_folder.join("Possible.Heist.2021.1080p.BluRay.x264-NEW - Extra Cut.mkv");
    std::fs::write(&by_hand_version, vec![7_u8; 1536]).unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("1 file(s) found, 0 removed")
    );
    let adopted = denkeeper_db::movies::movie_version_files(&pool, &[movie])
        .await
        .unwrap();
    assert_eq!(adopted.len(), 1);
    assert_eq!(
        adopted[0].file.relative_path,
        "Possible.Heist.2021.1080p.BluRay.x264-NEW - Extra Cut.mkv"
    );
    assert_eq!(adopted[0].file.quality_id, 7, "Bluray-1080p");
    assert_eq!(
        denkeeper_db::movies::movie_files(&pool, None, None)
            .await
            .unwrap(),
        main_before,
        "the main file as it was"
    );
    registry
        .get("RenameMovie")
        .unwrap()
        .start(command("RenameMovie", json!({"movieIds": [movie_id]})))
        .await
        .unwrap();
    let renamed = denkeeper_db::movies::movie_version_files(&pool, &[movie])
        .await
        .unwrap();
    assert_eq!(
        renamed[0].file.relative_path,
        "Possible.Heist - Extra Cut.mkv"
    );
    assert!(movie_folder.join("Possible.Heist - Extra Cut.mkv").exists());
    assert!(!by_hand_version.exists());
    let renamed_history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM movie_history h JOIN movie_history_versions v ON v.history_id = h.id
         WHERE h.event_type = 'movieFileRenamed' AND v.version_id = $1",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(renamed_history, 1);
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 0 removed"),
        "settled"
    );
    let grab_id: i32 = sqlx::query_scalar(
        r#"INSERT INTO movie_history (movie_id, event_type, quality_id, source_title,
                                     download_id, data)
           VALUES ($1, 'grabbed', 7, 'Possible.Heist.2021.1080p.BluRay.x264-BAD', 'ver-bad',
                   '{"releaseSource": "Rss"}')
           RETURNING id"#,
    )
    .bind(movie)
    .fetch_one(&pool)
    .await
    .unwrap();
    denkeeper_db::movies::link_history_version(&pool, grab_id, version)
        .await
        .unwrap();
    let grab = denkeeper_db::movies::movie_version_history(&pool, version)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.id == grab_id)
        .unwrap();
    let searches = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM commands WHERE name = 'MoviesSearch'",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let searches_before = searches().await;
    denkeeper_server::downloads::movie_failed::mark_movie_failed(
        &pool,
        &denkeeper_server::downloads::movie_failed::FailedMovieDownload {
            event: &grab,
            tracked: None,
            failed_row: None,
            message: "Failed download detected".to_owned(),
            skip_redownload: false,
            remove_from_client: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(searches().await, searches_before, "not the main's search");
    let version_search: serde_json::Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'MovieVersionsSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        version_search["versionIds"],
        json!([version]),
        "its own search"
    );
    assert!(
        denkeeper_db::movies::movie_version_history(&pool, version)
            .await
            .unwrap()
            .iter()
            .any(|row| row.event_type == MovieHistoryEvent::DownloadFailed),
        "the failure is the version's"
    );
    assert!(
        denkeeper_db::movies::movie_history_of(
            &pool,
            movie,
            Some(MovieHistoryEvent::DownloadFailed)
        )
        .await
        .unwrap()
        .iter()
        .all(|row| row.source_title != "Possible.Heist.2021.1080p.BluRay.x264-BAD")
    );
    assert_eq!(
        denkeeper_db::movies::delete_movie_version(
            &pool,
            i32::try_from(movie_id).unwrap(),
            version
        )
        .await
        .unwrap(),
        denkeeper_db::movies::MovieVersionDeletion::Deleted
    );

    // A download no movie matches needs the user.
    let unknown = "Some.Other.Film.1999.1080p.BluRay.x264-GRP";
    let (tracked_id, _, _) = finish(unknown).await;
    denkeeper_server::import::movie_import_download::process_movie_imports(&pool, client_id)
        .await
        .unwrap();
    assert_eq!(state(tracked_id).await, "importBlocked");
    let queue = send(
        &app,
        "GET",
        "/api/v3/queue?includeUnknownMovieItems=true",
        None,
    )
    .await;
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    assert_eq!(
        queue.body["records"][0]["statusMessages"][0]["messages"],
        json!(["Unable to parse download, automatic import is not possible."])
    );

    // Deleting the movie removes its downloads from the client, as
    // Activity > Cleanup would (D188); the unknown one stays.
    let waiting = "Possible.Heist.2021.720p.WEB-DL.x264-NEW";
    let (_, _, waiting_folder) = finish(waiting).await;
    let deleted = send(&app, "DELETE", &format!("/api/v3/movie/{movie_id}"), None).await;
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
    assert!(
        watch_folder.path().join(unknown).exists(),
        "not the movie's"
    );
}

/// A movie file linked from a disk that went offline: Radarr's `GetFiles`
/// lists a broken link without reading it, so the scan keeps its record
/// rather than deleting it as missing from disk.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_scan_keeps_a_file_behind_a_broken_link(pool: PgPool) {
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    std::fs::create_dir_all(&movie_folder).unwrap();
    let other_disk = tempfile::tempdir().unwrap();
    let name = "Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-GRP.mkv";
    let target = other_disk.path().join(name);
    std::fs::write(&target, vec![7_u8; 1024]).unwrap();
    std::os::unix::fs::symlink(&target, movie_folder.join(name)).unwrap();
    let scanned = denkeeper_server::import::movie_disk_scan::scan_movie(&pool, movie_id)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the linked file is the movie's");

    // The other disk goes offline.
    std::fs::remove_file(&target).unwrap();
    let scanned = denkeeper_server::import::movie_disk_scan::scan_movie(&pool, movie_id)
        .await
        .unwrap();
    assert_eq!(
        (scanned.added, scanned.removed),
        (0, 0),
        "nothing forgotten"
    );
    let files: Vec<(String, i64)> =
        sqlx::query_as("SELECT relative_path, size FROM movie_files WHERE movie_id = $1")
            .bind(movie_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        files,
        [(name.to_owned(), 1024)],
        "the record behind the broken link is kept at its size"
    );

    // The movie's folder itself a link pointing nowhere: not gone either.
    std::fs::remove_dir_all(&movie_folder).unwrap();
    std::os::unix::fs::symlink(other_disk.path().join("gone"), &movie_folder).unwrap();
    let scanned = denkeeper_server::import::movie_disk_scan::scan_movie(&pool, movie_id)
        .await
        .unwrap();
    assert_eq!(
        scanned.removed, 0,
        "a broken folder link isn't a gone folder"
    );
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM movie_files WHERE movie_id = $1")
        .bind(movie_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kept, 1, "the record is still there");
}

/// Radarr's `MediaFileDeletionService` on an upgrade's `MovieFileDeletedEvent`
/// (D93): with "Delete Empty Folders" on, the folder the replaced file
/// leaves empty goes as the import finishes, not at the next scan.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_upgrade_removes_the_folder_its_old_file_left_empty(pool: PgPool) {
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    sqlx::query("UPDATE movie_naming_config SET rename_movies = true")
        .execute(&pool)
        .await
        .unwrap();
    // The file on disk sits in a folder of its own.
    let old_folder = movie_folder.join("Old");
    std::fs::create_dir_all(&old_folder).unwrap();
    let old = old_folder.join("Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-GRP.mkv");
    std::fs::write(&old, vec![7_u8; 1024]).unwrap();
    let scanned = denkeeper_server::import::movie_disk_scan::scan_movie(&pool, movie_id)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the old file is the movie's");
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["deleteEmptyFolders"] = json!(true);
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let watch_folder = tempfile::tempdir().unwrap();
    let nzb_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let bluray = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    let download = watch_folder.path().join(bluray);
    std::fs::create_dir_all(&download).unwrap();
    std::fs::write(download.join(format!("{bluray}.mkv")), vec![7_u8; 2048]).unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let tracked: i32 = sqlx::query_scalar(
        "UPDATE tracked_downloads SET state = 'importPending' WHERE title = $1 RETURNING id",
    )
    .bind(bluray)
    .fetch_one(&pool)
    .await
    .unwrap();
    denkeeper_server::import::movie_import_download::process_movie_imports(&pool, client_id)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads WHERE id = $1")
        .bind(tracked)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "imported", "the Bluray is an upgrade");
    assert!(
        movie_folder
            .join("Possible Heist (2021) Bluray-1080p.mkv")
            .exists(),
        "the new file is in the movie folder"
    );
    assert!(!old.exists(), "the replaced file is gone");
    assert!(
        !old_folder.exists(),
        "the folder the replaced file left empty goes with it"
    );
    assert!(movie_folder.is_dir(), "the movie folder stays");
}

/// A movie download grabbed again after its file was deleted is a new
/// grab of it (Radarr's latest history event is the grab): imported
/// again, not left settled by the first import (D8) while the movie stays
/// missing.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_download_grabbed_again_is_imported_again(pool: PgPool) {
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    sqlx::query("UPDATE movie_naming_config SET rename_movies = true")
        .execute(&pool)
        .await
        .unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let nzb_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let web = "Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-GRP";
    let download = watch_folder.path().join(web);
    // The client's download, as it finishes: the same file each time.
    let finish_download = || {
        std::fs::create_dir_all(&download).unwrap();
        std::fs::write(download.join(format!("{web}.mkv")), vec![7_u8; 2048]).unwrap();
    };
    let pending = |tracked: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query("UPDATE tracked_downloads SET state = 'importPending' WHERE id = $1")
                .bind(tracked)
                .execute(&pool)
                .await
                .unwrap();
        }
    };
    let import = || async {
        denkeeper_server::import::movie_import_download::process_movie_imports(&pool, client_id)
            .await
            .unwrap()
    };
    finish_download();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let (tracked, download_id): (i32, String) =
        sqlx::query_as("SELECT id, download_id FROM tracked_downloads WHERE title = $1")
            .bind(web)
            .fetch_one(&pool)
            .await
            .unwrap();
    pending(tracked).await;
    assert_eq!(import().await, 1, "the first import");
    let placed = movie_folder.join("Possible Heist (2021) WEBDL-1080p.mkv");
    assert!(placed.exists(), "imported: {}", placed.display());

    // Deleted from the library; grabbed again, the client downloads the
    // same release into the same folder.
    std::fs::remove_file(&placed).unwrap();
    sqlx::query("DELETE FROM movie_files WHERE movie_id = $1")
        .bind(movie_id)
        .execute(&pool)
        .await
        .unwrap();
    finish_download();
    let mut transaction = pool.begin().await.unwrap();
    let again = denkeeper_db::downloads::record_movie_grab(
        &mut transaction,
        &denkeeper_db::downloads::MovieGrab {
            download_client_id: client_id,
            download_id,
            protocol: denkeeper_profiles::DownloadProtocol::Usenet,
            title: web.to_owned(),
            indexer: "Usenet films".to_owned(),
            movie_id,
        },
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    assert_eq!(again, tracked, "the same download's row");
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads WHERE id = $1")
        .bind(tracked)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "downloading", "the grab starts the download over");
    pending(tracked).await;
    assert_eq!(import().await, 1, "imported again");
    assert!(placed.exists(), "back in the library: {}", placed.display());
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["hasFile"], true, "{}", shown.body);
}

/// Radarr's `TrackDownload` history fallback: a download whose row went
/// (with a client deleted and added again) takes what its grab wrote
/// again: the movie, the time, the indexer and the version (D186).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_lost_movie_download_takes_its_grab_from_history(pool: PgPool) {
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    let version = denkeeper_db::movies::add_movie_version(&pool, movie_id, "2160p", 4, true)
        .await
        .unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let nzb_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    // Named so that it names no movie.
    let download = watch_folder.path().join("Some.Other.Name");
    std::fs::create_dir_all(&download).unwrap();
    std::fs::write(download.join("movie.mkv"), b"film").unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    // The row lost, its grab (for the version) left in the history.
    let download_id: String =
        sqlx::query_scalar("DELETE FROM tracked_downloads RETURNING download_id")
            .fetch_one(&pool)
            .await
            .unwrap();
    let grab: i32 = sqlx::query_scalar(
        "INSERT INTO movie_history (movie_id, event_type, quality_id, source_title, download_id,
                                    data)
         VALUES ($1, 'grabbed', 19, 'Possible.Heist.2021.2160p.BluRay.x265-UHD', $2,
                 '{\"indexer\": \"Usenet films\"}')
         RETURNING id",
    )
    .bind(movie_id)
    .bind(&download_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    denkeeper_db::movies::link_history_version(&pool, grab, version)
        .await
        .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let tracked: (Option<i32>, bool, Option<String>) = sqlx::query_as(
        "SELECT movie_id, added IS NOT NULL, indexer FROM tracked_downloads
         WHERE download_id = $1",
    )
    .bind(&download_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        tracked,
        (Some(movie_id), true, Some("Usenet films".to_owned())),
        "the grab's movie, time and indexer"
    );
    assert_eq!(
        denkeeper_db::movies::version_downloads_in_queue(&pool, version)
            .await
            .unwrap(),
        1,
        "the version's download again"
    );
}

/// A movie PUT with `moveFiles` (D145): the path changes once `MoveMovie`
/// has moved the folder; a second move waits for the first.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_folder_is_moved(pool: PgPool) {
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let (old_root, new_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for root in [&old_root, &new_root] {
        let added = send(
            &app,
            "POST",
            "/api/v3/rootfolder",
            Some(json!({"path": root.path().display().to_string()})),
        )
        .await;
        assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    }
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": old_root.path().display().to_string(),
                    "monitored": true, "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    let old_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    std::fs::create_dir_all(&old_folder).unwrap();
    std::fs::write(old_folder.join("movie.mkv"), b"film").unwrap();
    let new_folder = new_root.path().join("Possible Heist (2021)");
    let mut edited = added.body.clone();
    edited["path"] = json!(new_folder.display().to_string());
    let put = send(
        &app,
        "PUT",
        &format!("/api/v3/movie/{movie_id}?moveFiles=true"),
        Some(edited.clone()),
    )
    .await;
    assert_eq!(put.status, StatusCode::ACCEPTED, "{}", put.body);
    assert_eq!(
        put.body["path"],
        old_folder.display().to_string(),
        "the path changes when the folder has moved"
    );
    let queued: (String, Value) =
        sqlx::query_as("SELECT name, body FROM commands WHERE name = 'MoveMovie'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        queued.1["destinationPath"],
        new_folder.display().to_string()
    );

    // A second move while the first is pending changes nothing.
    let mut elsewhere = edited.clone();
    elsewhere["path"] = json!(new_root.path().join("Elsewhere").display().to_string());
    let again = send(
        &app,
        "PUT",
        &format!("/api/v3/movie/{movie_id}?moveFiles=true"),
        Some(elsewhere),
    )
    .await;
    assert_eq!(again.body["path"], old_folder.display().to_string());

    let registry = denkeeper_server::commands::registry(pool.clone(), None, None);
    let message = registry
        .get("MoveMovie")
        .unwrap()
        .start(command("MoveMovie", queued.1))
        .await
        .unwrap();
    assert_eq!(message, Some(format!("Moved to {}", new_folder.display())));
    assert!(new_folder.join("movie.mkv").exists());
    assert!(!old_folder.exists());
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["path"], new_folder.display().to_string());
    let pending: Option<String> = sqlx::query_scalar("SELECT pending_path FROM movies")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(pending, None);

    // Without moveFiles the path changes at once.
    let mut plain = shown.body.clone();
    plain["path"] = json!(old_folder.display().to_string());
    let put = send(
        &app,
        "PUT",
        &format!("/api/v3/movie/{movie_id}"),
        Some(plain),
    )
    .await;
    assert_eq!(put.body["path"], old_folder.display().to_string());
}

const MOVIE_CAPS: &str = r#"<caps><limits max="100" default="100"/><searching>
<search available="yes" supportedParams="q"/>
<movie-search available="yes" supportedParams="q,imdbid,tmdbid"/>
</searching><categories><category id="2000" name="Movies"/></categories></caps>"#;

const MOVIE_FEED: &str = r#"<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>
<item><title>Possible.Heist.2021.720p.WEB-DL.DD5.1.H.264-GRP</title><guid>web</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/web.nzb" length="4294967296" type="application/x-nzb"/>
<newznab:attr name="size" value="4294967296"/><newznab:attr name="tmdbid" value="910001"/></item>
<item><title>Possible.Heist.2021.1080p.BluRay.x264-GRP</title><guid>bluray</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/bluray.nzb" length="10737418240" type="application/x-nzb"/>
<newznab:attr name="size" value="10737418240"/><newznab:attr name="tmdbid" value="910001"/>
<newznab:attr name="language" value="English, French"/></item>
<item><title>Another.Film.2019.1080p.BluRay.x264-GRP</title><guid>other</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/other.nzb" length="10737418240" type="application/x-nzb"/></item>
<item><title>random-garbage</title><guid>garbage</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/garbage.nzb" length="1000" type="application/x-nzb"/></item>
</channel></rss>"#;

/// Collections kept as movies refresh, read, edited one at a time and in
/// bulk, refreshed from TMDB, and removed with TMDB or their last movie
/// (D157).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_collections_are_kept_refreshed_and_edited(pool: PgPool) {
    // Movie ids no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 85000)")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::media_cover::use_root(tempfile::tempdir().unwrap().keep());
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let collection = json!({
        "id": 920_001, "name": "Possible Heist Collection", "overview": "Every job.",
        "poster_path": "/c.jpg",
        "parts": [
            {"id": MOVIE, "title": "Possible Heist", "release_date": "2021-03-05"},
            {"id": 920_010, "title": "Possible Heist 2", "release_date": "2023-06-01",
             "vote_average": 6.1, "vote_count": 40},
            {"id": 920_011, "title": "Possible Heist 3", "release_date": ""}
        ]
    });
    tmdb.serve("/collection/920001", collection.clone());
    let client = tmdb_client(&tmdb);
    let app = app(pool.clone(), Some(client.clone()));
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);
    let refresh_movie = |id: i64| {
        registry
            .get("RefreshMovie")
            .unwrap()
            .start(command("RefreshMovie", json!({"movieIds": [id]})))
    };
    let spec = Spec::load();
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let tag = send(
        &app,
        "POST",
        "/api/v3/tag",
        Some(json!({"label": "heists"})),
    )
    .await;
    let tag_id = tag.body["id"].as_i64().unwrap();
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "minimumAvailability": "inCinemas", "tags": [tag_id],
                    "addOptions": {"monitor": "movieAndCollection", "searchForMovie": true}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    assert_eq!(
        send(&app, "GET", "/api/v3/collection", None).await.body,
        json!([]),
        "kept once the movie is refreshed"
    );

    // The refresh keeps the collection with the movie's settings.
    refresh_movie(movie_id).await.unwrap();
    let all = send(&app, "GET", "/api/v3/collection", None).await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.body);
    spec.check("get", "/api/v3/collection", all.status, &all.body);
    let kept = &all.body[0];
    assert_eq!(kept["tmdbId"], 920_001);
    assert_eq!(kept["title"], "Possible Heist Collection");
    assert_eq!(kept["sortTitle"], "possible heist collection");
    assert_eq!(kept["overview"], "Every job.");
    assert_eq!(kept["monitored"], true, "movieAndCollection");
    assert_eq!(kept["searchOnAdd"], true);
    assert_eq!(kept["qualityProfileId"], 4);
    assert_eq!(kept["minimumAvailability"], "inCinemas");
    assert_eq!(kept["rootFolderPath"], movies_path);
    assert_eq!(kept["tags"], json!([tag_id]));
    assert_eq!(kept["images"][0]["coverType"], "poster");
    assert_eq!(kept["missingMovies"], 2);
    let parts = kept["movies"].as_array().unwrap();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[0]["tmdbId"], MOVIE);
    assert_eq!(parts[0]["isExisting"], true);
    assert_eq!(parts[0]["imdbId"], "tt9100010", "the library's");
    assert_eq!(parts[0]["runtime"], 118);
    assert_eq!(parts[0]["genres"], json!(["Crime"]));
    assert_eq!(parts[1]["title"], "Possible Heist 2");
    assert_eq!(parts[1]["isExisting"], false);
    assert_eq!(parts[1]["isExcluded"], false);
    assert_eq!(parts[1]["folder"], "Possible Heist 2 (2023)");
    assert_eq!(parts[1]["status"], "released");
    assert_eq!(parts[1]["ratings"]["tmdb"]["votes"], 40);
    assert_eq!(parts[2]["year"], 0, "undated last");
    let id = kept["id"].as_i64().unwrap();
    let by_tmdb = send(&app, "GET", "/api/v3/collection?tmdbId=920001", None).await;
    assert_eq!(by_tmdb.body, all.body);
    let unknown = send(&app, "GET", "/api/v3/collection?tmdbId=1", None).await;
    assert_eq!(unknown.body, json!([]));
    let one = send(&app, "GET", &format!("/api/v3/collection/{id}"), None).await;
    spec.check("get", "/api/v3/collection/{id}", one.status, &one.body);
    assert_eq!(one.body, *kept);
    let missing = send(&app, "GET", "/api/v3/collection/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // One edited: the values given change, the rest stay.
    let mut edit = kept.clone();
    edit["monitored"] = json!(false);
    edit["minimumAvailability"] = json!("announced");
    edit["tags"] = json!([]);
    let edited = send(&app, "PUT", &format!("/api/v3/collection/{id}"), Some(edit)).await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v3/collection/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(edited.body["monitored"], false);
    assert_eq!(edited.body["minimumAvailability"], "announced");
    assert_eq!(edited.body["tags"], json!([]));
    assert_eq!(edited.body["searchOnAdd"], true);
    let bad = send(
        &app,
        "PUT",
        &format!("/api/v3/collection/{id}"),
        Some(json!({"qualityProfileId": 999, "minimumAvailability": "soon"})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad.body.as_array().unwrap().len(), 2, "{}", bad.body);
    let gone = send(&app, "PUT", "/api/v3/collection/999999", Some(json!({}))).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    // Several edited: their library movies too, then a refresh queued.
    let bulk = send(
        &app,
        "PUT",
        "/api/v3/collection",
        Some(
            json!({"collectionIds": [id], "monitored": true, "searchOnAdd": false,
                    "monitorMovies": false, "rootFolderPath": "/elsewhere"}),
        ),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v3/collection", bulk.status, &bulk.body);
    assert_eq!(bulk.body[0]["monitored"], true);
    assert_eq!(bulk.body[0]["searchOnAdd"], false);
    assert_eq!(bulk.body[0]["rootFolderPath"], "/elsewhere");
    assert_eq!(
        bulk.body[0]["movies"],
        json!([]),
        "Radarr's: without movies"
    );
    let movie = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(movie.body["monitored"], false);
    let queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'RefreshCollections'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        queued, 2,
        "one when kept monitored (D158), one by the bulk edit"
    );

    // RefreshCollections: TMDB's changes replace what was kept.
    let mut changed = collection.clone();
    changed["name"] = json!("The Possible Heist Collection");
    changed["parts"].as_array_mut().unwrap().pop();
    tmdb.serve("/collection/920001", changed);
    let refresh_collections = |body: Value| {
        registry
            .get("RefreshCollections")
            .unwrap()
            .start(command("RefreshCollections", body))
    };
    refresh_collections(json!({"collectionIds": [id]}))
        .await
        .unwrap();
    let refreshed = send(&app, "GET", &format!("/api/v3/collection/{id}"), None).await;
    assert_eq!(refreshed.body["title"], "The Possible Heist Collection");
    assert_eq!(refreshed.body["sortTitle"], "possible heist collection");
    assert_eq!(refreshed.body["movies"].as_array().unwrap().len(), 2);
    assert_eq!(refreshed.body["monitored"], true, "settings stay");

    // A collection TMDB no longer has is removed.
    tmdb.forget("/collection/920001");
    refresh_collections(json!({})).await.unwrap();
    assert_eq!(
        send(&app, "GET", "/api/v3/collection", None).await.body,
        json!([])
    );

    // Kept again by the next refresh, and removed with its last movie.
    tmdb.serve("/collection/920001", collection);
    // D182: its scan waits for the disk lock, as a move or rename holds.
    let disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    let mut refreshing = tokio::spawn(refresh_movie(movie_id));
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut refreshing)
            .await
            .is_err(),
        "waits for the disk"
    );
    drop(disk);
    refreshing.await.unwrap().unwrap();
    let again = send(&app, "GET", "/api/v3/collection", None).await;
    assert_eq!(
        again.body[0]["monitored"], false,
        "the add options are spent"
    );
    let deleted = send(&app, "DELETE", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(
        send(&app, "GET", "/api/v3/collection", None).await.body,
        json!([])
    );
}

/// A monitored collection adds its movies in cinemas or released that the
/// library lacks, with its own settings (D158).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn monitored_collections_add_their_missing_movies(pool: PgPool) {
    // Movie ids no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 86000)")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::media_cover::use_root(tempfile::tempdir().unwrap().keep());
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let mut sequel = movie_details();
    sequel["id"] = json!(920_010);
    sequel["imdb_id"] = json!("tt9100011");
    sequel["title"] = json!("Possible Heist 2");
    sequel["original_title"] = json!("Possible Heist 2");
    sequel["release_date"] = json!("2023-06-01");
    sequel["release_dates"] = json!({"results": []});
    tmdb.serve("/movie/920010", sequel);
    tmdb.serve(
        "/collection/920001",
        json!({
            "id": 920_001, "name": "Possible Heist Collection",
            "parts": [
                {"id": MOVIE, "title": "Possible Heist", "release_date": "2021-03-05"},
                {"id": 920_010, "title": "Possible Heist 2", "release_date": "2023-06-01"},
                {"id": 920_011, "title": "Possible Heist 3", "release_date": ""}
            ]
        }),
    );
    let client = tmdb_client(&tmdb);
    let app = app(pool.clone(), Some(client.clone()));
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let tag = send(
        &app,
        "POST",
        "/api/v3/tag",
        Some(json!({"label": "heists"})),
    )
    .await;
    let tag_id = tag.body["id"].as_i64().unwrap();
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "tags": [tag_id], "addOptions": {"monitor": "movieAndCollection"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(command("RefreshMovie", json!({"movieIds": [movie_id]})))
        .await
        .unwrap();

    // Kept monitored, it queues its own sync.
    let collection = send(&app, "GET", "/api/v3/collection", None).await;
    let id = collection.body[0]["id"].as_i64().unwrap();
    assert_eq!(collection.body[0]["monitored"], true);
    let queued: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RefreshCollections'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(queued, vec![json!({"collectionIds": [id]})]);

    // The sync adds the released sequel, not the announced third.
    let sync = || {
        registry.get("RefreshCollections").unwrap().start(command(
            "RefreshCollections",
            json!({"collectionIds": [id]}),
        ))
    };
    assert_eq!(
        sync().await.unwrap().as_deref(),
        Some("Refreshed 1 collections, added 1 movies")
    );
    let library = send(&app, "GET", "/api/v3/movie", None).await;
    assert_eq!(library.body.as_array().unwrap().len(), 2);
    let new = library
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|movie| movie["tmdbId"] == 920_010)
        .unwrap();
    assert_eq!(new["title"], "Possible Heist 2");
    assert_eq!(
        new["path"],
        format!("{movies_path}/Possible Heist 2 (2023)")
    );
    assert_eq!(new["monitored"], true);
    assert_eq!(new["qualityProfileId"], 4);
    assert_eq!(new["minimumAvailability"], "released");
    assert_eq!(new["tags"], json!([tag_id]));
    let new_id = new["id"].as_i64().unwrap();
    let options: Value =
        sqlx::query_scalar("SELECT add_options FROM movies WHERE tmdb_id = 920010")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(options["addMethod"], "collection");
    assert_eq!(options["searchForMovie"], false);
    let refreshes: Vec<Value> = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'RefreshMovie' ORDER BY id DESC LIMIT 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        refreshes,
        vec![json!({"movieIds": [new_id], "isNewMovie": true})]
    );
    let kept = send(&app, "GET", &format!("/api/v3/collection/{id}"), None).await;
    assert_eq!(kept.body["missingMovies"], 1, "the announced third");

    // Nothing left to add; an unmonitored collection adds nothing.
    assert_eq!(
        sync().await.unwrap().as_deref(),
        Some("Refreshed 1 collections, added 0 movies")
    );
    let unmonitored = send(
        &app,
        "PUT",
        &format!("/api/v3/collection/{id}"),
        Some(json!({"monitored": false})),
    )
    .await;
    assert_eq!(unmonitored.status, StatusCode::ACCEPTED);
    send(
        &app,
        "DELETE",
        &format!("/api/v3/movie/{new_id}?addImportExclusion=true"),
        None,
    )
    .await;
    assert_eq!(
        sync().await.unwrap().as_deref(),
        Some("Refreshed 1 collections, added 0 movies")
    );
    // Monitored again, the excluded sequel stays out (D159).
    let excluded = send(&app, "GET", "/api/v3/exclusions", None).await;
    assert_eq!(excluded.body[0]["tmdbId"], 920_010);
    assert_eq!(excluded.body[0]["movieTitle"], "Possible Heist 2");
    assert_eq!(excluded.body[0]["movieYear"], 2023);
    send(
        &app,
        "PUT",
        &format!("/api/v3/collection/{id}"),
        Some(json!({"monitored": true})),
    )
    .await;
    assert_eq!(
        sync().await.unwrap().as_deref(),
        Some("Refreshed 1 collections, added 0 movies")
    );
    let kept = send(&app, "GET", &format!("/api/v3/collection/{id}"), None).await;
    let sequel = kept.body["movies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|movie| movie["tmdbId"] == 920_010)
        .unwrap()
        .clone();
    assert_eq!(sequel["isExcluded"], true);
    assert_eq!(sequel["isExisting"], false);
    assert_eq!(kept.body["missingMovies"], 1, "the announced third only");
    assert_eq!(
        send(&app, "GET", "/api/v3/movie", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// Radarr's import list exclusions: added, listed, paged, edited and
/// deleted, one at a time and in bulk (D159).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_exclusions_are_radarrs(pool: PgPool) {
    let app = app(pool.clone(), None);
    let spec = Spec::load();
    let created = send(
        &app,
        "POST",
        "/api/v3/exclusions",
        Some(json!({"tmdbId": 603, "movieTitle": "The Matrix", "movieYear": 1999})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v3/exclusions", created.status, &created.body);
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/exclusions/{id}").as_str())
    );
    assert_eq!(
        created.body,
        json!({"id": id, "tmdbId": 603, "movieTitle": "The Matrix", "movieYear": 1999})
    );
    let again = send(
        &app,
        "POST",
        "/api/v3/exclusions",
        Some(json!({"tmdbId": 603, "movieTitle": "The Matrix"})),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        again.body[0]["errorMessage"],
        "This exclusion has already been added."
    );
    let bad = send(
        &app,
        "POST",
        "/api/v3/exclusions",
        Some(json!({"tmdbId": 0, "movieTitle": " ", "movieYear": -1})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad.body.as_array().unwrap().len(), 3, "{}", bad.body);

    let one = send(&app, "GET", &format!("/api/v3/exclusions/{id}"), None).await;
    spec.check("get", "/api/v3/exclusions/{id}", one.status, &one.body);
    assert_eq!(one.body, created.body);
    let missing = send(&app, "GET", "/api/v3/exclusions/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v3/exclusions/{id}"),
        Some(json!({"id": id, "tmdbId": 603, "movieTitle": "Matrix", "movieYear": 1999})),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v3/exclusions/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(edited.body["movieTitle"], "Matrix");
    let gone = send(
        &app,
        "PUT",
        "/api/v3/exclusions/999999",
        Some(json!({"tmdbId": 1, "movieTitle": "X"})),
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    // Bulk: the excluded one is left as it is, every one comes back.
    let bulk = send(
        &app,
        "POST",
        "/api/v3/exclusions/bulk",
        Some(json!([
            {"tmdbId": 604, "movieTitle": "The Matrix Reloaded", "movieYear": 2003},
            {"tmdbId": 603, "movieTitle": "Ignored", "movieYear": 1999},
            {"tmdbId": 605, "movieTitle": "The Matrix Revolutions", "movieYear": 2003}
        ])),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("post", "/api/v3/exclusions/bulk", bulk.status, &bulk.body);
    let titles: Vec<&str> = bulk
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["movieTitle"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        ["The Matrix Reloaded", "Matrix", "The Matrix Revolutions"]
    );
    let all = send(&app, "GET", "/api/v3/exclusions", None).await;
    spec.check("get", "/api/v3/exclusions", all.status, &all.body);
    assert_eq!(all.body.as_array().unwrap().len(), 3);

    // Paged: newest first, or by a sort key.
    let page = send(&app, "GET", "/api/v3/exclusions/paged?pageSize=2", None).await;
    spec.check("get", "/api/v3/exclusions/paged", page.status, &page.body);
    assert_eq!(page.body["totalRecords"], 3);
    assert_eq!(page.body["sortKey"], "id");
    assert_eq!(page.body["records"][0]["tmdbId"], 605);
    let by_title = send(
        &app,
        "GET",
        "/api/v3/exclusions/paged?sortKey=movieTitle&sortDirection=ascending&page=1&pageSize=5",
        None,
    )
    .await;
    assert_eq!(by_title.body["records"][0]["movieTitle"], "Matrix");
    assert_eq!(by_title.body["sortDirection"], "ascending");

    // Deletes: one (unknown ids too), then in bulk.
    let deleted = send(&app, "DELETE", &format!("/api/v3/exclusions/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    let unknown = send(&app, "DELETE", "/api/v3/exclusions/999999", None).await;
    assert_eq!(unknown.status, StatusCode::OK);
    let ids: Vec<i64> = bulk
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_i64().unwrap())
        .collect();
    let cleared = send(
        &app,
        "DELETE",
        "/api/v3/exclusions/bulk",
        Some(json!({"ids": ids})),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    assert_eq!(cleared.body, json!({}));
    assert_eq!(
        send(&app, "GET", "/api/v3/exclusions", None).await.body,
        json!([])
    );
}

/// Alternative titles, and the certification country refreshes use
/// (D155).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn alternative_titles_and_the_certification_country(pool: PgPool) {
    // Movie ids no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 84000)")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::media_cover::use_root(tempfile::tempdir().unwrap().keep());
    let tmdb = FakeTmdb::start().await;
    let mut details = movie_details();
    details["release_dates"]["results"]
        .as_array_mut()
        .unwrap()
        .push(json!({"iso_3166_1": "GB", "release_dates": [
            {"type": 3, "release_date": "2021-03-12T00:00:00.000Z", "certification": "15"}]}));
    tmdb.serve(&format!("/movie/{MOVIE}"), details);
    let client = tmdb_client(&tmdb);
    let app = app(pool.clone(), Some(client.clone()));
    let spec = Spec::load();
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path})),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert_eq!(added.body["certification"], "PG-13", "Radarr's default: us");
    let movie_id = added.body["id"].as_i64().unwrap();

    // Alternative titles: a movie's, every one, one by id.
    let titles = send(
        &app,
        "GET",
        &format!("/api/v3/alttitle?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(titles.status, StatusCode::OK, "{}", titles.body);
    spec.check("get", "/api/v3/alttitle", titles.status, &titles.body);
    assert_eq!(titles.body[0]["title"], "Der letzte Coup");
    assert_eq!(titles.body[0]["movieMetadataId"], movie_id);
    let by_metadata = send(
        &app,
        "GET",
        &format!("/api/v3/alttitle?movieMetadataId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(by_metadata.body, titles.body);
    assert_eq!(
        send(&app, "GET", "/api/v3/alttitle", None).await.body,
        titles.body
    );
    let gone = send(&app, "GET", "/api/v3/alttitle?movieId=999999", None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let id = titles.body[0]["id"].as_i64().unwrap();
    let one = send(&app, "GET", &format!("/api/v3/alttitle/{id}"), None).await;
    spec.check("get", "/api/v3/alttitle/{id}", one.status, &one.body);
    assert_eq!(one.body, titles.body[0]);
    let missing = send(&app, "GET", "/api/v3/alttitle/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // The certification country.
    let config = send(&app, "GET", "/api/v3/config/metadata", None).await;
    spec.check(
        "get",
        "/api/v3/config/metadata",
        config.status,
        &config.body,
    );
    assert_eq!(config.body, json!({"id": 1, "certificationCountry": "us"}));
    let refused = send(
        &app,
        "PUT",
        "/api/v3/config/metadata/1",
        Some(json!({"id": 1, "certificationCountry": "xx"})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let saved = send(
        &app,
        "PUT",
        "/api/v3/config/metadata/1",
        Some(json!({"id": 1, "certificationCountry": "GB"})),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/metadata/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["certificationCountry"], "gb");
    let by_id = send(&app, "GET", "/api/v3/config/metadata/1", None).await;
    assert_eq!(by_id.body["certificationCountry"], "gb");

    // The next refresh shows that country's certification.
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(command("RefreshMovie", json!({"movieIds": [movie_id]})))
        .await
        .unwrap();
    let movie = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(movie.body["certification"], "15");

    // The scheduled refresh of every movie skips one fetched within 12
    // hours; a user's fetches it (D156).
    let fetches = || {
        tmdb.seen()
            .iter()
            .filter(|seen| seen.path == format!("/movie/{MOVIE}"))
            .count()
    };
    let before = fetches();
    let mut scheduled = command("RefreshMovie", json!({}));
    scheduled.trigger = denkeeper_db::commands::Trigger::Scheduled;
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(scheduled.clone())
        .await
        .unwrap();
    assert_eq!(fetches(), before, "fresh: skipped");
    sqlx::query("UPDATE movies SET last_refreshed = now() - interval '181 days'")
        .execute(&pool)
        .await
        .unwrap();
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(scheduled)
        .await
        .unwrap();
    assert_eq!(fetches(), before + 1, "half a year on: fetched");
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(command("RefreshMovie", json!({})))
        .await
        .unwrap();
    assert_eq!(fetches(), before + 2, "a user's refresh fetches all");
}

/// The calendar, its iCal feed and the Wanted lists (D154).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_calendar_feed_and_wanted(pool: PgPool) {
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let mut other = movie_details();
    other["id"] = json!(MOVIE + 1);
    other["imdb_id"] = json!("tt9100011");
    other["title"] = json!("Probable Heist");
    other["original_title"] = json!("Probable Heist");
    other["release_date"] = json!("2022-07-01");
    other["belongs_to_collection"] = Value::Null;
    other["release_dates"] = json!({"results": [{"iso_3166_1": "US", "release_dates": [
        {"type": 5, "release_date": "2022-07-01T00:00:00.000Z", "certification": "R"}]}]});
    tmdb.serve(&format!("/movie/{}", MOVIE + 1), other);
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let spec = Spec::load();
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let tag = send(
        &app,
        "POST",
        "/api/v3/tag",
        Some(json!({"label": "heists"})),
    )
    .await;
    let tag_id = tag.body["id"].as_i64().unwrap();
    let first = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "monitored": true, "tags": [tag_id]}),
        ),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    let second = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE + 1, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "monitored": false}),
        ),
    )
    .await;
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.body);
    let first_id = first.body["id"].as_i64().unwrap();
    let titles = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|movie| movie["title"].as_str().unwrap().to_owned())
            .collect()
    };

    // The calendar: a window, monitored ones unless asked, tags.
    let march = send(
        &app,
        "GET",
        "/api/v3/calendar?start=2021-03-01&end=2021-03-10",
        None,
    )
    .await;
    assert_eq!(march.status, StatusCode::OK, "{}", march.body);
    spec.check("get", "/api/v3/calendar", march.status, &march.body);
    assert_eq!(titles(&march.body), ["Possible Heist"]);
    let digital = send(
        &app,
        "GET",
        "/api/v3/calendar?start=2021-04-19T00:00:00Z&end=2021-04-21T00:00:00Z",
        None,
    )
    .await;
    assert_eq!(
        titles(&digital.body),
        ["Possible Heist"],
        "the digital release"
    );
    let july = "/api/v3/calendar?start=2022-06-30&end=2022-07-02";
    assert!(titles(&send(&app, "GET", july, None).await.body).is_empty());
    let unmonitored = send(&app, "GET", &format!("{july}&unmonitored=true"), None).await;
    assert_eq!(titles(&unmonitored.body), ["Probable Heist"]);
    let both = send(
        &app,
        "GET",
        "/api/v3/calendar?start=2021-01-01&end=2022-12-31&unmonitored=true&tags=heists",
        None,
    )
    .await;
    assert_eq!(titles(&both.body), ["Possible Heist"], "by tag label");

    // The feed: an all-day event per release date.
    let feed = |query: &str| {
        let request = Request::get(format!("/feed/v3/calendar/Radarr.ics?apikey={KEY}&{query}"))
            .body(Body::empty())
            .unwrap();
        let app = app.clone();
        async move {
            let response = app.oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            String::from_utf8(bytes.to_vec()).unwrap()
        }
    };
    // D182: days past chrono's dates are refused, not a panic.
    let far = app
        .clone()
        .oneshot(
            Request::get(format!(
                "/feed/v3/calendar/Radarr.ics?apikey={KEY}&futureDays=999999999"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(far.status(), StatusCode::BAD_REQUEST);
    let text = feed("pastDays=4000&unmonitored=true").await;
    assert!(
        text.starts_with("BEGIN:VCALENDAR\r\nPRODID:-//radarr.video//Radarr//EN\r\nVERSION:2.0\r\nNAME:Radarr Movies Calendar\r\nX-WR-CALNAME:Radarr Movies Calendar\r\n"),
        "{text}"
    );
    let unfolded = text.replace("\r\n ", "");
    for line in [
        "SUMMARY:Possible Heist (Theatrical Release)",
        "SUMMARY:Possible Heist (Digital Release)",
        "SUMMARY:Probable Heist (Physical Release)",
        &format!("UID:Radarr_movie_{first_id}_cinemas"),
        "DTSTART;VALUE=DATE:20210305",
        "DTEND;VALUE=DATE:20210305",
        "DESCRIPTION:A crew plans one last job.",
    ] {
        assert!(unfolded.contains(&format!("{line}\r\n")), "{line}: {text}");
    }
    let physical = feed("pastDays=4000&unmonitored=true&releaseTypes=physicalRelease").await;
    assert_eq!(physical.matches("BEGIN:VEVENT").count(), 1, "{physical}");
    let monitored = feed("pastDays=4000").await;
    assert_eq!(monitored.matches("BEGIN:VEVENT").count(), 2, "{monitored}");

    // Wanted > Missing: movies without a file.
    let missing = send(&app, "GET", "/api/v3/wanted/missing", None).await;
    assert_eq!(missing.status, StatusCode::OK, "{}", missing.body);
    spec.check(
        "get",
        "/api/v3/wanted/missing",
        missing.status,
        &missing.body,
    );
    assert_eq!(missing.body["totalRecords"], 1);
    assert_eq!(missing.body["sortKey"], "movieMetadata.sortTitle");
    assert_eq!(titles(&missing.body["records"]), ["Possible Heist"]);
    let unmonitored = send(
        &app,
        "GET",
        "/api/v3/wanted/missing?monitored=false&sortKey=movieMetadata.year&sortDirection=descending",
        None,
    )
    .await;
    assert_eq!(titles(&unmonitored.body["records"]), ["Probable Heist"]);
    assert_eq!(unmonitored.body["sortDirection"], "descending");

    // Wanted > Cutoff Unmet: an HDTV-720p file under HD-1080p.
    let none = send(&app, "GET", "/api/v3/wanted/cutoff", None).await;
    assert_eq!(none.body["totalRecords"], 0);
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::NewMovieFile {
        movie_id: i32::try_from(first_id).unwrap(),
        relative_path: "Possible Heist (2021) HDTV-720p.mkv".to_owned(),
        size: 5,
        scene_name: None,
        release_group: None,
        edition: None,
        original_file_path: None,
        indexer_flags: 0,
        indexer: None,
        quality_id: 4,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    let cutoff = send(&app, "GET", "/api/v3/wanted/cutoff?page=1&pageSize=5", None).await;
    assert_eq!(cutoff.status, StatusCode::OK, "{}", cutoff.body);
    spec.check("get", "/api/v3/wanted/cutoff", cutoff.status, &cutoff.body);
    assert_eq!(titles(&cutoff.body["records"]), ["Possible Heist"]);
    assert_eq!(cutoff.body["pageSize"], 5);
    let missing = send(&app, "GET", "/api/v3/wanted/missing", None).await;
    assert_eq!(missing.body["totalRecords"], 0, "it has a file now");
}

/// A new movie is refreshed and scanned, then searched when asked; the
/// editor changes movies in bulk and deletes them (D153).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn new_movies_are_searched_and_movies_are_edited_in_bulk(pool: PgPool) {
    // Movie ids no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 83000)")
        .execute(&pool)
        .await
        .unwrap();
    let covers = tempfile::tempdir().unwrap().keep();
    denkeeper_server::media_cover::use_root(covers);
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let mut other = movie_details();
    other["id"] = json!(MOVIE + 1);
    other["imdb_id"] = json!("tt9100011");
    other["title"] = json!("Probable Heist");
    other["original_title"] = json!("Probable Heist");
    other["belongs_to_collection"] = Value::Null;
    tmdb.serve(&format!("/movie/{}", MOVIE + 1), other);
    let client = tmdb_client(&tmdb);
    let app = app(pool.clone(), Some(client.clone()));
    let spec = Spec::load();
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let elsewhere = tempfile::tempdir().unwrap();
    let elsewhere_path = elsewhere.path().display().to_string();
    for path in [&movies_path, &elsewhere_path] {
        send(
            &app,
            "POST",
            "/api/v3/rootfolder",
            Some(json!({"path": path})),
        )
        .await;
    }
    let add = |tmdb_id: i64, title: &str, search: bool| {
        json!({"tmdbId": tmdb_id, "title": title, "qualityProfileId": 4,
               "rootFolderPath": movies_path, "monitored": true,
               "addOptions": {"searchForMovie": search}})
    };
    let first = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(add(MOVIE, "Possible Heist", true)),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    let second = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(add(MOVIE + 1, "Probable Heist", false)),
    )
    .await;
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.body);
    let first_id = first.body["id"].as_i64().unwrap();
    let second_id = second.body["id"].as_i64().unwrap();

    // Each add queued Radarr's refresh of a new movie.
    let queued = |name: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Value>(
                "SELECT body FROM commands WHERE name = $1 AND status = 'queued' ORDER BY id",
            )
            .bind(name)
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(
        queued("RefreshMovie").await,
        vec![
            json!({"movieIds": [first_id], "isNewMovie": true}),
            json!({"movieIds": [second_id], "isNewMovie": true}),
        ]
    );
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);
    for id in [first_id, second_id] {
        registry
            .get("RefreshMovie")
            .unwrap()
            .start(command(
                "RefreshMovie",
                json!({"movieIds": [id], "isNewMovie": true}),
            ))
            .await
            .unwrap();
    }
    // Only the first asked for a search; both add options are spent.
    assert_eq!(
        queued("MoviesSearch").await,
        vec![json!({"movieIds": [first_id]})]
    );
    let options: Vec<Option<Value>> =
        sqlx::query_scalar("SELECT add_options FROM movies ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(options, vec![None, None]);
    // A second refresh doesn't search again.
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(command("RefreshMovie", json!({"movieIds": [first_id]})))
        .await
        .unwrap();
    assert_eq!(queued("MoviesSearch").await.len(), 1);

    // Bulk edit: settings and tags; an unknown id is skipped.
    let tag = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "kept"}))).await;
    let tag_id = tag.body["id"].as_i64().unwrap();
    let edited = send(
        &app,
        "PUT",
        "/api/v3/movie/editor",
        Some(
            json!({"movieIds": [first_id, second_id, 999_999], "monitored": false,
                    "qualityProfileId": 5, "minimumAvailability": "inCinemas",
                    "tags": [tag_id], "applyTags": "add"}),
        ),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    spec.check("put", "/api/v3/movie/editor", edited.status, &edited.body);
    let edited = edited.body.as_array().unwrap().clone();
    assert_eq!(edited.len(), 2);
    for movie in &edited {
        assert_eq!(movie["monitored"], false);
        assert_eq!(movie["qualityProfileId"], 5);
        assert_eq!(movie["minimumAvailability"], "inCinemas");
        assert_eq!(movie["tags"], json!([tag_id]));
    }

    // Refused: a root folder that isn't one, a missing profile and tag.
    let refused = send(
        &app,
        "PUT",
        "/api/v3/movie/editor",
        Some(json!({"movieIds": [first_id], "rootFolderPath": "/nowhere",
                    "qualityProfileId": 999, "tags": [999]})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let rules: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|failure| failure["errorCode"].as_str())
        .collect();
    assert_eq!(
        rules,
        [
            "RootFolderExistsValidator",
            "QualityProfileExistsValidator",
            "TagExistsValidator"
        ]
    );

    // A new root folder: the path alone keeps the folder's name...
    let moved = send(
        &app,
        "PUT",
        "/api/v3/movie/editor",
        Some(
            json!({"movieIds": [second_id], "rootFolderPath": elsewhere_path,
                    "tags": [tag_id], "applyTags": "remove"}),
        ),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(
        moved.body[0]["path"],
        format!("{elsewhere_path}/Probable Heist (2021)")
    );
    assert_eq!(moved.body[0]["tags"], json!([]));
    // ...and moveFiles queues a move to the folder the naming gives.
    let moving = send(
        &app,
        "PUT",
        "/api/v3/movie/editor",
        Some(
            json!({"movieIds": [first_id], "rootFolderPath": elsewhere_path,
                    "moveFiles": true}),
        ),
    )
    .await;
    assert_eq!(moving.status, StatusCode::OK, "{}", moving.body);
    assert_eq!(
        moving.body[0]["path"],
        format!("{movies_path}/Possible Heist (2021)"),
        "the path changes once the folder has moved"
    );
    assert_eq!(
        queued("MoveMovie").await,
        vec![json!({"movieId": first_id,
                    "sourcePath": format!("{movies_path}/Possible Heist (2021)"),
                    "destinationPath": format!("{elsewhere_path}/Possible Heist (2021)")})]
    );

    // Bulk delete.
    let deleted = send(
        &app,
        "DELETE",
        "/api/v3/movie/editor",
        Some(
            json!({"movieIds": [first_id, second_id, 999_999], "deleteFiles": false,
                    "addImportExclusion": true}),
        ),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(deleted.body, json!({}));
    spec.check(
        "delete",
        "/api/v3/movie/editor",
        deleted.status,
        &deleted.body,
    );
    assert_eq!(
        send(&app, "GET", "/api/v3/movie", None).await.body,
        json!([])
    );
}

/// A refresh keeps the movie's cast and crew and its covers (D147).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn credits_and_covers_come_with_a_refresh(pool: PgPool) {
    // Movie ids no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 80000)")
        .execute(&pool)
        .await
        .unwrap();
    let covers = tempfile::tempdir().unwrap().keep();
    denkeeper_server::media_cover::use_root(covers);
    let tmdb = FakeTmdb::start().await;
    let mut details = movie_details();
    details["credits"] = json!({
        "cast": [
            {"id": 930_001, "credit_id": "c-lead", "name": "Ada Example",
             "character": "The Planner", "order": 0, "profile_path": "/ada.jpg"},
            {"id": 930_002, "credit_id": "c-second", "name": "Ben Example",
             "character": "The Driver", "order": 1},
            {"id": 930_003, "credit_id": "", "name": "No Credit Id", "order": 2}
        ],
        "crew": [
            {"id": 930_004, "credit_id": "c-director", "name": "Cy Example",
             "department": "Directing", "job": "Director"}
        ]
    });
    tmdb.serve(&format!("/movie/{MOVIE}"), details.clone());
    for (size, body) in [("original", "full"), ("w342", "mid"), ("w185", "small")] {
        tmdb.serve(&format!("/t/p/{size}/poster.jpg"), json!(body));
    }
    let client = tmdb_client(&tmdb);
    let app = app(pool.clone(), Some(client.clone()));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);
    let refresh = || async {
        registry
            .get("RefreshMovie")
            .unwrap()
            .start(command("RefreshMovie", json!({"movieIds": [movie_id]})))
            .await
            .unwrap()
    };
    refresh().await;

    let spec = Spec::load();
    let credits = send(
        &app,
        "GET",
        &format!("/api/v3/credit?movieId={movie_id}"),
        None,
    )
    .await;
    spec.check("get", "/api/v3/credit", credits.status, &credits.body);
    let lead_id = credits.body[0]["id"].clone();
    assert_eq!(
        credits.body,
        json!([
            {"id": lead_id, "personName": "Ada Example", "creditTmdbId": "c-lead",
             "personTmdbId": 930_001, "movieMetadataId": movie_id,
             "images": [{"coverType": "headshot",
                         "url": "https://image.tmdb.org/t/p/original/ada.jpg",
                         "remoteUrl": "https://image.tmdb.org/t/p/original/ada.jpg"}],
             "character": "The Planner", "order": 0, "type": "cast"},
            {"id": credits.body[1]["id"], "personName": "Ben Example",
             "creditTmdbId": "c-second", "personTmdbId": 930_002,
             "movieMetadataId": movie_id, "images": [], "character": "The Driver",
             "order": 1, "type": "cast"},
            {"id": credits.body[2]["id"], "personName": "Cy Example",
             "creditTmdbId": "c-director", "personTmdbId": 930_004,
             "movieMetadataId": movie_id, "images": [], "department": "Directing",
             "job": "Director", "order": 0, "type": "crew"}
        ]),
        "the role without a credit id is dropped"
    );
    let one = send(&app, "GET", &format!("/api/v3/credit/{lead_id}"), None).await;
    spec.check("get", "/api/v3/credit/{id}", one.status, &one.body);
    assert_eq!(one.body, credits.body[0]);
    let missing = send(&app, "GET", "/api/v3/credit/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let all = send(&app, "GET", "/api/v3/credit", None).await;
    assert_eq!(all.body, credits.body, "every movie's without an id");

    // The poster is kept at three sizes and the movie points at it.
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    let url = shown.body["images"][0]["url"].as_str().unwrap().to_owned();
    assert!(
        url.starts_with(&format!(
            "/MediaCover/Movies/{movie_id}/poster.jpg?lastWrite="
        )),
        "{url}"
    );
    let small = send(
        &app,
        "GET",
        &format!("/api/v3/mediacover/{movie_id}/poster-250.jpg"),
        None,
    )
    .await;
    assert_eq!(small.status, StatusCode::OK);
    assert_eq!(small.body, json!("small"));
    let none = send(
        &app,
        "GET",
        &format!("/api/v3/mediacover/{movie_id}/fanart.jpg"),
        None,
    )
    .await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);

    // A second refresh: a changed role keeps its id, a dropped one goes.
    details["credits"]["cast"][0]["character"] = json!("The Mastermind");
    details["credits"]["crew"] = json!([]);
    tmdb.serve(&format!("/movie/{MOVIE}"), details);
    refresh().await;
    let credits = send(
        &app,
        "GET",
        &format!("/api/v3/credit?movieMetadataId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(
        credits.body.as_array().unwrap().len(),
        2,
        "{}",
        credits.body
    );
    assert_eq!(credits.body[0]["id"], lead_id);
    assert_eq!(credits.body[0]["character"], "The Mastermind");

    // Deleting the movie takes its covers and credits.
    let deleted = send(&app, "DELETE", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    let gone = send(
        &app,
        "GET",
        &format!("/api/v3/mediacover/{movie_id}/poster.jpg"),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let credits = send(&app, "GET", "/api/v3/credit", None).await;
    assert_eq!(credits.body, json!([]));
}

/// Radarr's `AllMovie`: `languageId` shows the movie's translation into
/// that language, `excludeLocalCovers` the remote cover addresses only.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_movie_list_translates_and_can_leave_local_covers_out(pool: PgPool) {
    // Movie ids no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 92000)")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::media_cover::use_root(tempfile::tempdir().unwrap().keep());
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    // Radarr's ids: French 2, German 4.
    sqlx::query(
        "INSERT INTO movie_translations (movie_id, title, clean_title, overview, language_id)
         VALUES ($1, 'Le Dernier Coup', 'lederniercoup', 'Une équipe prépare un dernier coup.', 2),
                ($1, 'Der letzte Coup', 'derletztecoup', NULL, 4)",
    )
    .bind(movie_id)
    .execute(&pool)
    .await
    .unwrap();
    let folder =
        denkeeper_server::media_cover::movie_root(&denkeeper_server::media_cover::root_folder())
            .join(movie_id.to_string());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("poster.jpg"), b"poster").unwrap();
    let spec = Spec::load();

    let plain = send(&app, "GET", "/api/v3/movie", None).await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.body);
    assert_eq!(plain.body[0]["title"], "Possible Heist", "{}", plain.body);
    let poster = plain.body[0]["images"][0]["url"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        poster.starts_with(&format!(
            "/MediaCover/Movies/{movie_id}/poster.jpg?lastWrite="
        )),
        "the local cover by default: {poster}"
    );

    let french = send(&app, "GET", "/api/v3/movie?languageId=2", None).await;
    assert_eq!(french.status, StatusCode::OK, "{}", french.body);
    spec.check("get", "/api/v3/movie", french.status, &french.body);
    assert_eq!(
        french.body[0]["title"], "Le Dernier Coup",
        "{}",
        french.body
    );
    assert_eq!(
        french.body[0]["sortTitle"], "le dernier coup",
        "{}",
        french.body
    );
    assert_eq!(
        french.body[0]["overview"], "Une équipe prépare un dernier coup.",
        "{}",
        french.body
    );
    assert_eq!(
        french.body[0]["originalTitle"], "Possible Heist",
        "the original title stays"
    );
    let german = send(&app, "GET", "/api/v3/movie?languageId=4", None).await;
    assert_eq!(
        german.body[0]["title"], "Der letzte Coup",
        "{}",
        german.body
    );
    assert_eq!(
        german.body[0]["overview"], "A crew plans one last job.",
        "no translated overview: the movie's"
    );
    let spanish = send(&app, "GET", "/api/v3/movie?languageId=3", None).await;
    assert_eq!(
        spanish.body[0]["title"], "Possible Heist",
        "no translation: the movie's own title"
    );
    let by_tmdb = send(
        &app,
        "GET",
        &format!("/api/v3/movie?tmdbId={MOVIE}&languageId=2"),
        None,
    )
    .await;
    assert_eq!(
        by_tmdb.body[0]["title"], "Le Dernier Coup",
        "translated by TMDB id too: {}",
        by_tmdb.body
    );
    let unknown = send(&app, "GET", "/api/v3/movie?languageId=9999", None).await;
    assert_eq!(
        unknown.status,
        StatusCode::BAD_REQUEST,
        "not a Radarr language: {}",
        unknown.body
    );

    let remote = send(&app, "GET", "/api/v3/movie?excludeLocalCovers=true", None).await;
    assert_eq!(remote.status, StatusCode::OK, "{}", remote.body);
    spec.check("get", "/api/v3/movie", remote.status, &remote.body);
    assert_eq!(
        remote.body[0]["images"][0]["url"], remote.body[0]["images"][0]["remoteUrl"],
        "the remote address only: {}",
        remote.body
    );
    let one = send(
        &app,
        "GET",
        &format!("/api/v3/movie?tmdbId={MOVIE}&excludeLocalCovers=true"),
        None,
    )
    .await;
    assert_eq!(
        one.body[0]["images"][0]["url"], poster,
        "Radarr ignores it for a TMDB id"
    );
}

/// The movies' Kodi consumer writes Radarr's NFO and images (D149).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn kodi_files_are_written_for_movies(pool: PgPool) {
    // Movie ids no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 81000)")
        .execute(&pool)
        .await
        .unwrap();
    let covers = tempfile::tempdir().unwrap().keep();
    denkeeper_server::media_cover::use_root(covers);
    let tmdb = FakeTmdb::start().await;
    let mut details = movie_details();
    details["credits"] = json!({
        "cast": [{"id": 930_001, "credit_id": "c-lead", "name": "Ada Example",
                  "character": "The Planner", "order": 0}],
        "crew": [{"id": 930_004, "credit_id": "c-director", "name": "Cy Example",
                  "department": "Directing", "job": "Director"}]
    });
    tmdb.serve(&format!("/movie/{MOVIE}"), details);
    for size in ["original", "w342", "w185"] {
        tmdb.serve(&format!("/t/p/{size}/poster.jpg"), json!("poster bytes"));
    }
    let client = tmdb_client(&tmdb);
    let app = app(pool.clone(), Some(client.clone()));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    let folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("Possible.Heist.2021.1080p.BluRay.x264-GRP.mkv"),
        vec![7_u8; 2048],
    )
    .unwrap();
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);
    let run = |name: &'static str, body: Value| {
        let registry = &registry;
        async move {
            registry
                .get(name)
                .unwrap()
                .start(command(name, body))
                .await
                .unwrap()
        }
    };
    let nfo = folder.join("Possible.Heist.2021.1080p.BluRay.x264-GRP.nfo");

    // Off: a refresh and its scan write nothing.
    run(
        "RefreshMovie",
        json!({"movieIds": [movie_id], "isNewMovie": true}),
    )
    .await;
    assert!(!nfo.exists() && !folder.join("poster.jpg").exists());

    sqlx::query(
        "UPDATE metadata_consumers SET enable = true
         WHERE library = 'movies' AND implementation = 'XbmcMetadata'",
    )
    .execute(&pool)
    .await
    .unwrap();
    run("RescanMovie", json!({"movieId": movie_id})).await;
    let text = std::fs::read_to_string(&nfo).unwrap();
    assert!(text.contains("<title>Possible Heist</title>"), "{text}");
    assert!(text.contains("<director>Cy Example</director>"), "{text}");
    assert!(text.contains("<role>The Planner</role>"), "{text}");
    assert!(text.contains("<mpaa>PG-13</mpaa>"), "{text}");
    assert_eq!(
        std::fs::read(folder.join("poster.jpg")).unwrap(),
        br#""poster bytes""#,
        "the kept cover, copied"
    );
    let listed = send(
        &app,
        "GET",
        &format!("/api/v3/extrafile?movieId={movie_id}"),
        None,
    )
    .await;
    let metadata: Vec<&str> = listed
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|extra| extra["type"] == "metadata")
        .map(|extra| extra["relativePath"].as_str().unwrap())
        .collect();
    assert_eq!(
        metadata,
        [
            "Possible.Heist.2021.1080p.BluRay.x264-GRP.nfo",
            "poster.jpg"
        ],
        "{}",
        listed.body
    );

    // Unchanged: a second scan leaves the NFO as it is; a watched mark is
    // kept when it is rewritten.
    std::fs::write(
        &nfo,
        text.replace("<watched>false</watched>", "<watched>true</watched>"),
    )
    .unwrap();
    run("RescanMovie", json!({"movieId": movie_id})).await;
    assert!(
        std::fs::read_to_string(&nfo)
            .unwrap()
            .contains("<watched>true</watched>"),
        "same hash: not rewritten"
    );

    // A rename takes the NFO along.
    sqlx::query(
        "UPDATE movie_naming_config SET rename_movies = true,
                standard_movie_format = '{Movie Title}'",
    )
    .execute(&pool)
    .await
    .unwrap();
    run("RenameMovie", json!({"movieIds": [movie_id]})).await;
    let renamed = folder.join("Possible Heist.nfo");
    assert!(renamed.exists() && !nfo.exists());
    assert!(folder.join("Possible Heist.mkv").exists());

    // Deleting the file recycles its NFO; the images stay.
    let file_id = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None)
        .await
        .body["movieFile"]["id"]
        .as_i64()
        .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/moviefile/{file_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert!(!renamed.exists());
    assert!(folder.join("poster.jpg").exists());
}

/// Metadata files already in a movie folder are recorded as their
/// consumers'; Emby (Legacy) and WDTV write theirs (D150).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn existing_and_player_metadata_for_movies(pool: PgPool) {
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 82000)")
        .execute(&pool)
        .await
        .unwrap();
    let covers = tempfile::tempdir().unwrap().keep();
    denkeeper_server::media_cover::use_root(covers);
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    for size in ["original", "w342", "w185"] {
        tmdb.serve(&format!("/t/p/{size}/poster.jpg"), json!("poster bytes"));
    }
    let client = tmdb_client(&tmdb);
    let app = app(pool.clone(), Some(client.clone()));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    let movie_id = added.body["id"].as_i64().unwrap();
    let folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let stem = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    std::fs::write(folder.join(format!("{stem}.mkv")), vec![7_u8; 2048]).unwrap();
    for (name, text) in [
        ("movie.nfo", "<movie><title>x</title></movie>"),
        ("clearlogo.png", "logo"),
        ("folder.jpg", "folder"),
        (&format!("{stem}.xml"), "<video><title>x</title></video>"),
        ("notes.nfo", "not Kodi's"),
    ] {
        std::fs::write(folder.join(name), text).unwrap();
    }
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);
    let run = |name: &'static str, body: Value| {
        let registry = &registry;
        async move {
            registry
                .get(name)
                .unwrap()
                .start(command(name, body))
                .await
                .unwrap()
        }
    };
    let rows = || async {
        sqlx::query_as::<_, (String, Option<String>, Option<String>, bool)>(
            "SELECT relative_path, consumer, metadata_type, movie_file_id IS NOT NULL
             FROM movie_extra_files WHERE kind = 'metadata' ORDER BY relative_path",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let row = |path: &str, consumer: &str, kind: &str, with_file: bool| {
        (
            path.to_owned(),
            Some(consumer.to_owned()),
            Some(kind.to_owned()),
            with_file,
        )
    };

    // Every consumer off: the files are found, nothing is written.
    run(
        "RefreshMovie",
        json!({"movieIds": [movie_id], "isNewMovie": true}),
    )
    .await;
    let xml = format!("{stem}.xml");
    assert_eq!(
        rows().await,
        [
            row(&xml, "RoksboxMetadata", "MovieMetadata", true),
            row("clearlogo.png", "XbmcMetadata", "MovieImage", false),
            row("folder.jpg", "WdtvMetadata", "MovieImage", false),
            row("movie.nfo", "XbmcMetadata", "MovieMetadata", true),
        ]
    );
    assert!(!folder.join("movie.xml").exists());

    sqlx::query(
        "UPDATE metadata_consumers SET enable = true
         WHERE library = 'movies'
           AND implementation IN ('MediaBrowserMetadata', 'WdtvMetadata')",
    )
    .execute(&pool)
    .await
    .unwrap();
    run("RescanMovie", json!({"movieId": movie_id})).await;
    let emby = std::fs::read_to_string(folder.join("movie.xml")).unwrap();
    assert!(emby.starts_with("<Movie>\n  <id>"), "{emby}");
    assert!(
        emby.contains("<LocalTitle>Possible Heist</LocalTitle>"),
        "{emby}"
    );
    let wdtv = std::fs::read_to_string(folder.join(&xml)).unwrap();
    assert!(
        wdtv.starts_with(&format!("<details>\n  <id>{movie_id}</id>")),
        "{wdtv}"
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("folder.jpg")).unwrap(),
        "folder",
        "an image there is left"
    );
    assert_eq!(
        rows().await,
        [
            row(&xml, "WdtvMetadata", "MovieMetadata", true),
            row("clearlogo.png", "XbmcMetadata", "MovieImage", false),
            row("folder.jpg", "WdtvMetadata", "MovieImage", false),
            row("movie.nfo", "XbmcMetadata", "MovieMetadata", true),
            row("movie.xml", "MediaBrowserMetadata", "MovieMetadata", true),
        ]
    );

    // A rename moves WDTV's file; Emby's `movie.xml` stays.
    sqlx::query(
        "UPDATE movie_naming_config SET rename_movies = true,
                standard_movie_format = '{Movie Title}'",
    )
    .execute(&pool)
    .await
    .unwrap();
    run("RenameMovie", json!({"movieIds": [movie_id]})).await;
    assert!(folder.join("Possible Heist.xml").exists());
    assert!(!folder.join(&xml).exists());
    assert!(folder.join("movie.xml").exists());
}

/// Radarr's manual import: a folder listed and judged, an item judged
/// again, files imported by `ManualImport` and `DownloadedMoviesScan`,
/// and a file already in the movie folder recorded in place (D151).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movies_are_imported_by_hand(pool: PgPool) {
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let client = tmdb_client(&tmdb);
    let app = app(pool.clone(), Some(client.clone()));
    let spec = Spec::load();
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    let movie_id = added.body["id"].as_i64().unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    sqlx::query(
        "UPDATE movie_naming_config SET rename_movies = true,
                standard_movie_format = '{Movie Title}'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(client), None);
    let run = |name: &'static str, body: Value| {
        let registry = &registry;
        async move { registry.get(name).unwrap().start(command(name, body)).await }
    };

    let downloads = tempfile::tempdir().unwrap();
    let release = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    let folder = downloads.path().join(release);
    std::fs::create_dir_all(&folder).unwrap();
    let video = folder.join(format!("{release}.mkv"));
    std::fs::write(&video, vec![1_u8; 4096]).unwrap();
    std::fs::write(folder.join(format!("{release}.sample.mkv")), vec![1_u8; 64]).unwrap();
    let stray = downloads.path().join("Unrelated.Film.1999.720p.mkv");
    std::fs::write(&stray, vec![1_u8; 512]).unwrap();

    // The folder: the movie's folder judged for it, the stray unknown.
    let listed = send(
        &app,
        "GET",
        &format!("/api/v3/manualimport?folder={}", downloads.path().display()),
        None,
    )
    .await;
    spec.check("get", "/api/v3/manualimport", listed.status, &listed.body);
    let items = listed.body.as_array().unwrap();
    let item = |name: &str| {
        items
            .iter()
            .find(|item| item["relativePath"].as_str().unwrap().ends_with(name))
            .unwrap_or_else(|| panic!("{name} in {}", listed.body))
    };
    let main = item(&format!("{release}.mkv"));
    assert_eq!(main["movie"]["id"], movie_id, "{main}");
    assert_eq!(main["folderName"], release);
    assert_eq!(main["quality"]["quality"]["name"], "Bluray-1080p");
    assert_eq!(main["rejections"], json!([]), "{main}");
    assert!(main["qualityWeight"].as_i64().unwrap() > 0);
    assert_eq!(
        item("sample.mkv")["rejections"],
        json!([{"reason": "Sample", "type": "permanent"}])
    );
    let unknown = item("Unrelated.Film.1999.720p.mkv");
    assert!(unknown.get("movie").is_none(), "{unknown}");
    assert_eq!(
        unknown["rejections"],
        json!([{"reason": "Unknown Movie", "type": "permanent"}])
    );

    // The stray judged again for the movie: its quality read, the movie's
    // language.
    let stray_path = stray.display().to_string();
    let again = send(
        &app,
        "POST",
        "/api/v3/manualimport",
        Some(json!([{"id": 1, "path": stray_path, "movieId": movie_id,
                     "quality": {"quality": {"id": 0}}, "languages": [{"id": 0}]}])),
    )
    .await;
    spec.check("post", "/api/v3/manualimport", again.status, &again.body);
    assert_eq!(again.body[0]["movie"]["id"], movie_id, "{}", again.body);
    assert_eq!(again.body[0]["quality"]["quality"]["name"], "WEBDL-720p");
    assert_eq!(
        again.body[0]["languages"],
        json!([{"id": 1, "name": "English"}])
    );
    let none = send(&app, "POST", "/api/v3/manualimport", Some(json!([]))).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let missing = send(
        &app,
        "POST",
        "/api/v3/manualimport",
        Some(json!([{"path": stray_path, "movieId": 99_999}])),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // `ManualImport` copies the pick in at the quality chosen.
    run(
        "ManualImport",
        json!({"files": [{"path": video.display().to_string(), "folderName": release,
                          "movieId": movie_id, "releaseGroup": "GRP",
                          "quality": {"quality": {"id": 6}, "revision": {"version": 1}},
                          "languages": [{"id": 1}]}],
               "importMode": "copy"}),
    )
    .await
    .unwrap();
    assert!(video.exists(), "copied, not moved");
    let imported = movie_folder.join("Possible Heist.mkv");
    assert!(imported.exists());
    let files = send(
        &app,
        "GET",
        &format!("/api/v3/moviefile?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(files.body[0]["quality"]["quality"]["name"], "Bluray-720p");
    assert_eq!(files.body[0]["releaseGroup"], "GRP");
    assert_eq!(
        files.body[0]["originalFilePath"],
        format!("{release}/{release}.mkv"),
        "from the grandparent folder"
    );
    let history = sqlx::query_scalar::<_, String>(
        "SELECT event_type::text FROM movie_history WHERE movie_id = $1 ORDER BY id",
    )
    .bind(i32::try_from(movie_id).unwrap())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(history, ["downloadFolderImported"]);

    // The movie's own listing: its file and another video beside it.
    let other = movie_folder.join("Possible Heist (Alternate Cut).mkv");
    std::fs::write(&other, vec![2_u8; 1024]).unwrap();
    let own = send(
        &app,
        "GET",
        &format!("/api/v3/manualimport?movieId={movie_id}"),
        None,
    )
    .await;
    spec.check("get", "/api/v3/manualimport", own.status, &own.body);
    let own = own.body.as_array().unwrap();
    assert_eq!(own.len(), 2, "{own:?}");
    assert_eq!(own[0]["relativePath"], "Possible Heist.mkv");
    assert!(own[0]["movieFileId"].as_i64().is_some());
    assert!(own[1].get("movieFileId").is_none());
    let unknown_movie = send(&app, "GET", "/api/v3/manualimport?movieId=99999", None).await;
    assert_eq!(unknown_movie.status, StatusCode::NOT_FOUND);

    // A file already in the folder is recorded where it is.
    run(
        "ManualImport",
        json!({"files": [{"path": other.display().to_string(), "movieId": movie_id,
                          "quality": {"quality": {"id": 7}}}]}),
    )
    .await
    .unwrap();
    assert!(other.exists() && imported.exists(), "nothing moved");
    let files = send(
        &app,
        "GET",
        &format!("/api/v3/moviefile?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(
        files.body[0]["relativePath"],
        "Possible Heist (Alternate Cut).mkv"
    );
    let reasons = sqlx::query_scalar::<_, String>(
        "SELECT data->>'reason' FROM movie_history
         WHERE movie_id = $1 AND event_type = 'movieFileDeleted'",
    )
    .bind(i32::try_from(movie_id).unwrap())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(reasons, ["ManualOverride"]);

    // `DownloadedMoviesScan` moves a better release in and removes its
    // folder.
    let proper = "Possible.Heist.2021.2160p.BluRay.x265-GRP2";
    let second = downloads.path().join(proper);
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join(format!("{proper}.mkv")), vec![3_u8; 8192]).unwrap();
    let file_id = files.body[0]["id"].as_i64().unwrap();
    send(
        &app,
        "DELETE",
        &format!("/api/v3/moviefile/{file_id}"),
        None,
    )
    .await;
    // The file the in-place record replaced is left untracked; a release
    // can't take its name while it is there.
    std::fs::remove_file(&imported).unwrap();
    let message = run(
        "DownloadedMoviesScan",
        json!({"path": second.display().to_string(), "importMode": "move"}),
    )
    .await
    .unwrap();
    assert!(message.unwrap().starts_with("Manually imported 1 files"));
    assert!(!second.exists(), "the emptied download folder is gone");
    assert!(movie_folder.join("Possible Heist.mkv").exists());
    assert!(
        run("DownloadedMoviesScan", json!({"path": "/nowhere/at/all"}))
            .await
            .is_err()
    );

    // D192: manual import and a movie's extra versions. A file named for
    // a version isn't listed as one of the movie's own, nor recorded as
    // its main file.
    let movie = i32::try_from(movie_id).unwrap();
    let any_profile: i32 =
        sqlx::query_scalar("SELECT id FROM movie_quality_profiles ORDER BY id LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    denkeeper_db::movies::add_movie_version(&pool, movie, "4K", any_profile, true)
        .await
        .unwrap();
    let four_k = movie_folder.join("Possible Heist - 4K.mkv");
    std::fs::write(&four_k, vec![4_u8; 2048]).unwrap();
    let own = send(
        &app,
        "GET",
        &format!("/api/v3/manualimport?movieId={movie_id}"),
        None,
    )
    .await;
    assert!(
        own.body
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["relativePath"] != "Possible Heist - 4K.mkv"),
        "{}",
        own.body
    );
    let main_file = denkeeper_db::movies::movie_files(&pool, Some(&[movie]), None)
        .await
        .unwrap();
    assert_eq!(main_file.len(), 1);
    assert!(
        run(
            "ManualImport",
            json!({"files": [{"path": four_k.display().to_string(), "movieId": movie_id,
                              "quality": {"quality": {"id": 7}}}]}),
        )
        .await
        .is_err(),
        "a version's file isn't the main one"
    );
    assert_eq!(
        denkeeper_db::movies::movie_files(&pool, Some(&[movie]), None)
            .await
            .unwrap(),
        main_file
    );

    // A download grabbed for a version goes to the version's own file,
    // judged by the version and named with its ending, when a client's
    // script asks for it (DownloadedMoviesScan with its id) as when the
    // queue imports it; the main file stays.
    let remux = denkeeper_db::movies::add_movie_version(&pool, movie, "Remux", any_profile, true)
        .await
        .unwrap();
    let nzb_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": downloads.path().display().to_string()});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let versioned = "Possible.Heist.2021.1080p.BluRay.x264-VER";
    let version_folder = downloads.path().join(versioned);
    std::fs::create_dir_all(&version_folder).unwrap();
    std::fs::write(
        version_folder.join(format!("{versioned}.mkv")),
        vec![5_u8; 4096],
    )
    .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let tracked = denkeeper_db::downloads::record_movie_grab(
        &mut connection,
        &denkeeper_db::downloads::MovieGrab {
            download_client_id: client_id,
            download_id: "remux-dl".to_owned(),
            protocol: denkeeper_profiles::DownloadProtocol::Usenet,
            title: versioned.to_owned(),
            indexer: "Usenet films".to_owned(),
            movie_id: movie,
        },
    )
    .await
    .unwrap();
    denkeeper_db::movies::link_download_version(&mut connection, tracked, Some(remux))
        .await
        .unwrap();
    drop(connection);
    let message = run(
        "DownloadedMoviesScan",
        json!({"path": version_folder.display().to_string(), "downloadClientId": "remux-dl",
               "importMode": "copy"}),
    )
    .await
    .unwrap();
    assert!(
        message
            .as_deref()
            .is_some_and(|message| message.starts_with("Manually imported 1 files")),
        "{message:?}"
    );
    let version_files = denkeeper_db::movies::movie_version_files(&pool, &[movie])
        .await
        .unwrap();
    assert_eq!(version_files.len(), 1, "{version_files:?}");
    assert_eq!(version_files[0].version_id, remux);
    assert_eq!(
        version_files[0].file.relative_path,
        "Possible Heist - Remux.mkv"
    );
    assert!(movie_folder.join("Possible Heist - Remux.mkv").exists());
    assert_eq!(
        denkeeper_db::movies::movie_files(&pool, Some(&[movie]), None)
            .await
            .unwrap(),
        main_file,
        "the main file as it was"
    );
    assert_eq!(
        denkeeper_db::movies::movie_version_history(&pool, remux)
            .await
            .unwrap()
            .iter()
            .filter(|row| row.event_type == MovieHistoryEvent::DownloadFolderImported)
            .count(),
        1,
        "the version's history"
    );
    // One path is one version's file: the main's can't take the
    // version's (migration 125).
    let doubled = sqlx::query("UPDATE movie_files SET relative_path = $1 WHERE movie_id = $2")
        .bind("Possible Heist - Remux.mkv")
        .bind(movie)
        .execute(&pool)
        .await;
    assert!(doubled.is_err(), "{doubled:?}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_look_at_the_movie_feeds_fetches_one_page(pool: PgPool) {
    let app = app(pool.clone(), None);
    let fake = indexer_support::FakeIndexer::start().await;
    fake.with(|state| {
        // Pages of two: the four-item feed is a full page, so a sync with
        // an old mark would page on.
        state.caps = MOVIE_CAPS.replace(r#"max="100" default="100""#, r#"max="2" default="2""#);
        state.feed = MOVIE_FEED.to_owned();
    });
    let settings = json!({"baseUrl": fake.base_url(), "apiPath": "/api", "apiKey": "movie-key",
                          "categories": [2000]});
    let indexer = denkeeper_db::indexers::insert_indexer(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::indexers::IndexerDefinition {
            name: "Usenet films".to_owned(),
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
    let old = denkeeper_db::indexers::RssSyncRelease {
        // Whole seconds: PostgreSQL keeps microseconds.
        publish_date: chrono::DateTime::from_timestamp(1_451_606_400, 0).unwrap(),
        guid: "long-ago".to_owned(),
    };
    denkeeper_db::indexers::record_rss_release(&pool, indexer, &old)
        .await
        .unwrap();

    let feeds = send(&app, "GET", "/api/v3/release", None).await;
    assert_eq!(feeds.status, StatusCode::OK, "{}", feeds.body);
    let pages = fake
        .requests()
        .into_iter()
        .filter(|query| !query.contains("t=caps"))
        .count();
    assert_eq!(
        pages, 1,
        "a look at the feeds pages back to the mark (D192)"
    );
    let kept = denkeeper_db::indexers::last_rss_release(&pool, indexer)
        .await
        .unwrap();
    assert_eq!(kept, Some(old), "a look at the feeds moves no mark");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_is_searched_as_radarr_searches(pool: PgPool) {
    let spec = Spec::load();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();

    let fake = indexer_support::FakeIndexer::start().await;
    let downloads = format!("{}/download", fake.base_url());
    fake.with(|state| {
        state.caps = MOVIE_CAPS.to_owned();
        state.feed = MOVIE_FEED.replace("http://example.invalid", &downloads);
        state.files.push((
            "bluray.nzb".to_owned(),
            br#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file subject="a"/></nzb>"#
                .to_vec(),
        ));
    });
    let settings = json!({"baseUrl": fake.base_url(), "apiPath": "/api", "apiKey": "movie-key",
                          "categories": [2000]});
    denkeeper_db::indexers::insert_indexer(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::indexers::IndexerDefinition {
            name: "Usenet films".to_owned(),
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

    // Radarr's `FreeSpaceSpecification` reads the importing switch: with
    // it on, a minimum no disk has rejects nothing.
    let mut media = send(&app, "GET", "/api/v3/config/mediamanagement", None)
        .await
        .body;
    media["skipFreeSpaceCheckWhenImporting"] = json!(true);
    media["minimumFreeSpaceWhenImporting"] = json!(2_000_000_000);
    let saved = send(&app, "PUT", "/api/v3/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let found = send(
        &app,
        "GET",
        &format!("/api/v3/release?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    spec.check("get", "/api/v3/release", found.status, &found.body);
    // Radarr's id search, both ids at once; the title tier isn't needed.
    let searches: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|query| !query.contains("t=caps"))
        .collect();
    assert!(
        searches[0].starts_with("t=movie&cat=2000&extended=1&apikey=movie-key&offset=0&limit=100")
            && searches[0].ends_with("&tmdbid=910001&imdbid=9100010"),
        "{searches:?}"
    );
    assert!(searches.iter().all(|query| !query.contains("q=")));

    let releases = found.body.as_array().unwrap();
    let titles: Vec<&str> = releases
        .iter()
        .map(|r| r["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Possible.Heist.2021.1080p.BluRay.x264-GRP",
            "Possible.Heist.2021.720p.WEB-DL.DD5.1.H.264-GRP",
            "Another.Film.2019.1080p.BluRay.x264-GRP",
            "random-garbage",
        ],
        "the searched movie's best first, then the others in order"
    );
    let best = &releases[0];
    assert_eq!(best["approved"], true, "{best}");
    assert_eq!(best["mappedMovieId"], movie_id);
    assert_eq!(best["movieRequested"], true);
    assert_eq!(best["downloadAllowed"], true);
    assert_eq!(best["quality"]["quality"]["name"], "Bluray-1080p");
    assert_eq!(best["tmdbId"], 910_001);
    assert_eq!(best["releaseGroup"], "GRP");
    assert_eq!(best["movieTitles"], json!(["Possible Heist"]));
    assert_eq!(
        best["languages"],
        json!([{"id": 1, "name": "English"}, {"id": 2, "name": "French"}]),
        "the indexer's languages, as Radarr's"
    );
    assert_eq!(best["releaseWeight"], 0);
    assert_eq!(best["indexer"], "Usenet films");
    assert_eq!(best["protocol"], "usenet");
    assert_eq!(releases[1]["rejected"], true);
    assert_eq!(
        releases[1]["rejections"],
        json!(["WEBDL-720p is not wanted in profile"])
    );
    assert_eq!(
        releases[2]["rejections"],
        json!(["Unknown Movie. Unable to match to correct movie using release title."])
    );
    assert_eq!(releases[2]["mappedMovieId"], Value::Null);
    assert_eq!(releases[2]["downloadAllowed"], false);
    assert_eq!(
        releases[3]["rejections"],
        json!(["Unable to parse release"])
    );
    assert_eq!(releases[3]["quality"]["quality"]["name"], "Unknown");

    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert!(shown.body["lastSearchTime"].is_string(), "{}", shown.body);

    // Grabbing: the movies' usenet blackhole takes the NZB.
    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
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
    let posted = json!({"guid": "bluray", "indexerId": best["indexerId"], "title": best["title"]});
    let grabbed = send(&app, "POST", "/api/v3/release", Some(posted.clone())).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(grabbed.body, posted, "the request, echoed");
    assert!(
        nzb_folder
            .path()
            .join("Possible.Heist.2021.1080p.BluRay.x264-GRP.nzb")
            .exists()
    );
    let (event, quality, title, data): (String, i32, String, Value) = sqlx::query_as(
        "SELECT event_type::text, quality_id, source_title, data FROM movie_history WHERE movie_id = $1",
    )
    .bind(i32::try_from(movie_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (event.as_str(), quality, title.as_str()),
        ("grabbed", 7, "Possible.Heist.2021.1080p.BluRay.x264-GRP")
    );
    assert_eq!(data["downloadClient"], "UsenetBlackhole");
    assert_eq!(data["downloadClientName"], "Film drop");
    assert_eq!(data["movieMatchType"], "Id", "the indexer's TMDB id");
    assert_eq!(data["releaseSource"], "InteractiveSearch");
    assert_eq!(data["tmdbId"], "910001");
    assert_eq!(data["protocol"], "1");
    assert_eq!(data["indexerFlags"], "0");
    let tracked: i64 = sqlx::query_scalar("SELECT count(*) FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(tracked, 0, "a blackhole gives no download to track");

    // D186: an extra version is judged on its own: its profile, its
    // downloads and its history, which the main judge leaves out.
    {
        use denkeeper_server::movie_search::movie_release_search::{
            load_movie, load_movie_version,
        };
        let id = i32::try_from(movie_id).unwrap();
        let profile: i32 =
            sqlx::query_scalar("SELECT id FROM movie_quality_profiles ORDER BY id DESC LIMIT 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        let version = denkeeper_db::movies::add_movie_version(&pool, id, "2160p", profile, true)
            .await
            .unwrap();
        let client: i32 =
            sqlx::query_scalar("SELECT id FROM download_clients WHERE library = 'movies' LIMIT 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        let mut connection = pool.acquire().await.unwrap();
        for (download, linked) in [("main-dl", None), ("version-dl", Some(version))] {
            let tracked = denkeeper_db::downloads::record_movie_grab(
                &mut connection,
                &denkeeper_db::downloads::MovieGrab {
                    download_client_id: client,
                    download_id: download.to_owned(),
                    protocol: denkeeper_profiles::DownloadProtocol::Usenet,
                    title: "Possible.Heist.2021.2160p.BluRay.x265-UHD".to_owned(),
                    indexer: "Usenet films".to_owned(),
                    movie_id: id,
                },
            )
            .await
            .unwrap();
            denkeeper_db::movies::link_download_version(&mut connection, tracked, linked)
                .await
                .unwrap();
        }
        let grab_row: i32 = sqlx::query_scalar(
            "INSERT INTO movie_history (movie_id, event_type, quality_id, source_title, data)
             VALUES ($1, 'grabbed', 19, 'Possible.Heist.2021.2160p.BluRay.x265-UHD', '{}')
             RETURNING id",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        denkeeper_db::movies::link_history_version(&pool, grab_row, version)
            .await
            .unwrap();
        drop(connection);
        let main = load_movie(&pool, id).await.unwrap().unwrap();
        let extra = load_movie_version(&pool, id, version)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(main.judge.queued.len(), 1, "the main download only");
        assert_eq!(extra.judge.queued.len(), 1, "the version's download only");
        assert!(
            main.history.iter().all(|row| row.id != grab_row),
            "not the main's"
        );
        assert_eq!(
            extra.history.iter().map(|row| row.id).collect::<Vec<_>>(),
            [grab_row]
        );
        assert_eq!(extra.judge.profile.id, profile);
        assert_eq!(extra.version.as_ref().unwrap().name, "2160p");
        assert!(
            load_movie_version(&pool, id, version + 1)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            denkeeper_db::movies::version_downloads_in_queue(&pool, version)
                .await
                .unwrap(),
            1
        );
        // D192: the version's grabs and the main's don't take each
        // other's downloads: the movie's tracked downloads say whose each
        // is, and a grab recording one checks it.
        let tracked = denkeeper_db::movies::movie_tracked_downloads(&pool, id)
            .await
            .unwrap();
        assert_eq!(
            tracked
                .iter()
                .map(|row| (row.download_id.as_str(), row.version_id))
                .collect::<Vec<_>>(),
            [("main-dl", None), ("version-dl", Some(version))]
        );
        let mut connection = pool.acquire().await.unwrap();
        assert_eq!(
            denkeeper_db::movies::tracked_download_owner(&mut connection, id, client, "version-dl")
                .await
                .unwrap(),
            Some(denkeeper_db::movies::DownloadOwner::Version(version))
        );
        assert_eq!(
            denkeeper_db::movies::tracked_download_owner(&mut connection, id, client, "main-dl")
                .await
                .unwrap(),
            Some(denkeeper_db::movies::DownloadOwner::Main)
        );
        assert_eq!(
            denkeeper_db::movies::tracked_download_owner(&mut connection, id, client, "none")
                .await
                .unwrap(),
            None
        );
        drop(connection);
        // The queue keeps the version: refused, counted under the
        // version's lock (D192), until its download is done.
        assert_eq!(
            denkeeper_db::movies::delete_movie_version(&pool, id, version)
                .await
                .unwrap(),
            denkeeper_db::movies::MovieVersionDeletion::InQueue
        );
        sqlx::query(
            "UPDATE tracked_downloads SET state = 'imported' WHERE download_id = 'version-dl'",
        )
        .execute(&pool)
        .await
        .unwrap();
        // Removing the version takes its history along, so nothing of it
        // reads as the main's afterwards; its downloads stay, unlinked.
        assert_eq!(
            denkeeper_db::movies::delete_movie_version(&pool, id, version)
                .await
                .unwrap(),
            denkeeper_db::movies::MovieVersionDeletion::Deleted
        );
        let left: Vec<String> = sqlx::query_scalar(
            "SELECT download_id FROM tracked_downloads WHERE download_id LIKE '%-dl'",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(left, ["main-dl", "version-dl"]);
        let links: i64 = sqlx::query_scalar("SELECT count(*) FROM tracked_download_versions")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(links, 0, "unlinked");
        let history: i64 = sqlx::query_scalar("SELECT count(*) FROM movie_history WHERE id = $1")
            .bind(grab_row)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(history, 0);
        sqlx::query("DELETE FROM tracked_downloads WHERE download_id IN ('main-dl', 'version-dl')")
            .execute(&pool)
            .await
            .unwrap();
    }
    let unknown_movie = send(
        &app,
        "POST",
        "/api/v3/release",
        Some(json!({"guid": "other", "indexerId": best["indexerId"]})),
    )
    .await;
    assert_eq!(unknown_movie.status, StatusCode::NOT_FOUND);
    assert_eq!(
        unknown_movie.body["message"],
        "Unable to find matching movie, will need to be manually provided"
    );
    let expired = send(
        &app,
        "POST",
        "/api/v3/release",
        Some(json!({"guid": "nothing", "indexerId": 1})),
    )
    .await;
    assert_eq!(expired.status, StatusCode::NOT_FOUND);
    let invalid = send(&app, "POST", "/api/v3/release", Some(json!({"guid": ""}))).await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);

    // The grab in the history, Radarr's shape.
    let history = send(&app, "GET", "/api/v3/history?includeMovie=true", None).await;
    assert_eq!(history.status, StatusCode::OK, "{}", history.body);
    spec.check("get", "/api/v3/history", history.status, &history.body);
    assert_eq!(history.body["totalRecords"], 1);
    assert_eq!(history.body["sortKey"], "date");
    let grab = &history.body["records"][0];
    assert_eq!(grab["eventType"], "grabbed");
    assert_eq!(grab["movieId"], movie_id);
    assert_eq!(grab["quality"]["quality"]["id"], 7);
    assert_eq!(grab["languages"][0]["name"], "English");
    assert_eq!(grab["movie"]["id"], movie_id);
    assert_eq!(grab["data"]["indexer"], "Usenet films");
    assert!(grab.get("downloadId").is_none(), "a blackhole gives none");
    let filtered = send(&app, "GET", "/api/v3/history?eventType=4", None).await;
    assert_eq!(filtered.body["totalRecords"], 0, "no failures");
    let by_quality = send(&app, "GET", "/api/v3/history?quality=7&languages=1", None).await;
    assert_eq!(by_quality.body["totalRecords"], 1);
    let of_movie = send(
        &app,
        "GET",
        &format!("/api/v3/history/movie?movieId={movie_id}&eventType=grabbed"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/history/movie",
        of_movie.status,
        &of_movie.body,
    );
    assert_eq!(of_movie.body.as_array().unwrap().len(), 1);
    assert!(of_movie.body[0].get("movie").is_none());
    let since = send(
        &app,
        "GET",
        "/api/v3/history/since?date=2000-01-01T00:00:00Z&eventType=1",
        None,
    )
    .await;
    spec.check("get", "/api/v3/history/since", since.status, &since.body);
    assert_eq!(since.body.as_array().unwrap().len(), 1);
    let unknown_event = send(
        &app,
        "GET",
        "/api/v3/history/movie?movieId=1&eventType=nope",
        None,
    )
    .await;
    assert_eq!(unknown_event.status, StatusCode::BAD_REQUEST);

    // A blocklisted release: rejected, listed, then removed.
    let mut transaction = pool.begin().await.unwrap();
    let blocked = denkeeper_db::movies::NewMovieBlocklist {
        movie_id: i32::try_from(movie_id).unwrap(),
        source_title: "Possible.Heist.2021.720p.WEB-DL.DD5.1.H.264-GRP".to_owned(),
        quality_id: 3,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
        published_date: Some(
            chrono::DateTime::parse_from_rfc3339("2026-03-14T21:10:42Z")
                .unwrap()
                .into(),
        ),
        size: Some(4_294_967_296),
        protocol: "usenet".to_owned(),
        indexer: Some("Usenet films".to_owned()),
        indexer_flags: 0,
        message: Some("Manually marked as failed".to_owned()),
        torrent_info_hash: None,
    };
    let blocked_id = blocked.insert(&mut transaction).await.unwrap();
    transaction.commit().await.unwrap();
    let again = send(
        &app,
        "GET",
        &format!("/api/v3/release?movieId={movie_id}"),
        None,
    )
    .await;
    let by_guid = |guid: &str| {
        again
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["guid"] == guid)
            .unwrap()
            .clone()
    };
    let web = by_guid("web");
    assert!(
        web["rejections"]
            .as_array()
            .unwrap()
            .contains(&json!("Release is blocklisted")),
        "{web}"
    );
    assert!(web.get("history").is_none());
    let bluray = by_guid("bluray");
    assert!(bluray["history"]["grabbed"].is_string(), "{bluray}");
    assert!(bluray["history"].get("failed").is_none());
    let blocklist = send(
        &app,
        "GET",
        "/api/v3/blocklist?sortKey=movieMetadata.sortTitle",
        None,
    )
    .await;
    assert_eq!(blocklist.status, StatusCode::OK, "{}", blocklist.body);
    spec.check(
        "get",
        "/api/v3/blocklist",
        blocklist.status,
        &blocklist.body,
    );
    assert_eq!(blocklist.body["sortKey"], "movieMetadata.sortTitle");
    let row = &blocklist.body["records"][0];
    assert_eq!(row["protocol"], "usenet");
    assert_eq!(row["quality"]["quality"]["id"], 3);
    assert_eq!(row["movie"]["id"], movie_id);
    let torrents = send(&app, "GET", "/api/v3/blocklist?protocols=torrent", None).await;
    assert_eq!(torrents.body["totalRecords"], 0);
    let of_movie = send(
        &app,
        "GET",
        &format!("/api/v3/blocklist/movie?movieId={movie_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/blocklist/movie",
        of_movie.status,
        &of_movie.body,
    );
    assert_eq!(of_movie.body.as_array().unwrap().len(), 1);
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v3/blocklist/{blocked_id}"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK);
    let bulk = send(
        &app,
        "DELETE",
        "/api/v3/blocklist/bulk",
        Some(json!({"ids": [blocked_id]})),
    )
    .await;
    assert_eq!(
        (bulk.status, bulk.body.clone()),
        (StatusCode::OK, json!({}))
    );
    let empty = send(&app, "GET", "/api/v3/blocklist", None).await;
    assert_eq!(empty.body["totalRecords"], 0);

    // `ClearBlocklist` empties the movies' when sent to /api/v3/command
    // (its `library` argument), and only the shows' without one.
    let mut transaction = pool.begin().await.unwrap();
    blocked.insert(&mut transaction).await.unwrap();
    transaction.commit().await.unwrap();
    let registry = denkeeper_server::commands::registry(pool.clone(), None, None);
    let clear = registry.get("ClearBlocklist").unwrap();
    let shows = clear
        .start(command("ClearBlocklist", json!({})))
        .await
        .unwrap();
    assert_eq!(
        shows.as_deref(),
        Some("0 blocklist item(s) removed"),
        "the shows' blocklist alone"
    );
    let cleared = clear
        .start(command("ClearBlocklist", json!({"library": "movies"})))
        .await
        .unwrap();
    assert_eq!(
        cleared.as_deref(),
        Some("1 blocklist item(s) removed"),
        "the movie's row is counted"
    );
    let cleared = send(&app, "GET", "/api/v3/blocklist", None).await;
    assert_eq!(
        cleared.body["totalRecords"], 0,
        "the movie blocklist is empty: {}",
        cleared.body
    );

    // Pushed releases: judged as RSS, held by the delay, grabbed once free.
    sqlx::query("DELETE FROM movie_history")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE movie_delay_profiles SET usenet_delay = 60")
        .execute(&pool)
        .await
        .unwrap();
    let pushed = |title: &str| {
        json!({"title": title, "downloadUrl": format!("{downloads}/bluray.nzb"),
               "protocol": "usenet", "publishDate": chrono::Utc::now().to_rfc3339(),
               "indexer": "Usenet films", "size": 10_737_418_240_i64})
    };
    let invalid = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(json!({"protocol": "usenet"})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let held = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.BluRay.x264-PUSH")),
    )
    .await;
    assert_eq!(held.status, StatusCode::OK, "{}", held.body);
    spec.check("post", "/api/v3/release/push", held.status, &held.body);
    assert_eq!(
        held.body[0]["rejections"],
        json!(["Waiting for better quality release"])
    );
    assert_eq!(held.body[0]["temporarilyRejected"], true);
    assert_eq!(
        held.body[0]["indexerId"], best["indexerId"],
        "resolved by name"
    );
    let pending: Vec<(String, Option<i32>)> =
        sqlx::query_as("SELECT reason, indexer_id FROM movie_pending_releases")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0, "delay");
    // The held release is in the movie queue until its delay is over.
    let queue = send(&app, "GET", "/api/v3/queue?includeMovie=true", None).await;
    assert_eq!(queue.status, StatusCode::OK, "{}", queue.body);
    spec.check("get", "/api/v3/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    let held_item = &queue.body["records"][0];
    assert_eq!(held_item["status"], "delay");
    assert_eq!(held_item["trackedDownloadState"], "downloading");
    assert_eq!(held_item["movieId"], movie_id);
    assert_eq!(held_item["movie"]["id"], movie_id);
    assert_eq!(held_item["quality"]["quality"]["name"], "Bluray-1080p");
    assert_eq!(held_item["indexer"], "Usenet films");
    assert!(held_item.get("downloadId").is_none());
    assert!(held_item["estimatedCompletionTime"].is_string());
    let counts = send(&app, "GET", "/api/v3/queue/status", None).await;
    spec.check("get", "/api/v3/queue/status", counts.status, &counts.body);
    assert_eq!(
        (
            counts.body["totalCount"].clone(),
            counts.body["count"].clone()
        ),
        (json!(1), json!(1))
    );
    let details = send(
        &app,
        "GET",
        &format!("/api/v3/queue/details?movieId={movie_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/queue/details",
        details.status,
        &details.body,
    );
    assert_eq!(details.body.as_array().unwrap().len(), 1);
    assert!(details.body[0].get("movie").is_none());
    sqlx::query("UPDATE movie_delay_profiles SET usenet_delay = 0")
        .execute(&pool)
        .await
        .unwrap();
    let waiting = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-PUSH")),
    )
    .await;
    assert_eq!(
        waiting.body[0]["rejections"],
        json!([
            "Release containing at least one matching movie is already pending, delaying pushed release"
        ]),
        "{}",
        waiting.body
    );
    sqlx::query("DELETE FROM movie_pending_releases")
        .execute(&pool)
        .await
        .unwrap();
    let grabbed = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.BluRay.x264-PUSH")),
    )
    .await;
    assert_eq!(grabbed.body[0]["approved"], true, "{}", grabbed.body);
    assert!(
        nzb_folder
            .path()
            .join("Possible.Heist.2021.1080p.BluRay.x264-PUSH.nzb")
            .exists()
    );
    let source: String = sqlx::query_scalar(
        "SELECT data->>'releaseSource' FROM movie_history ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(source, "ReleasePush");
    let unknown = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Some.Unknown.Film.1999.1080p.BluRay.x264-GRP")),
    )
    .await;
    assert_eq!(
        unknown.body[0]["rejections"],
        json!(["Unknown Movie. Unable to match to existing movie in Library using release title."])
    );
    let unparsed = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("garbage")),
    )
    .await;
    assert_eq!(unparsed.status, StatusCode::BAD_REQUEST);
    // Radarr's BlockedIndexerSpecification: a push from the indexer while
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
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-PUSH")),
    )
    .await;
    assert_eq!(blocked.status, StatusCode::OK, "{}", blocked.body);
    let message = "Indexer Usenet films is blocked till 1/1/2099 12:00:00 PM due to failures, \
                   cannot grab release.";
    assert!(
        blocked.body[0]["rejections"]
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
    sqlx::query("DELETE FROM movie_pending_releases")
        .execute(&pool)
        .await
        .unwrap();

    // The movie client's poll: a download in the watch folder is matched to
    // the movie by its title and shown in the movie queue, not the shows'.
    let folder = watch_folder
        .path()
        .join("Possible.Heist.2021.1080p.BluRay.x264-OTHER");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("movie.mkv"), b"film").unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let tracked: (Option<i32>, String) = sqlx::query_as(
        "SELECT movie_id, state FROM tracked_downloads WHERE title LIKE 'Possible.Heist%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        tracked,
        (
            Some(i32::try_from(movie_id).unwrap()),
            "downloading".to_owned()
        )
    );
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    spec.check("get", "/api/v3/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    let item = &queue.body["records"][0];
    assert_eq!(item["movieId"], movie_id);
    assert_eq!(item["status"], "downloading");
    assert_eq!(item["trackedDownloadStatus"], "ok");
    assert_eq!(item["statusMessages"], json!([]));
    assert_eq!(item["downloadClient"], "Film drop");
    assert_eq!(item["quality"]["quality"]["name"], "Bluray-1080p");
    assert!(item["downloadId"].is_string());
    let shows = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(
        shows.body["totalRecords"], 0,
        "the shows' queue has its own"
    );
    // Radarr's QueueSpecification: the queued download meets the cutoff.
    sqlx::query("DELETE FROM movie_history")
        .execute(&pool)
        .await
        .unwrap();
    let queued = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-PUSH")),
    )
    .await;
    assert_eq!(
        queued.body[0]["rejections"],
        json!(["Quality for release in queue already meets cutoff: Bluray-1080p v1"]),
        "{}",
        queued.body
    );

    // Removing from the movie queue. A download Denkeeper grabbed is failed
    // when blocklisted, here without a search for a replacement.
    let movie = i32::try_from(movie_id).unwrap();
    let (tracked_id, download_id): (i32, String) = sqlx::query_as(
        "SELECT id, download_id FROM tracked_downloads WHERE title LIKE 'Possible.Heist%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::NewMovieHistory {
        movie_id: movie,
        event_type: MovieHistoryEvent::Grabbed,
        quality_id: 7,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        source_title: "Possible.Heist.2021.1080p.BluRay.x264-OTHER".to_owned(),
        download_id: Some(download_id.clone()),
        languages: vec![1],
        data: json!({"indexer": "Usenet films", "protocol": "1", "size": "4",
                     "publishedDate": "2026-12-01T00:00:00Z", "releaseSource": "Rss"}),
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    let failed = send(
        &app,
        "DELETE",
        &format!(
            "/api/v3/queue/{tracked_id}?removeFromClient=false&blocklist=true&skipRedownload=true"
        ),
        None,
    )
    .await;
    assert_eq!(failed.status, StatusCode::OK, "{}", failed.body);
    spec.check("delete", "/api/v3/queue/{id}", failed.status, &failed.body);
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads WHERE id = $1")
        .bind(tracked_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "failed");
    let blocked: (String, Option<String>) = sqlx::query_as(
        "SELECT source_title, message FROM movie_blocklist ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        blocked,
        (
            "Possible.Heist.2021.1080p.BluRay.x264-OTHER".to_owned(),
            Some("Manually marked as failed".to_owned())
        )
    );
    let searches = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM commands WHERE name = 'MoviesSearch'")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert_eq!(searches().await, 0, "skipRedownload");
    let gone = send(&app, "DELETE", &format!("/api/v3/queue/{tracked_id}"), None).await;
    assert_eq!(
        gone.status,
        StatusCode::NOT_FOUND,
        "failed, out of the queue"
    );

    // Neither removed nor blocklisted: ignored, with a history row.
    let second = watch_folder
        .path()
        .join("Possible.Heist.2021.720p.BluRay.x264-OTHER");
    std::fs::create_dir(&second).unwrap();
    std::fs::write(second.join("movie.mkv"), b"film").unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    let second_id = queue.body["records"][0]["id"].as_i64().unwrap();
    let ignored = send(
        &app,
        "DELETE",
        &format!("/api/v3/queue/{second_id}?removeFromClient=false"),
        None,
    )
    .await;
    assert_eq!(ignored.status, StatusCode::OK, "{}", ignored.body);
    let ignored_event: (String, Value) =
        sqlx::query_as("SELECT event_type::text, data FROM movie_history ORDER BY id DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(ignored_event.0, "downloadIgnored");
    assert_eq!(ignored_event.1["message"], "Manually ignored");
    assert_eq!(ignored_event.1["downloadClientName"], "Film drop");
    let empty = send(&app, "GET", "/api/v3/queue", None).await;
    assert_eq!(empty.body["totalRecords"], 0, "{}", empty.body);

    // A held release grabbed from the queue.
    sqlx::query("UPDATE movie_delay_profiles SET usenet_delay = 60")
        .execute(&pool)
        .await
        .unwrap();
    let held = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.BluRay.x264-HELD")),
    )
    .await;
    assert_eq!(held.body[0]["temporarilyRejected"], true, "{}", held.body);
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    let pending_id = queue.body["records"][0]["id"].as_i64().unwrap();
    let missing = send(&app, "POST", "/api/v3/queue/grab/12345", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let taken = send(
        &app,
        "POST",
        &format!("/api/v3/queue/grab/{pending_id}"),
        None,
    )
    .await;
    assert_eq!(taken.status, StatusCode::OK, "{}", taken.body);
    spec.check("post", "/api/v3/queue/grab/{id}", taken.status, &taken.body);
    assert!(
        nzb_folder
            .path()
            .join("Possible.Heist.2021.1080p.BluRay.x264-HELD.nzb")
            .exists()
    );
    let held_left: i64 = sqlx::query_scalar("SELECT count(*) FROM movie_pending_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(held_left, 0);

    // That grab marked failed from the history: blocklisted, and the movie
    // searched again (the download client settings' default).
    let grab_id: i32 = sqlx::query_scalar(
        "SELECT id FROM movie_history WHERE event_type = 'grabbed' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let marked = send(
        &app,
        "POST",
        &format!("/api/v3/history/failed/{grab_id}"),
        None,
    )
    .await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);
    spec.check(
        "post",
        "/api/v3/history/failed/{id}",
        marked.status,
        &marked.body,
    );
    assert_eq!(marked.body, json!({}));
    assert_eq!(searches().await, 1);
    let blocked_title: String =
        sqlx::query_scalar("SELECT source_title FROM movie_blocklist ORDER BY id DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(blocked_title, "Possible.Heist.2021.1080p.BluRay.x264-HELD");
    let unknown_row = send(&app, "POST", "/api/v3/history/failed/99999", None).await;
    assert_eq!(unknown_row.status, StatusCode::NOT_FOUND);

    // A held release removed with a blocklist.
    send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.BluRay.x264-AGAIN")),
    )
    .await;
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    let again_id = queue.body["records"][0]["id"].as_i64().unwrap();
    let not_found = send(
        &app,
        "DELETE",
        "/api/v3/queue/bulk",
        Some(json!({"ids": [again_id, 12345]})),
    )
    .await;
    assert_eq!(not_found.status, StatusCode::NOT_FOUND, "nothing removed");
    let removed = send(
        &app,
        "DELETE",
        "/api/v3/queue/bulk?blocklist=true",
        Some(json!({"ids": [again_id]})),
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.body);
    spec.check(
        "delete",
        "/api/v3/queue/bulk",
        removed.status,
        &removed.body,
    );
    let pending_message: Option<String> =
        sqlx::query_scalar("SELECT message FROM movie_blocklist ORDER BY id DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        pending_message.as_deref(),
        Some("Pending release manually blocklisted")
    );
    let bulk_grab = send(
        &app,
        "POST",
        "/api/v3/queue/grab/bulk",
        Some(json!({"ids": [12345]})),
    )
    .await;
    assert_eq!(bulk_grab.status, StatusCode::NOT_FOUND);

    // MoviesSearch: a user's search of the movie, judged and processed.
    let message = denkeeper_server::movie_search::movie_search_commands::movies_search(
        &pool,
        &command("MoviesSearch", json!({"movieIds": [movie_id]})),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        message.starts_with("Completed search for 1 movies."),
        "{message}"
    );

    // MissingMoviesSearch: monitored movies without a file, not queued.
    let message = denkeeper_server::movie_search::movie_search_commands::missing_movies_search(
        &pool,
        &command("MissingMoviesSearch", json!({})),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        message.starts_with("Completed search for 1 movies."),
        "{message}"
    );

    // D186 (20d): a version's own search grabs for it, its history
    // linked; the missing search takes a movie wanted for a version.
    let any_profile: i32 =
        sqlx::query_scalar("SELECT id FROM movie_quality_profiles ORDER BY id LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    let movie = i32::try_from(movie_id).unwrap();
    let version = denkeeper_db::movies::add_movie_version(&pool, movie, "Cut", any_profile, true)
        .await
        .unwrap();
    let grabs_of_version = || {
        let pool = pool.clone();
        async move {
            denkeeper_db::movies::movie_version_history(&pool, version)
                .await
                .unwrap()
                .iter()
                .filter(|row| row.event_type == MovieHistoryEvent::Grabbed)
                .count()
        }
    };
    let main_grabs = || {
        let pool = pool.clone();
        async move {
            denkeeper_db::movies::movie_history_of(&pool, movie, Some(MovieHistoryEvent::Grabbed))
                .await
                .unwrap()
                .len()
        }
    };
    let main_before = main_grabs().await;
    let message = denkeeper_server::movie_search::movie_version_search::movie_versions_search(
        &pool,
        &command("MovieVersionsSearch", json!({"versionIds": [version]})),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        message,
        "Completed search for 1 versions. 1 reports downloaded."
    );
    assert_eq!(grabs_of_version().await, 1);
    assert_eq!(
        main_grabs().await,
        main_before,
        "the main's history unchanged"
    );
    let message = denkeeper_server::movie_search::movie_search_commands::missing_movies_search(
        &pool,
        &command("MissingMoviesSearch", json!({})),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        message.starts_with("Completed search for 1 movies."),
        "{message}"
    );

    // Without a movie, Radarr lists the feeds judged as RSS.
    let feeds = send(&app, "GET", "/api/v3/release", None).await;
    assert_eq!(feeds.status, StatusCode::OK, "{}", feeds.body);
    spec.check("get", "/api/v3/release", feeds.status, &feeds.body);
    let listed = feeds.body.as_array().unwrap();
    assert!(!listed.is_empty());
    assert!(
        listed
            .iter()
            .any(|release| release["mappedMovieId"] == movie_id),
        "{}",
        feeds.body
    );
    let last = fake.requests().last().cloned().unwrap();
    assert!(
        last.contains("t=movie") && !last.contains("imdbid"),
        "{last}"
    );

    // RssSync: the shows' feeds (none here) and the movies'.
    let synced = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap()
        .unwrap();
    let found: usize = synced
        .trim_start_matches("RSS Sync Completed. Reports found: ")
        .split(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(found >= listed.len(), "{synced}");
    let unknown = send(&app, "GET", "/api/v3/release?movieId=999", None).await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.body["message"], "Movie with ID 999 does not exist");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_held_movie_release_stays_while_its_indexer_fails_and_goes_once_gone(pool: PgPool) {
    // Radarr's `ProcessDecisionInternal`: only an NZB the indexer answers
    // 404 or 410 for rejects the release (`ReleaseUnavailableException`);
    // any other failure skips it, and a held release stays held.
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let fake = indexer_support::FakeIndexer::start().await;
    fake.with(|state| state.caps = MOVIE_CAPS.to_owned());
    let settings = json!({"baseUrl": fake.base_url(), "apiPath": "/api", "apiKey": "movie-key",
                          "categories": [2000]});
    denkeeper_db::indexers::insert_indexer(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::indexers::IndexerDefinition {
            name: "Usenet films".to_owned(),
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
    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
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
    // No free space check on the test's disk for a 10 GiB release.
    let mut media = send(&app, "GET", "/api/v3/config/mediamanagement", None)
        .await
        .body;
    media["skipFreeSpaceCheckWhenImporting"] = json!(true);
    let saved = send(&app, "PUT", "/api/v3/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    sqlx::query("UPDATE movie_delay_profiles SET usenet_delay = 60")
        .execute(&pool)
        .await
        .unwrap();
    let title = "Possible.Heist.2021.1080p.BluRay.x264-PUSH";
    let pushed = json!({"title": title,
                        "downloadUrl": format!("{}/download/held.nzb", fake.base_url()),
                        "protocol": "usenet", "publishDate": chrono::Utc::now().to_rfc3339(),
                        "indexer": "Usenet films", "size": 10_737_418_240_i64});
    let held = send(&app, "POST", "/api/v3/release/push", Some(pushed)).await;
    assert_eq!(held.status, StatusCode::OK, "{}", held.body);
    assert_eq!(held.body[0]["temporarilyRejected"], true, "{}", held.body);
    let held_reasons = || async {
        sqlx::query_scalar::<_, String>("SELECT reason FROM movie_pending_releases")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    assert_eq!(held_reasons().await, ["delay"], "held for the delay");
    let sent = nzb_folder.path().join(format!("{title}.nzb"));

    // Due, but the indexer answers 503: tried, neither grabbed nor held
    // anew, and the held row stays for the next pass.
    sqlx::query("UPDATE movie_delay_profiles SET usenet_delay = 0")
        .execute(&pool)
        .await
        .unwrap();
    fake.with(|state| state.download_status = Some(503));
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 1, grabbed: 0, still pending: 0"),
        "the grab was tried and skipped"
    );
    assert!(!sent.exists(), "nothing reached the client");
    assert_eq!(
        held_reasons().await,
        ["delay"],
        "a failed fetch keeps the release held"
    );
    // Radarr's `DownloadReport` records the failed fetch: the indexer
    // backs off.
    let resting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM indexer_status WHERE disabled_till > now()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(resting, 1, "the indexer backs off after the 503");
    sqlx::query("DELETE FROM indexer_status")
        .execute(&pool)
        .await
        .unwrap();

    // The indexer no longer has the NZB (404): the held release goes.
    fake.with(|state| state.download_status = None);
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 1, grabbed: 0, still pending: 0"),
        "the grab was tried again"
    );
    assert!(!sent.exists(), "nothing reached the client");
    assert!(
        held_reasons().await.is_empty(),
        "a release the indexer no longer has isn't held"
    );
}

/// A command as the worker hands it to a handler.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn radarrs_system_routes_read_the_shared_state(pool: PgPool) {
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
    let app = app(pool.clone(), None);
    sqlx::query(
        "INSERT INTO logs.events (time, level, logger, message)
         VALUES (now(), 'warn', 'denkeeper_server::search', 'indexer slow')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let log = send(&app, "GET", "/api/v3/log?page=1&pageSize=5", None).await;
    spec.check("get", "/api/v3/log", log.status, &log.body);
    assert_eq!(log.body["records"][0]["message"], "indexer slow");
    let files = send(&app, "GET", "/api/v3/log/file", None).await;
    spec.check("get", "/api/v3/log/file", files.status, &files.body);
    let backups = send(&app, "GET", "/api/v3/system/backup", None).await;
    spec.check(
        "get",
        "/api/v3/system/backup",
        backups.status,
        &backups.body,
    );
    assert_eq!(backups.body[0]["name"], manual);
    let id = backups.body[0]["id"].as_i64().unwrap();
    let deleted = send(&app, "DELETE", &format!("/api/v3/system/backup/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "Radarr's 200");
    assert!(!std::path::Path::new(&format!("{root}/manual/{manual}")).exists());
    let missing = send(&app, "POST", "/api/v3/system/backup/restore/12345", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    denkeeper_db::commands::ensure_scheduled_task(&pool, "RssSync", 15)
        .await
        .unwrap();
    let tasks = send(&app, "GET", "/api/v3/system/task", None).await;
    spec.check("get", "/api/v3/system/task", tasks.status, &tasks.body);
    let shows = send(&app, "GET", "/api/v5/system/task", None).await;
    assert_eq!(
        tasks.body[0]["taskName"], shows.body[0]["taskName"],
        "one scheduler"
    );
    assert_eq!(shows.body[0]["lastExecution"], Value::Null);
    assert_eq!(
        tasks.body[0]["lastExecution"], "0001-01-01T00:00:00Z",
        "never null"
    );
    let first = tasks.body[0]["id"].as_i64().unwrap();
    let task = send(&app, "GET", &format!("/api/v3/system/task/{first}"), None).await;
    spec.check("get", "/api/v3/system/task/{id}", task.status, &task.body);
    assert_eq!(task.body["taskName"], tasks.body[0]["taskName"]);

    let restart = send(&app, "POST", "/api/v3/system/restart", None).await;
    spec.check(
        "post",
        "/api/v3/system/restart",
        restart.status,
        &restart.body,
    );
    assert_eq!(restart.body, json!({"restarting": true}));
    let shut = send(&app, "POST", "/api/v3/system/shutdown", None).await;
    spec.check("post", "/api/v3/system/shutdown", shut.status, &shut.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn radarrs_shared_settings_routes(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone(), None);

    // Radarr's languages and flags.
    let languages = send(&app, "GET", "/api/v3/language", None).await;
    spec.check("get", "/api/v3/language", languages.status, &languages.body);
    let names: Vec<&str> = languages.body.as_array().unwrap()[..3]
        .iter()
        .map(|language| language["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Any", "Original", "Unknown"]);
    let english = send(&app, "GET", "/api/v3/language/1", None).await;
    spec.check(
        "get",
        "/api/v3/language/{id}",
        english.status,
        &english.body,
    );
    assert_eq!(
        english.body,
        json!({"id": 1, "name": "English", "nameLower": "english"})
    );
    let flags = send(&app, "GET", "/api/v3/indexerflag", None).await;
    spec.check("get", "/api/v3/indexerflag", flags.status, &flags.body);
    assert_eq!(
        flags.body.as_array().unwrap().len(),
        10,
        "obsolete flags left out"
    );
    assert_eq!(
        flags.body[6],
        json!({"id": 128, "name": "G_Scene", "nameLower": "g_scene"})
    );

    // The filesystem as v5's.
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().display().to_string();
    let kind = send(
        &app,
        "GET",
        &format!("/api/v3/filesystem/type?path={path}"),
        None,
    )
    .await;
    spec.check("get", "/api/v3/filesystem/type", kind.status, &kind.body);
    let space = send(&app, "GET", "/api/v3/diskspace", None).await;
    spec.check("get", "/api/v3/diskspace", space.status, &space.body);

    // The download client settings: the shows' and the poll's interval.
    let config = send(&app, "GET", "/api/v3/config/downloadclient", None).await;
    spec.check(
        "get",
        "/api/v3/config/downloadclient",
        config.status,
        &config.body,
    );
    assert_eq!(config.body["checkForFinishedDownloadInterval"], 1);
    let mut changed = config.body.clone();
    changed["checkForFinishedDownloadInterval"] = json!(3);
    changed["autoRedownloadFailed"] = json!(false);
    let saved = send(
        &app,
        "PUT",
        "/api/v3/config/downloadclient/1",
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/downloadclient/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["checkForFinishedDownloadInterval"], 3);
    let shows = send(&app, "GET", "/api/v5/settings/downloadclient", None).await;
    assert_eq!(shows.body["autoRedownloadFailed"], false, "shared");
    let tasks = send(&app, "GET", "/api/v3/system/task", None).await;
    assert!(
        tasks
            .body
            .as_array()
            .unwrap()
            .iter()
            .any(|task| task["taskName"] == "RefreshMonitoredDownloads" && task["interval"] == 3),
        "{}",
        tasks.body
    );

    // Remote path mappings are both libraries'.
    let created = send(
        &app,
        "POST",
        "/api/v3/remotepathmapping",
        Some(json!({"host": "seedbox", "remotePath": "/downloads", "localPath": path})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/remotepathmapping",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/remotepathmapping/{id}").as_str())
    );
    let shows = send(&app, "GET", "/api/v5/remotepathmapping", None).await;
    assert_eq!(shows.body[0]["id"], id);
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/remotepathmapping/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn radarrs_import_parse_folder_and_filters(pool: PgPool) {
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 90000)")
        .execute(&pool)
        .await
        .unwrap();
    let spec = Spec::load();
    let fake = FakeTmdb::start().await;
    fake.serve(&format!("/movie/{MOVIE}"), movie_details());
    let mut other = movie_details();
    other["id"] = json!(MOVIE + 1);
    other["imdb_id"] = json!("tt9100011");
    other["title"] = json!("Probable Heist");
    other["original_title"] = json!("Probable Heist");
    other["release_date"] = json!("2022-07-01");
    other["belongs_to_collection"] = Value::Null;
    fake.serve(&format!("/movie/{}", MOVIE + 1), other);
    let app = app(pool.clone(), Some(tmdb_client(&fake)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);

    // Library import: every movie checked before any is added.
    let first_path = format!("{movies_path}/Possible Heist");
    let second_path = format!("{movies_path}/Probable Heist (2022)");
    let twice = send(
        &app,
        "POST",
        "/api/v3/movie/import",
        Some(json!([
            {"tmdbId": MOVIE, "qualityProfileId": 4, "path": first_path},
            {"tmdbId": MOVIE + 1, "qualityProfileId": 4, "path": first_path},
        ])),
    )
    .await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST, "{}", twice.body);
    let bad = send(
        &app,
        "POST",
        "/api/v3/movie/import",
        Some(json!([
            {"tmdbId": MOVIE, "qualityProfileId": 4, "path": first_path},
            {"tmdbId": MOVIE + 1, "qualityProfileId": 999, "path": second_path},
        ])),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{}", bad.body);
    let none = send(&app, "GET", "/api/v3/movie", None).await;
    assert_eq!(none.body, json!([]), "nothing added");
    let imported = send(
        &app,
        "POST",
        "/api/v3/movie/import",
        Some(json!([
            {"tmdbId": MOVIE, "qualityProfileId": 4, "path": first_path,
             "monitored": false, "addOptions": {"searchForMovie": false}},
            {"tmdbId": MOVIE + 1, "qualityProfileId": 4, "path": second_path,
             "minimumAvailability": "announced"},
        ])),
    )
    .await;
    assert_eq!(imported.status, StatusCode::OK, "{}", imported.body);
    spec.check(
        "post",
        "/api/v3/movie/import",
        imported.status,
        &imported.body,
    );
    let added = imported.body.as_array().unwrap();
    assert_eq!(added.len(), 2);
    assert_eq!(added[0]["tmdbId"], MOVIE);
    assert_eq!(added[0]["path"], first_path.as_str());
    assert_eq!(added[0]["monitored"], false);
    assert_eq!(added[1]["title"], "Probable Heist");
    assert_eq!(added[1]["minimumAvailability"], "announced");
    let first_id = added[0]["id"].as_i64().unwrap();
    let again = send(
        &app,
        "POST",
        "/api/v3/movie/import",
        Some(json!([{"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path}])),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST, "already added");

    // The folder the naming settings would give it.
    let folder = send(
        &app,
        "GET",
        &format!("/api/v3/movie/{first_id}/folder"),
        None,
    )
    .await;
    assert_eq!(folder.status, StatusCode::OK, "{}", folder.body);
    spec.check(
        "get",
        "/api/v3/movie/{id}/folder",
        folder.status,
        &folder.body,
    );
    assert_eq!(folder.body["folder"], "Possible Heist (2021)");
    let missing = send(&app, "GET", "/api/v3/movie/1/folder", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // Parse: the movie found by title, its languages and formats.
    let parsed = send(
        &app,
        "GET",
        "/api/v3/parse?title=Possible.Heist.2021.1080p.BluRay.x264-GRP",
        None,
    )
    .await;
    assert_eq!(parsed.status, StatusCode::OK, "{}", parsed.body);
    spec.check("get", "/api/v3/parse", parsed.status, &parsed.body);
    assert_eq!(parsed.body["movie"]["id"], first_id);
    assert_eq!(
        parsed.body["parsedMovieInfo"]["movieTitles"],
        json!(["Possible Heist"])
    );
    assert_eq!(
        parsed.body["parsedMovieInfo"]["primaryMovieTitle"],
        "Possible Heist"
    );
    assert_eq!(parsed.body["parsedMovieInfo"]["year"], 2021);
    assert_eq!(parsed.body["parsedMovieInfo"]["releaseGroup"], "GRP");
    assert_eq!(
        parsed.body["parsedMovieInfo"]["quality"]["quality"]["name"],
        "Bluray-1080p"
    );
    assert_eq!(
        parsed.body["languages"],
        json!([{"id": 1, "name": "English"}])
    );
    assert_eq!(parsed.body["customFormatScore"], 0);
    let unknown = send(
        &app,
        "GET",
        "/api/v3/parse?title=Unknown.Film.1999.720p.WEB-DL-GRP",
        None,
    )
    .await;
    spec.check("get", "/api/v3/parse", unknown.status, &unknown.body);
    assert!(unknown.body.get("movie").is_none());
    assert_eq!(unknown.body["parsedMovieInfo"]["year"], 1999);
    let garbage = send(&app, "GET", "/api/v3/parse?title=x", None).await;
    assert_eq!(garbage.body, json!({"id": 0, "title": "x"}));

    // Custom filters, shared with v5, Radarr's statuses.
    let created = send(
        &app,
        "POST",
        "/api/v3/customfilter",
        Some(json!({"type": "movieIndex", "label": "Unmonitored",
                    "filters": [{"key": "monitored", "value": false, "type": "equal"}]})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/customfilter",
        created.status,
        &created.body,
    );
    let filter_id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/customfilter/{filter_id}").as_str())
    );
    let listed = send(&app, "GET", "/api/v3/customfilter", None).await;
    spec.check("get", "/api/v3/customfilter", listed.status, &listed.body);
    assert_eq!(listed.body[0]["type"], "movieIndex");
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/customfilter/{filter_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_auto_tagging_has_radarrs_rules(pool: PgPool) {
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 91000)")
        .execute(&pool)
        .await
        .unwrap();
    let spec = Spec::load();
    let fake = FakeTmdb::start().await;
    fake.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&fake)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let long = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "long"}))).await;
    let long_id = long.body["id"].as_i64().unwrap();
    let crime = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "crime"}))).await;
    let crime_id = crime.body["id"].as_i64().unwrap();

    // Radarr's conditions in its schema.
    let schema = send(&app, "GET", "/api/v3/autotagging/schema", None).await;
    spec.check(
        "get",
        "/api/v3/autotagging/schema",
        schema.status,
        &schema.body,
    );
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["implementation"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"KeywordSpecification"));
    assert!(names.contains(&"RuntimeSpecification"));
    assert!(!names.contains(&"NetworkSpecification"));
    let runtime = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["implementation"] == "RuntimeSpecification")
        .unwrap();
    assert_eq!(runtime["fields"][0]["unit"], "minutes");

    // A shows' rule of the same name doesn't show here or clash.
    let rule = |name: &str, implementation: &str, fields: Value, tag: i64| {
        json!({"name": name, "removeTagsAutomatically": true, "tags": [tag],
               "specifications": [{"name": "c", "implementation": implementation,
                                   "negate": false, "required": false,
                                   "fields": fields}]})
    };
    let shows = send(
        &app,
        "POST",
        "/api/v5/autotagging",
        Some(rule(
            "Long",
            "GenreSpecification",
            json!([{"name": "value", "value": ["Drama"]}]),
            long_id,
        )),
    )
    .await;
    assert_eq!(shows.status, StatusCode::CREATED, "{}", shows.body);
    let refused = send(
        &app,
        "POST",
        "/api/v3/autotagging",
        Some(rule(
            "Long",
            "NetworkSpecification",
            json!([{"name": "value", "value": ["HBO"]}]),
            long_id,
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let created = send(
        &app,
        "POST",
        "/api/v3/autotagging",
        Some(rule(
            "Long",
            "RuntimeSpecification",
            json!([{"name": "min", "value": 100}, {"name": "max", "value": 200}]),
            long_id,
        )),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v3/autotagging", created.status, &created.body);
    let rule_id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/autotagging/{rule_id}").as_str())
    );
    let crime_rule = send(
        &app,
        "POST",
        "/api/v3/autotagging",
        Some(rule(
            "Crime",
            "GenreSpecification",
            json!([{"name": "value", "value": ["crime"]}]),
            crime_id,
        )),
    )
    .await;
    assert_eq!(
        crime_rule.status,
        StatusCode::CREATED,
        "{}",
        crime_rule.body
    );
    let listed = send(&app, "GET", "/api/v3/autotagging", None).await;
    spec.check("get", "/api/v3/autotagging", listed.status, &listed.body);
    assert_eq!(
        listed.body.as_array().unwrap().len(),
        2,
        "the movies' rules only"
    );
    let shows_listed = send(&app, "GET", "/api/v5/autotagging", None).await;
    assert_eq!(shows_listed.body.as_array().unwrap().len(), 1);
    let other_library = send(&app, "GET", &format!("/api/v5/autotagging/{rule_id}"), None).await;
    assert_eq!(other_library.status, StatusCode::NOT_FOUND);

    // An added movie gets the rules' tags (runtime 118, Crime).
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert_eq!(added.body["tags"], json!([long_id, crime_id]));
    let movie_id = added.body["id"].as_i64().unwrap();

    // A rule no longer matching takes its tag off at the next edit.
    let changed = send(
        &app,
        "PUT",
        &format!("/api/v3/autotagging/{rule_id}"),
        Some(rule(
            "Long",
            "RuntimeSpecification",
            json!([{"name": "min", "value": 150}, {"name": "max", "value": 200}]),
            long_id,
        )),
    )
    .await;
    assert_eq!(changed.status, StatusCode::ACCEPTED, "{}", changed.body);
    spec.check(
        "put",
        "/api/v3/autotagging/{id}",
        changed.status,
        &changed.body,
    );
    let mut movie = added.body.clone();
    movie["monitored"] = json!(false);
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v3/movie/{movie_id}"),
        Some(movie),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    assert_eq!(edited.body["tags"], json!([crime_id]));

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/autotagging/{rule_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    let gone = send(&app, "GET", &format!("/api/v3/autotagging/{rule_id}"), None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn radarrs_settings_keep_their_own_fields(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone(), None);

    // Media management: the shared fields, Radarr's own beside them.
    let media = send(&app, "GET", "/api/v3/config/mediamanagement", None).await;
    spec.check(
        "get",
        "/api/v3/config/mediamanagement",
        media.status,
        &media.body,
    );
    assert_eq!(media.body["fileDate"], "none");
    assert_eq!(media.body["autoUnmonitorPreviouslyDownloadedMovies"], false);
    assert!(media.body.get("episodeTitleRequired").is_none());
    let mut changed = media.body.clone();
    changed["fileDate"] = json!("cinemas");
    changed["createEmptyMovieFolders"] = json!(true);
    changed["autoUnmonitorPreviouslyDownloadedMovies"] = json!(true);
    changed["minimumFreeSpaceWhenImporting"] = json!(250);
    let saved = send(
        &app,
        "PUT",
        "/api/v3/config/mediamanagement/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/mediamanagement/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["fileDate"], "cinemas");
    assert_eq!(saved.body["createEmptyMovieFolders"], true);
    let shows = send(&app, "GET", "/api/v5/settings/mediamanagement", None).await;
    assert_eq!(shows.body["minimumFreeSpaceWhenImporting"], 250, "shared");
    assert_eq!(shows.body["fileDate"], "none", "the shows' own");
    // The shows' save keeps Radarr's fields.
    let mut shows_changed = shows.body.clone();
    shows_changed["recycleBinCleanupDays"] = json!(3);
    let resaved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(shows_changed),
    )
    .await;
    assert_eq!(resaved.status, StatusCode::ACCEPTED, "{}", resaved.body);
    let again = send(&app, "GET", "/api/v3/config/mediamanagement", None).await;
    assert_eq!(again.body["fileDate"], "cinemas");
    assert_eq!(again.body["recycleBinCleanupDays"], 3);
    // The shows' rules apply to the shared fields.
    changed["minimumFreeSpaceWhenImporting"] = json!(5);
    let refused = send(
        &app,
        "PUT",
        "/api/v3/config/mediamanagement/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    changed["minimumFreeSpaceWhenImporting"] = json!(250);
    changed["fileDate"] = json!("localAirDate");
    let wrong = send(
        &app,
        "PUT",
        "/api/v3/config/mediamanagement/1",
        Some(changed),
    )
    .await;
    assert_eq!(
        wrong.status,
        StatusCode::BAD_REQUEST,
        "Sonarr's file dates aren't Radarr's"
    );

    // UI: Radarr's movie fields.
    let ui = send(&app, "GET", "/api/v3/config/ui", None).await;
    spec.check("get", "/api/v3/config/ui", ui.status, &ui.body);
    assert_eq!(ui.body["movieRuntimeFormat"], "hoursMinutes");
    assert_eq!(ui.body["movieInfoLanguage"], 1);
    assert!(ui.body.get("headerColor").is_none());
    let mut changed = ui.body.clone();
    changed["movieRuntimeFormat"] = json!("minutes");
    let saved = send(&app, "PUT", "/api/v3/config/ui/1", Some(changed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v3/config/ui/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["movieRuntimeFormat"], "minutes");

    // Host: Radarr's CGNAT trust.
    let host = send(&app, "GET", "/api/v3/config/host", None).await;
    spec.check("get", "/api/v3/config/host", host.status, &host.body);
    assert_eq!(host.body["trustCgnatIpAddresses"], false);
    let mut changed = host.body.clone();
    changed["trustCgnatIpAddresses"] = json!(true);
    let saved = send(&app, "PUT", "/api/v3/config/host/1", Some(changed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v3/config/host/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["trustCgnatIpAddresses"], true);
    let stored = denkeeper_db::client_settings::general_settings(&pool)
        .await
        .unwrap();
    assert_eq!(stored["trustCgnatIpAddresses"], true);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_health_is_radarrs(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone(), None);
    let movies = tempfile::tempdir().unwrap();
    let root = movies.path().join("Films");
    std::fs::create_dir(&root).unwrap();
    let root = root.display().to_string();
    let created = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": root})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    sqlx::query(
        "INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path,
                             quality_profile_id, status)
         VALUES (603, 'Gone Film', 'gone film', 'gonefilm', 'gone-film-603', $1, 4, 'deleted')",
    )
    .bind(format!("{root}/Gone Film (1999)"))
    .execute(&pool)
    .await
    .unwrap();
    let healthy = send(&app, "GET", "/api/v3/health", None).await;
    spec.check("get", "/api/v3/health", healthy.status, &healthy.body);
    let sources: Vec<&str> = healthy
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["source"].as_str().unwrap())
        .collect();
    assert!(!sources.contains(&"RootFolderCheck"), "{}", healthy.body);
    let removed = healthy
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|issue| issue["source"] == "RemovedMovieCheck")
        .unwrap();
    assert_eq!(removed["type"], "error");
    assert_eq!(
        removed["message"],
        "Movie Gone Film (tmdbid 603) was removed from TMDb"
    );
    assert_eq!(
        removed["wikiUrl"],
        "https://wiki.servarr.com/radarr/system#movie-was-removed-from-tmdb"
    );

    // The root folder goes missing: the movies' report says so, the shows'
    // doesn't.
    std::fs::remove_dir(&root).unwrap();
    let missing = send(&app, "GET", "/api/v3/health", None).await;
    assert!(
        missing
            .body
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["source"] == "RootFolderCheck"
                && issue["message"] == format!("Missing root folder: {root}")),
        "{}",
        missing.body
    );
    let shows = send(&app, "GET", "/api/v5/health", None).await;
    assert!(
        !shows.body.to_string().contains("removed from TMDb")
            && !shows.body.to_string().contains("Missing root folder"),
        "{}",
        shows.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_connections_hear_radarrs_messages(pool: PgPool) {
    sqlx::query("SELECT setval(pg_get_serial_sequence('movies', 'id'), 89000)")
        .execute(&pool)
        .await
        .unwrap();
    let fake = FakeTmdb::start().await;
    fake.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&fake)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);

    // Saving tests it with Radarr's test payload.
    let receiver = receiver_support::FakeReceiver::start().await;
    let created = send(
        &app,
        "POST",
        "/api/v3/notification",
        Some(json!({
            "name": "Hook",
            "implementation": "Webhook",
            "configContract": "WebhookSettings",
            "onMovieAdded": true,
            "onMovieDelete": true,
            "onHealthIssue": true,
            "tags": [],
            "fields": [
                {"name": "url", "value": receiver.url("/hook")},
                {"name": "method", "value": 1}
            ]
        })),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let test = &receiver.received()[0].body;
    assert_eq!(test["eventType"], "Test");
    assert_eq!(test["movie"]["title"], "Test Title");
    assert!(test.get("series").is_none(), "{test}");

    // Adding and deleting a movie: Radarr's payloads, to the movies' copy.
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let id = added.body["id"].as_i64().unwrap();
    let deleted = send(&app, "DELETE", &format!("/api/v3/movie/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(
        denkeeper_server::notifications::delivery::deliver_due(&pool)
            .await
            .unwrap(),
        2
    );
    let received = receiver.received();
    let mut bodies: Vec<&Value> = received[1..]
        .iter()
        .map(|received| &received.body)
        .collect();
    bodies.sort_by_key(|body| body["eventType"].as_str().unwrap_or_default().to_owned());
    assert_eq!(bodies[0]["eventType"], "MovieAdded", "{}", bodies[0]);
    assert_eq!(bodies[0]["addMethod"], "manual");
    assert_eq!(bodies[0]["movie"]["tmdbId"], MOVIE);
    assert_eq!(bodies[0]["movie"]["title"], "Possible Heist");
    assert_eq!(bodies[1]["eventType"], "MovieDelete", "{}", bodies[1]);
    assert_eq!(bodies[1]["deletedFiles"], false);
    let shows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notification_deliveries d
         JOIN connections c ON c.id = d.connection_id WHERE c.library = 'series'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(shows, 0, "the shows' copy hears nothing of movies");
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
        is_long_running: false,
        send_updates_to_client: true,
        update_scheduled_task: true,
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

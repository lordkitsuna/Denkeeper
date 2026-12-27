//! API v5 against a real PostgreSQL 19, every response checked against
//! Sonarr's vendored OpenAPI spec (`crates/denkeeper-api/openapi/v5.json`).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test api_v5
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

// The fake TMDB lives with the metadata crate's tests; the library here is
// filled by the real refresh code reading from it.
#[path = "../../denkeeper-metadata/tests/support/mod.rs"]
mod support;

// The fake Transmission lives with the download crate's tests.
#[path = "../../denkeeper-download/tests/support/mod.rs"]
#[allow(
    dead_code,
    reason = "shared with denkeeper-download's tests, which use more of it"
)]
mod transmission_support;

// The fake indexer lives with the indexer crate's tests.
#[path = "../../denkeeper-indexers/tests/support/mod.rs"]
#[allow(
    dead_code,
    reason = "shared with denkeeper-indexers' tests, which use more of it"
)]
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
use denkeeper_db::commands::{self, CommandFlags, Registry};
use denkeeper_db::history::HistoryEventType;
use denkeeper_db::library::{
    self, Coverage, ExternalProvider, MetadataProvider, NewEpisodeFile, NewSeries, SeriesType,
};
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_server::api::ApiState;
use denkeeper_server::api::limited_key::{self, LimitedKey};
use denkeeper_server::app_state::AppState;
use denkeeper_server::config::Config;
use denkeeper_server::lifecycle::Lifecycle;
use denkeeper_server::ping::FixedHealth;
use denkeeper_server::ui::ui_state::UiState;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use support::FakeTmdb;
use tower::ServiceExt;
use uuid::Uuid;

const KEY: &str = "0123456789abcdef0123456789abcdef";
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

/// Sonarr's spec, parsed once per test binary ([`SPEC`]), with each response's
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
    let document: Value = serde_json::from_str(denkeeper_api::OPENAPI_V5).unwrap();
    let mut components = document["components"].clone();
    to_json_schema(&mut components);
    // Upstream's spec lists only the base properties of `Command`, but real
    // command bodies carry the command's own arguments too.
    components["schemas"]["Command"]["additionalProperties"] = Value::Bool(true);
    // Exclusions carry `tmdbId` beside upstream's `tvdbId` (D46).
    components["schemas"]["ImportListExclusionResource"]["properties"]["tmdbId"] =
        json!({"type": "integer", "format": "int32"});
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

fn app(pool: PgPool) -> Router {
    app_with_tmdb(pool, None)
}

fn app_with_tmdb(pool: PgPool, tmdb: Option<Arc<TmdbClient>>) -> Router {
    app_with(pool, tmdb, Lifecycle::default())
}

fn app_with(pool: PgPool, tmdb: Option<Arc<TmdbClient>>, lifecycle: Lifecycle) -> Router {
    let mut registry = Registry::new();
    registry.register("RssSync", CommandFlags::default(), |_| async { Ok(None) });
    registry.register("RefreshSeries", CommandFlags::default(), |_| async {
        Ok(None)
    });
    registry.register("ImportListSync", CommandFlags::default(), |_| async {
        Ok(None)
    });
    registry.register("MoveSeries", CommandFlags::default(), |_| async {
        Ok(None)
    });
    registry.register("ManualImport", CommandFlags::default(), |_| async {
        Ok(None)
    });
    registry.register("EpisodeSearch", CommandFlags::default(), |_| async {
        Ok(None)
    });
    let config = Config::from_sources(None, |_| None).unwrap();
    denkeeper_server::app::router(
        &config.server,
        AppState {
            health: Arc::new(FixedHealth::Healthy),
            ui: UiState::new(pool.clone()),
            api: ApiState {
                api_key: Arc::new(Secret::new(KEY.to_owned())),
                limited_key: LimitedKey::new(Some(Secret::new(LIMITED.to_owned()))),
                pool,
                registry: Arc::new(registry),
                url_base: "".into(),
                tmdb,
                musicbrainz: None,
                releases: Arc::default(),
                log_files: None,
                lifecycle,
            },
        },
    )
}

struct Reply {
    status: StatusCode,
    location: Option<String>,
    /// `Value::Null` for an empty body.
    body: Value,
}

async fn send(app: &Router, method: &str, uri: &str, body: Option<Value>) -> Reply {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Api-Key", KEY)
        .header(header::USER_AGENT, "Prowlarr/2.0 (tests)");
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
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{status}: not JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Reply {
        status,
        location,
        body,
    }
}

/// The status `key` gets for `method uri`, with a JSON `body` if any.
async fn status_with(
    app: &Router,
    key: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> StatusCode {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Api-Key", key)
        .header(header::CONTENT_TYPE, "application/json");
    let body = body.map_or_else(Body::empty, |json| Body::from(json.to_string()));
    app.clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap()
        .status()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_limited_key_reads_the_library_and_queues_searches_only(pool: PgPool) {
    let app = app(pool);
    for route in limited_key::READABLE {
        let uri = [
            "{series_id}",
            "{movie_id}",
            "{album_id}",
            "{artist_id}",
            "{id}",
        ]
        .iter()
        .fold((*route).to_owned(), |uri, name| uri.replace(name, "1"))
        .replace("{filename}", "poster.jpg");
        let status = status_with(&app, LIMITED, "GET", &uri, None).await;
        assert!(
            status != StatusCode::UNAUTHORIZED && status != StatusCode::FORBIDDEN,
            "limited key refused {uri}: {status}"
        );
        assert!(!status.is_server_error(), "{uri} failed: {status}");
    }

    let refused = [
        ("GET", "/api/v5/settings/general", None),
        ("GET", "/api/v5/indexer", None),
        ("GET", "/api/v3/config/host", None),
        ("GET", "/api/v5/system/backup", None),
        ("GET", "/api/v5/log/file", None),
        (
            "PUT",
            "/api/v5/episode/1",
            Some(json!({"monitored": false})),
        ),
        ("DELETE", "/api/v5/series/1", None),
        ("POST", "/api/v5/command", Some(json!({"name": "RssSync"}))),
    ];
    for (method, uri, body) in refused {
        let status = status_with(&app, LIMITED, method, uri, body).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "limited key allowed {method} {uri}"
        );
    }
    let full = status_with(&app, KEY, "GET", "/api/v5/settings/general", None).await;
    assert_eq!(full, StatusCode::OK, "the full key still reads settings");
    let wrong = status_with(&app, "wrong", "GET", "/api/v5/series", None).await;
    assert_eq!(
        wrong,
        StatusCode::UNAUTHORIZED,
        "a wrong key is still a 401"
    );

    let search = json!({"name": "EpisodeSearch", "episodeIds": [1]});
    let queued = status_with(&app, LIMITED, "POST", "/api/v5/command", Some(search)).await;
    assert_eq!(
        queued,
        StatusCode::CREATED,
        "the limited key queues a search"
    );
}

#[test]
fn every_route_served_exists_in_the_spec() {
    let spec = Spec::load();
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
async fn api_info_matches_the_spec(pool: PgPool) {
    let spec = Spec::load();
    let reply = send(&app(pool), "GET", "/api", None).await;
    assert_eq!(reply.status, StatusCode::OK);
    spec.check("get", "/api", reply.status, &reply.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn queue_list_get_and_cancel_a_command(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);

    let posted = send(
        &app,
        "POST",
        "/api/v5/command",
        Some(json!({"Name": "refreshseries", "priority": "HIGH", "seriesIds": [4, 2]})),
    )
    .await;
    assert_eq!(posted.status, StatusCode::CREATED, "{}", posted.body);
    spec.check("post", "/api/v5/command", posted.status, &posted.body);
    let id = posted.body["id"].as_i64().unwrap();
    assert_eq!(
        posted.location.as_deref(),
        Some(format!("/api/v5/command/{id}").as_str())
    );
    assert_eq!(
        posted.body["name"], "RefreshSeries",
        "canonical name is stored"
    );
    assert_eq!(posted.body["commandName"], "Refresh Series");
    assert_eq!(posted.body["priority"], "high");
    assert_eq!(posted.body["trigger"], "manual");
    assert_eq!(posted.body["status"], "queued");
    assert_eq!(posted.body["clientUserAgent"], "Prowlarr/2.0 (tests)");
    assert_eq!(posted.body["sendUpdatesToClient"], true);
    assert_eq!(posted.body["body"]["seriesIds"], json!([4, 2]));
    assert_eq!(
        posted.body["body"]["suppressMessages"], true,
        "client didn't ask for updates"
    );

    // The same command again is the same command (upstream's Push).
    let again = send(
        &app,
        "POST",
        "/api/v5/command",
        Some(json!({"name": "RefreshSeries", "seriesIds": [4, 2]})),
    )
    .await;
    assert_eq!(again.status, StatusCode::CREATED);
    assert_eq!(
        again.body["id"], posted.body["id"],
        "duplicate should return the queued one"
    );

    let one = send(&app, "GET", &format!("/api/v5/command/{id}"), None).await;
    assert_eq!(one.status, StatusCode::OK);
    spec.check("get", "/api/v5/command/{id}", one.status, &one.body);
    assert_eq!(one.body["id"], posted.body["id"]);

    let list = send(&app, "GET", "/api/v5/command", None).await;
    assert_eq!(list.status, StatusCode::OK);
    spec.check("get", "/api/v5/command", list.status, &list.body);
    assert_eq!(list.body.as_array().map(Vec::len), Some(1), "{}", list.body);

    let cancelled = send(&app, "DELETE", &format!("/api/v5/command/{id}"), None).await;
    assert_eq!(cancelled.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/command/{id}",
        cancelled.status,
        &cancelled.body,
    );
    let after = send(&app, "GET", &format!("/api/v5/command/{id}"), None).await;
    assert_eq!(after.body["status"], "cancelled");
    spec.check("get", "/api/v5/command/{id}", after.status, &after.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn list_orders_started_first_and_shows_recently_ended(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let mut ids = Vec::new();
    for body in [
        json!({"name": "RssSync", "priority": "low"}),
        json!({"name": "RefreshSeries", "seriesIds": [1]}),
        json!({"name": "RefreshSeries", "seriesIds": [2], "priority": "high"}),
    ] {
        let reply = send(&app, "POST", "/api/v5/command", Some(body)).await;
        ids.push(reply.body["id"].as_i64().unwrap());
    }
    // The high-priority command is claimed first and runs.
    let started = commands::claim(&pool, Uuid::new_v4(), std::time::Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(i64::from(started.id), ids[2]);

    let list = send(&app, "GET", "/api/v5/command", None).await;
    spec.check("get", "/api/v5/command", list.status, &list.body);
    let order: Vec<i64> = list
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|command| command["id"].as_i64().unwrap())
        .collect();
    assert_eq!(
        order,
        vec![ids[2], ids[1], ids[0]],
        "started, then queued by priority"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn errors_use_upstream_shapes(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());

    // Blank name: a FluentValidation-style array, as upstream.
    let blank = send(&app, "POST", "/api/v5/command", Some(json!({"name": " "}))).await;
    assert_eq!(blank.status, StatusCode::BAD_REQUEST);
    assert_eq!(blank.body[0]["propertyName"], "Name", "{}", blank.body);
    assert_eq!(blank.body[0]["severity"], "error");
    let shape =
        json!({"type": "array", "items": {"$ref": "#/components/schemas/ValidationFailure"}});
    let mut schema = shape.as_object().unwrap().clone();
    let mut components = spec.document["components"].clone();
    to_json_schema(&mut components);
    schema.insert("components".to_owned(), components);
    let validator = jsonschema::draft202012::new(&Value::Object(schema)).unwrap();
    assert!(
        validator.is_valid(&blank.body),
        "not a ValidationFailure array: {}",
        blank.body
    );

    // Unknown command: 400 with a message, and no stack trace anywhere.
    let unknown = send(
        &app,
        "POST",
        "/api/v5/command",
        Some(json!({"name": "NoSuchThing"})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.body["message"], "Unknown command: NoSuchThing");
    assert!(
        unknown.body.get("description").is_none(),
        "{}",
        unknown.body
    );

    // Not JSON: 415 like upstream's [Consumes].
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v5/command")
                .header("X-Api-Key", KEY)
                .header(header::CONTENT_TYPE, "text/plain")
                .body(Body::from("name=RssSync"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // Unknown ids: 404 for get and cancel; 409 for cancelling a running one.
    assert_eq!(
        send(&app, "GET", "/api/v5/command/999999", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&app, "DELETE", "/api/v5/command/999999", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let posted = send(
        &app,
        "POST",
        "/api/v5/command",
        Some(json!({"name": "RssSync"})),
    )
    .await;
    commands::claim(&pool, Uuid::new_v4(), std::time::Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    let id = posted.body["id"].as_i64().unwrap();
    let conflict = send(&app, "DELETE", &format!("/api/v5/command/{id}"), None).await;
    assert_eq!(conflict.status, StatusCode::CONFLICT);
    assert_eq!(conflict.body["message"], "Unable to cancel task");
}

/// A fictional show; nothing here is real TMDB data.
const SHOW: i64 = 900_001;

fn tmdb_client(fake: &FakeTmdb) -> Arc<TmdbClient> {
    Arc::new(
        TmdbClient::with_base_url(
            Secret::new("test-key".to_owned()),
            fake.base_url.clone(),
            Duration::ZERO,
        )
        .unwrap()
        .with_image_base(format!("{}/t/p", fake.base_url)),
    )
}

fn tmdb_episode(id: i64, season: i32, number: i32) -> Value {
    json!({"id": id, "season_number": season, "episode_number": number,
           "name": format!("Episode {id}"), "air_date": format!("2003-0{}-1{number}", season.max(1)),
           "runtime": 22, "episode_type": "standard"})
}

/// The show on the fake TMDB: a special, 3 + 2 episodes, a DVD order that
/// swaps the first two, and an absolute order.
fn serve_show(fake: &FakeTmdb) {
    fake.serve(
        &format!("/tv/{SHOW}"),
        json!({
            "id": SHOW, "name": "Possible Agents", "original_name": "Possible Agents",
            "status": "Ended", "first_air_date": "2002-06-07", "last_air_date": "2007-09-07",
            "episode_run_time": [22], "genres": [{"id": 16, "name": "Animation"}],
            "networks": [{"id": 1, "name": "Imaginary Channel"}], "origin_country": ["US"],
            "original_language": "en", "poster_path": "/poster.jpg", "vote_average": 7.5, "vote_count": 100,
            "seasons": [{"season_number": 0}, {"season_number": 1}, {"season_number": 2}],
            "external_ids": {"tvdb_id": 70001, "imdb_id": "tt0000001"},
            "episode_groups": {"results": [
                {"id": "grp-dvd", "name": "DVD Order", "type": 3, "episode_count": 5, "group_count": 2},
                {"id": "grp-abs", "name": "Absolute", "type": 2, "episode_count": 5, "group_count": 1}]}
        }),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/0"),
        json!({"season_number": 0, "episodes": [tmdb_episode(1000, 0, 1)]}),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [
            tmdb_episode(1101, 1, 1), tmdb_episode(1102, 1, 2), tmdb_episode(1103, 1, 3)]}),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/2"),
        json!({"season_number": 2, "episodes": [tmdb_episode(1201, 2, 1), tmdb_episode(1202, 2, 2)]}),
    );
    fake.serve(
        "/tv/episode_group/grp-dvd",
        json!({"id": "grp-dvd", "name": "DVD Order", "type": 3, "groups": [
            {"id": "v1", "name": "Volume 1", "order": 1, "episodes": [
                {"id": 1102, "order": 0}, {"id": 1101, "order": 1}, {"id": 1103, "order": 2}]},
            {"id": "v2", "name": "Volume 2", "order": 2, "episodes": [
                {"id": 1201, "order": 0}, {"id": 1202, "order": 1}]}]}),
    );
    fake.serve(
        "/tv/episode_group/grp-abs",
        json!({"id": "grp-abs", "name": "Absolute", "type": 2, "groups": [
            {"id": "a1", "name": "Episodes", "order": 1, "episodes": [
                {"id": 1101, "order": 0}, {"id": 1102, "order": 1}, {"id": 1103, "order": 2},
                {"id": 1201, "order": 3}, {"id": 1202, "order": 4}]}]}),
    );
}

struct Library {
    fake: FakeTmdb,
    series: i32,
    /// The episode TMDB calls 1101 (S01E01 in the aired order).
    first: i32,
    file: i32,
}

/// Adds the show, refreshes it from the fake TMDB, and gives S01E01 a file.
async fn library_with_show(pool: &PgPool) -> Library {
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(
        &mut connection,
        &NewSeries {
            title: "Possible Agents".to_owned(),
            sort_title: "possible agents".to_owned(),
            clean_title: "possibleagents".to_owned(),
            title_slug: "possible-agents".to_owned(),
            path: "/tv/Possible Agents".to_owned(),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: SeriesType::Standard,
            quality_profile_id: 1,
            monitored: true,
            season_folder: true,
        },
    )
    .await
    .unwrap();
    library::set_series_external_id(
        &mut connection,
        series,
        ExternalProvider::Tmdb,
        &SHOW.to_string(),
    )
    .await
    .unwrap();
    denkeeper_metadata::refresh_series(pool, &tmdb_client(&fake), series)
        .await
        .unwrap();
    // A refresh leaves new specials unmonitored, as upstream (D182); the
    // tests here read the show with its special monitored.
    library::set_season_monitored(&mut connection, series, 0, true)
        .await
        .unwrap();
    let first = library::episodes_by_external_id(&mut connection, series, "tmdb")
        .await
        .unwrap()["1101"];
    let file = library::insert_episode_file(
        &mut connection,
        &NewEpisodeFile {
            series_id: series,
            relative_path: "Season 1/s01e01.mkv".to_owned(),
            size: 1000,
            scene_name: None,
            release_group: Some("GRP".to_owned()),
            quality: json!({}),
        },
        &[Coverage {
            episode_id: first,
            part: 0,
        }],
    )
    .await
    .unwrap();
    Library {
        fake,
        series,
        first,
        file,
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_reads_match_the_spec(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool);

    let all = send(&app, "GET", "/api/v5/series", None).await;
    assert_eq!(all.status, StatusCode::OK);
    spec.check("get", "/api/v5/series", all.status, &all.body);
    let series = &all.body[0];
    assert_eq!(all.body.as_array().map(Vec::len), Some(1));
    assert_eq!(series["id"], show.series);
    assert_eq!(series["title"], "Possible Agents");
    assert_eq!(series["status"], "ended");
    assert_eq!(series["ended"], true);
    assert_eq!(
        (series["tmdbId"].as_i64(), series["tvdbId"].as_i64()),
        (Some(SHOW), Some(70001))
    );
    assert_eq!(series["imdbId"], "tt0000001");
    assert_eq!(series["seasonType"], "official");
    assert_eq!(
        series["remotePoster"],
        "https://image.tmdb.org/t/p/original/poster.jpg"
    );
    assert_eq!(series["folder"], "Possible Agents");
    let seasons: Vec<i64> = series["seasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|season| season["seasonNumber"].as_i64().unwrap())
        .collect();
    assert_eq!(seasons, vec![0, 1, 2]);
    let kinds: Vec<&str> = series["seasonTypes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| kind["type"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains(&"official") && kinds.contains(&"dvd") && kinds.contains(&"absolute"),
        "{kinds:?}"
    );
    let statistics = &series["statistics"];
    assert_eq!(statistics["seasonCount"], 2, "specials don't count");
    assert_eq!(statistics["totalEpisodeCount"], 6);
    assert_eq!(statistics["episodeFileCount"], 1);
    assert_eq!(statistics["sizeOnDisk"], 1000);
    assert_eq!(statistics["releaseGroups"], json!(["GRP"]));
    let season_one = &series["seasons"][1]["statistics"];
    assert_eq!(season_one["episodeFileCount"], 1);
    assert_eq!(season_one["totalEpisodeCount"], 3);

    let by_tvdb = send(&app, "GET", "/api/v5/series?tvdbId=70001", None).await;
    spec.check("get", "/api/v5/series", by_tvdb.status, &by_tvdb.body);
    assert_eq!(by_tvdb.body.as_array().map(Vec::len), Some(1));
    let other_tvdb = send(&app, "GET", "/api/v5/series?TVDBID=5", None).await;
    assert_eq!(other_tvdb.body, json!([]));

    let one = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(one.status, StatusCode::OK);
    spec.check("get", "/api/v5/series/{id}", one.status, &one.body);
    assert_eq!(&one.body, series);
    let missing = send(&app, "GET", "/api/v5/series/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    spec.check("get", "/api/v5/series/{id}", missing.status, &missing.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn episode_reads_match_the_spec_and_follow_the_display_ordering(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let numbers = |body: &Value| -> Vec<(i64, i64)> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|episode| {
                (
                    episode["seasonNumber"].as_i64().unwrap(),
                    episode["episodeNumber"].as_i64().unwrap(),
                )
            })
            .collect()
    };

    let all = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(all.status, StatusCode::OK);
    spec.check("get", "/api/v5/episode", all.status, &all.body);
    assert_eq!(
        numbers(&all.body),
        vec![(0, 1), (1, 1), (1, 2), (1, 3), (2, 1), (2, 2)]
    );
    let first = &all.body[1];
    assert_eq!(first["id"], show.first);
    assert_eq!(first["hasFile"], true);
    assert_eq!(first["episodeFileId"], show.file);
    assert_eq!(first["airDate"], "2003-01-11");
    assert_eq!(
        first["absoluteEpisodeNumber"], 1,
        "from the absolute ordering"
    );
    assert_eq!(all.body[2]["hasFile"], false);
    assert_eq!(all.body[2]["episodeFileId"], 0);

    let season = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}&seasonNumber=1", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/episode", season.status, &season.body);
    assert_eq!(numbers(&season.body), vec![(1, 1), (1, 2), (1, 3)]);

    let ids = format!(
        "/api/v5/episode?episodeIds={}&episodeIds={}",
        all.body[1]["id"], all.body[4]["id"]
    );
    let by_ids = send(&app, "GET", &ids, None).await;
    spec.check("get", "/api/v5/episode", by_ids.status, &by_ids.body);
    assert_eq!(numbers(&by_ids.body), vec![(1, 1), (2, 1)]);

    let by_file = send(
        &app,
        "GET",
        &format!("/api/v5/episode?episodeFileId={}", show.file),
        None,
    )
    .await;
    spec.check("get", "/api/v5/episode", by_file.status, &by_file.body);
    assert_eq!(by_file.body.as_array().map(Vec::len), Some(1));
    assert_eq!(by_file.body[0]["id"], show.first);

    let nothing = send(&app, "GET", "/api/v5/episode", None).await;
    assert_eq!(nothing.status, StatusCode::BAD_REQUEST);
    // The spec declares this 400 without a body, but upstream throws
    // BadRequestException, which its middleware sends as an ErrorModel
    // (FINDINGS.md); the body follows the runtime.
    assert_eq!(
        nothing.body["message"],
        "seriesId or episodeIds must be provided"
    );

    let one = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    assert_eq!(one.status, StatusCode::OK);
    spec.check("get", "/api/v5/episode/{id}", one.status, &one.body);
    // One episode always carries its images, as upstream (D90).
    let mut without_images = one.body.clone();
    assert_eq!(
        without_images.as_object_mut().unwrap().remove("images"),
        Some(json!([]))
    );
    assert_eq!(&without_images, first);
    let missing = send(&app, "GET", "/api/v5/episode/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // D14: switching the display ordering renumbers the same episodes.
    let mut connection = pool.acquire().await.unwrap();
    let dvd = library::orderings_of(&mut connection, show.series)
        .await
        .unwrap()
        .into_iter()
        .find(|ordering| ordering.kind == "dvd")
        .unwrap();
    assert!(
        library::set_display_ordering(&mut connection, show.series, dvd.id)
            .await
            .unwrap()
    );
    let renumbered = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    assert_eq!(
        (
            renumbered.body["seasonNumber"].as_i64(),
            renumbered.body["episodeNumber"].as_i64()
        ),
        (Some(1), Some(2))
    );
    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/series/{id}", series.status, &series.body);
    assert_eq!(series.body["seasonType"], "dvd");
    let after = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(
        after.body.as_array().map(Vec::len),
        Some(5),
        "the DVD order has no special, so it isn't listed (D16)"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn lookup_searches_tmdb_and_knows_library_series(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    show.fake.serve(
        "/search/tv",
        json!({"page": 1, "total_pages": 1, "results": [
            {"id": 900_002, "name": "Possible Agents: Next", "first_air_date": "2010-01-01", "poster_path": "/n.jpg"},
            {"id": SHOW, "name": "Possible Agents"}]}),
    );
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&show.fake)));

    let found = send(
        &app,
        "GET",
        "/api/v5/series/lookup?term=possible%20agents",
        None,
    )
    .await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    spec.check("get", "/api/v5/series/lookup", found.status, &found.body);
    let new = &found.body[0];
    assert_eq!(new["id"], 0);
    assert_eq!(new["tmdbId"], 900_002);
    assert_eq!(new["titleSlug"], "possible-agents-next");
    assert_eq!(new["year"], 2010);
    assert_eq!(
        new["remotePoster"],
        "https://image.tmdb.org/t/p/original/n.jpg"
    );
    assert!(new.get("path").is_none());
    let known = &found.body[1];
    assert_eq!(
        known["id"], show.series,
        "library series come back as themselves"
    );
    assert_eq!(known["path"], "/tv/Possible Agents");
    assert!(
        show.fake
            .seen()
            .iter()
            .any(|seen| seen.path == "/search/tv" && seen.query.contains("query=possible+agents"))
    );

    let by_id = send(
        &app,
        "GET",
        &format!("/api/v5/series/lookup?term=tmdb:{SHOW}"),
        None,
    )
    .await;
    spec.check("get", "/api/v5/series/lookup", by_id.status, &by_id.body);
    assert_eq!(by_id.body[0]["id"], show.series);
    let unknown = send(&app, "GET", "/api/v5/series/lookup?term=tmdb:123", None).await;
    assert_eq!(
        unknown.body,
        json!([]),
        "an id TMDB doesn't know finds nothing"
    );
    let not_an_id = send(&app, "GET", "/api/v5/series/lookup?term=tvdb:abc", None).await;
    assert_eq!(not_an_id.body, json!([]));

    let without_key = send(
        &app_with_tmdb(pool, None),
        "GET",
        "/api/v5/series/lookup?term=x",
        None,
    )
    .await;
    assert_eq!(without_key.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        without_key.body["message"]
            .as_str()
            .unwrap()
            .contains("tmdb_api_key"),
        "{}",
        without_key.body
    );
}

/// `body` is a non-empty `ValidationFailure` array; returns the first failure.
fn first_validation_failure<'a>(spec: &Spec, body: &'a Value) -> &'a Value {
    let schema = json!({"type": "array", "minItems": 1,
                        "items": {"$ref": "#/components/schemas/ValidationFailure"}});
    // The components' patches (`Command`, exclusions) aren't reachable
    // from `ValidationFailure`.
    let validator = spec.validator(
        "a ValidationFailure array, not empty",
        schema.as_object().unwrap(),
    );
    assert!(
        validator.is_valid(body),
        "not a ValidationFailure array: {body}"
    );
    &body[0]
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn root_folders_add_list_get_and_delete(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    std::fs::create_dir_all(disk.path().join("a/Possible Agents")).unwrap();
    std::fs::create_dir(disk.path().join("Unknown Show")).unwrap();
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(format!("{root}/a/Possible Agents"))
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone());

    // Case-insensitive body, trailing slash cleaned.
    let posted = send(
        &app,
        "POST",
        "/api/v5/rootfolder",
        Some(json!({"PATH": format!("{root}/")})),
    )
    .await;
    assert_eq!(posted.status, StatusCode::CREATED, "{}", posted.body);
    spec.check("post", "/api/v5/rootfolder", posted.status, &posted.body);
    let id = posted.body["id"].as_i64().unwrap();
    assert_eq!(
        posted.location.as_deref(),
        Some(format!("/api/v5/rootfolder/{id}").as_str())
    );
    assert_eq!(posted.body["path"], root.as_str());
    assert_eq!(posted.body["accessible"], true);
    assert_eq!(posted.body["isEmpty"], false);
    assert!(posted.body["freeSpace"].as_i64().unwrap() > 0);
    let unmapped: Vec<&str> = posted.body["unmappedFolders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|folder| folder["name"].as_str().unwrap())
        .collect();
    assert_eq!(unmapped, vec!["a", "Unknown Show"], "sorted ignoring case");
    assert_eq!(
        posted.body["unmappedFolders"][1]["path"],
        format!("{root}/Unknown Show")
    );
    assert_eq!(
        posted.body["unmappedFolders"][1]["relativePath"],
        "Unknown Show"
    );

    // Free space moves between calls; everything else must match.
    let without_space = |folder: &Value| {
        let mut folder = folder.clone();
        let object = folder.as_object_mut().unwrap();
        object.remove("freeSpace");
        object.remove("totalSpace");
        folder
    };
    let list = send(&app, "GET", "/api/v5/rootfolder", None).await;
    spec.check("get", "/api/v5/rootfolder", list.status, &list.body);
    assert_eq!(list.body.as_array().map(Vec::len), Some(1));
    assert_eq!(without_space(&list.body[0]), without_space(&posted.body));
    let one = send(
        &app,
        "GET",
        &format!("/api/v5/rootfolder/{id}?timeout=false"),
        None,
    )
    .await;
    spec.check("get", "/api/v5/rootfolder/{id}", one.status, &one.body);
    assert_eq!(without_space(&one.body), without_space(&posted.body));

    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(
        series.body["rootFolderPath"],
        root.as_str(),
        "the root folder holding the series"
    );

    let deleted = send(&app, "DELETE", &format!("/api/v5/rootfolder/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/rootfolder/{id}",
        deleted.status,
        &deleted.body,
    );
    let missing = send(&app, "GET", &format!("/api/v5/rootfolder/{id}"), None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    spec.check(
        "get",
        "/api/v5/rootfolder/{id}",
        missing.status,
        &missing.body,
    );
    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(
        series.status,
        StatusCode::OK,
        "series survive their root folder"
    );
    assert_eq!(
        series.body["rootFolderPath"],
        format!("{root}/a"),
        "without a root folder, the series folder's parent"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn root_folder_paths_are_validated_in_upstream_order(pool: PgPool) {
    let spec = Spec::load();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    let app = app(pool.clone());
    let failure = |path: Value| {
        let app = app.clone();
        async move {
            let reply = send(
                &app,
                "POST",
                "/api/v5/rootfolder",
                Some(json!({"path": path})),
            )
            .await;
            assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
            reply.body
        }
    };

    for (path, code, message) in [
        (
            json!("relative/tv"),
            "PathValidator",
            "Invalid Path: 'relative/tv'".to_owned(),
        ),
        (json!(null), "PathValidator", "Invalid Path: ''".to_owned()),
        (
            json!(format!("{root}/../x")),
            "PathValidator",
            format!("Invalid Path: '{root}/../x'"),
        ),
        (
            json!(format!("{root}/nope")),
            "PathExistsValidator",
            format!("Path '{root}/nope' does not exist"),
        ),
        (
            json!("/usr/bin"),
            "SystemFolderValidator",
            "Path '/usr/bin' is set to system folder /usr/bin".to_owned(),
        ),
    ] {
        let body = failure(path).await;
        let first = first_validation_failure(spec, &body);
        assert_eq!(first["propertyName"], "Path");
        assert_eq!(first["errorCode"], code, "{body}");
        assert_eq!(first["errorMessage"], message.as_str());
    }

    let added = send(
        &app,
        "POST",
        "/api/v5/rootfolder",
        Some(json!({"path": root})),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED);
    let again = failure(json!(format!("{root}//"))).await;
    let first = first_validation_failure(spec, &again);
    assert_eq!(first["errorCode"], "RootFolderValidator");
    assert_eq!(
        first["errorMessage"],
        format!("Path '{root}' is already configured as a root folder")
    );

    // A root folder that went away is listed as inaccessible, not an error.
    library::insert_root_folder(&pool, &format!("{root}/gone"))
        .await
        .unwrap();
    let list = send(&app, "GET", "/api/v5/rootfolder", None).await;
    assert_eq!(list.status, StatusCode::OK);
    spec.check("get", "/api/v5/rootfolder", list.status, &list.body);
    let gone = list
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|folder| folder["path"] == format!("{root}/gone"))
        .unwrap();
    assert_eq!(gone["accessible"], false);
    assert!(gone.get("freeSpace").is_none(), "{gone}");
    assert_eq!(gone["unmappedFolders"], json!([]));
}

/// A root folder on a temporary disk, through the API.
async fn root_folder(app: &Router) -> (tempfile::TempDir, String) {
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    let added = send(
        app,
        "POST",
        "/api/v5/rootfolder",
        Some(json!({"path": root})),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    (disk, root)
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn new_series_folders_follow_the_series_folder_format(pool: PgPool) {
    sqlx::query(
        "UPDATE naming_config SET series_folder_format = '{Series Title} [tmdbid-{TmdbId}]'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&fake)));
    let (_disk, root) = root_folder(&app).await;
    let added = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(json!({
            "title": "Possible Agents", "tmdbId": SHOW, "rootFolderPath": root,
            "qualityProfileId": 1, "seasonType": "official", "monitored": true,
            "seasonFolder": true, "addOptions": {"monitor": "none"}
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert_eq!(
        added.body["path"],
        format!("{root}/Possible Agents [tmdbid-{SHOW}]")
    );
}

/// Upstream's `SeriesFolderController`: the folder the naming settings give
/// a stored series, with the language it is named in.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_folder_follows_the_series_folder_format(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let path = format!("/api/v5/series/{}/folder", show.series);
    let plain = send(&app, "GET", &path, None).await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.body);
    spec.check(
        "get",
        "/api/v5/series/{id}/folder",
        plain.status,
        &plain.body,
    );
    assert_eq!(
        plain.body,
        json!({"language": {"id": 1, "name": "English"}, "folder": "Possible Agents"}),
        "the default format, in the title's language"
    );

    sqlx::query(
        "UPDATE naming_config SET series_folder_format = '{Series Title} [tmdbid-{TmdbId}]'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let french = send(&app, "GET", &format!("{path}?language=2"), None).await;
    assert_eq!(french.status, StatusCode::OK, "{}", french.body);
    assert_eq!(
        french.body,
        json!({
            "language": {"id": 2, "name": "French"},
            "folder": format!("Possible Agents [tmdbid-{SHOW}]")
        }),
        "no translation kept: the title, in the asked-for language"
    );
    let unknown = send(&app, "GET", &format!("{path}?language=9999"), None).await;
    assert_eq!(
        unknown.body["language"],
        json!({"id": 1, "name": "English"}),
        "an unknown language falls back to the series': {}",
        unknown.body
    );

    let missing = send(&app, "GET", "/api/v5/series/999999/folder", None).await;
    assert_eq!(
        missing.status,
        StatusCode::NOT_FOUND,
        "no such series: {}",
        missing.body
    );
}

/// The add's search choice is queued after the new series' refresh and
/// scan, once (upstream's `SeriesScannedHandler`; D153).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_new_series_is_searched_after_its_first_refresh(pool: PgPool) {
    // A series id no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('series', 'id'), 71000)")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::media_cover::use_root(tempfile::tempdir().unwrap().keep());
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(pool.clone(), Some(tmdb.clone()));
    let (_disk, root) = root_folder(&app).await;
    let added = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(json!({
            "title": "Possible Agents", "tmdbId": SHOW, "rootFolderPath": root,
            "qualityProfileId": 1, "seasonType": "official", "monitored": true,
            "seasonFolder": true, "tags": [],
            "addOptions": {"monitor": "all", "searchForMissingEpisodes": true}
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let id = added.body["id"].as_i64().unwrap();
    let searches = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, Value)>(
                "SELECT name, body FROM commands WHERE name LIKE '%Search' ORDER BY id",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert!(searches().await.is_empty(), "nothing before the refresh");
    let registry = denkeeper_server::commands::registry(pool.clone(), Some(tmdb), None);
    let refresh = || async {
        registry
            .get("RefreshSeries")
            .unwrap()
            .start(command(
                "RefreshSeries",
                json!({"seriesIds": [id], "isNewSeries": true}),
            ))
            .await
            .unwrap()
    };
    refresh().await;
    assert_eq!(
        searches().await,
        vec![("MissingEpisodeSearch".to_owned(), json!({"seriesId": id}))]
    );
    refresh().await;
    assert_eq!(searches().await.len(), 1, "an add searches once");

    // The scheduled refresh of everything skips a series fetched within
    // six hours; a user's fetches it (D156).
    let fetches = || {
        fake.seen()
            .iter()
            .filter(|seen| seen.path == format!("/tv/{SHOW}"))
            .count()
    };
    let before = fetches();
    let mut scheduled = command("RefreshSeries", json!({}));
    scheduled.trigger = denkeeper_db::commands::Trigger::Scheduled;
    registry
        .get("RefreshSeries")
        .unwrap()
        .start(scheduled.clone())
        .await
        .unwrap();
    assert_eq!(fetches(), before, "fresh: skipped");
    sqlx::query("UPDATE series SET last_refreshed = now() - interval '31 days'")
        .execute(&pool)
        .await
        .unwrap();
    registry
        .get("RefreshSeries")
        .unwrap()
        .start(scheduled)
        .await
        .unwrap();
    assert_eq!(fetches(), before + 1, "a month on: fetched");
    registry
        .get("RefreshSeries")
        .unwrap()
        .start(command("RefreshSeries", json!({})))
        .await
        .unwrap();
    assert_eq!(fetches(), before + 2, "a user's refresh fetches all");
}

/// A series the scheduled refresh skips is still scanned, and its metadata
/// files are written after the scan as after any (upstream's
/// `MetadataService.CreateAfterSeriesScan` on `SeriesScannedEvent`; D71,
/// D156).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_skipped_series_gets_its_metadata_files_from_the_scheduled_refresh(pool: PgPool) {
    // A series id no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('series', 'id'), 73000)")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::media_cover::use_root(tempfile::tempdir().unwrap().keep());
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let library_folder = folder.path().join("tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(library_folder.to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();
    let mut kodi = send(&app, "GET", "/api/v5/metadata", None).await.body[0].clone();
    kodi["enable"] = json!(true);
    let id = kodi["id"].as_i64().unwrap();
    let saved = send(&app, "PUT", &format!("/api/v5/metadata/{id}"), Some(kodi)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let fetches = || {
        show.fake
            .seen()
            .iter()
            .filter(|seen| seen.path == format!("/tv/{SHOW}"))
            .count()
    };
    let before = fetches();
    let registry =
        denkeeper_server::commands::registry(pool.clone(), Some(tmdb_client(&show.fake)), None);
    let mut scheduled = command("RefreshSeries", json!({}));
    scheduled.trigger = denkeeper_db::commands::Trigger::Scheduled;
    registry
        .get("RefreshSeries")
        .unwrap()
        .start(scheduled)
        .await
        .unwrap();
    assert_eq!(fetches(), before, "refreshed just now: skipped");
    let tvshow = std::fs::read_to_string(library_folder.join("tvshow.nfo")).unwrap_or_default();
    assert!(
        tvshow.contains("<title>Possible Agents</title>"),
        "the skipped series' NFO is written after its scan: {tvshow:?}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn add_refresh_and_delete_a_series(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(pool.clone(), Some(tmdb.clone()));
    let (_disk, root) = root_folder(&app).await;
    let request = json!({
        "title": "Whatever the client shows", "tmdbId": SHOW, "rootFolderPath": root,
        "qualityProfileId": 1, "seasonType": "official", "monitored": true, "seasonFolder": true,
        "tags": [], "addOptions": {"monitor": "firstSeason", "searchForMissingEpisodes": true}
    });

    let added = send(&app, "POST", "/api/v5/series", Some(request.clone())).await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    spec.check("post", "/api/v5/series", added.status, &added.body);
    let id = added.body["id"].as_i64().unwrap();
    assert_eq!(
        added.location.as_deref(),
        Some(format!("/api/v5/series/{id}").as_str())
    );
    assert_eq!(added.body["title"], "Possible Agents", "TMDB's title");
    assert_eq!(added.body["path"], format!("{root}/Possible Agents"));
    assert_eq!(added.body["rootFolderPath"], root.as_str());
    assert_eq!(added.body["tmdbId"], SHOW);
    assert_eq!(added.body["monitored"], true);
    assert_eq!(added.body["qualityProfileId"], 1);

    // The refresh is queued with the series, as upstream's SeriesAddedHandler.
    let queued = send(&app, "GET", "/api/v5/command", None).await;
    let refresh = &queued.body[0];
    assert_eq!(refresh["name"], "RefreshSeries");
    assert_eq!(refresh["body"]["seriesIds"], json!([id]));
    assert_eq!(refresh["body"]["isNewSeries"], true);

    // Running it applies "first season".
    let series_id = i32::try_from(id).unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, series_id)
        .await
        .unwrap();
    let episodes = send(&app, "GET", &format!("/api/v5/episode?seriesId={id}"), None).await;
    let watched: Vec<(i64, bool)> = episodes
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|episode| {
            (
                episode["seasonNumber"].as_i64().unwrap(),
                episode["monitored"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        watched,
        vec![
            (0, false),
            (1, true),
            (1, true),
            (1, true),
            (2, false),
            (2, false)
        ]
    );
    let series = send(&app, "GET", &format!("/api/v5/series/{id}"), None).await;
    let seasons: Vec<bool> = series.body["seasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|season| season["monitored"].as_bool().unwrap())
        .collect();
    assert_eq!(seasons, vec![false, true, false]);

    // Again, by either id: already added.
    let again = send(&app, "POST", "/api/v5/series", Some(request.clone())).await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    let failure = first_validation_failure(spec, &again.body);
    assert_eq!(
        (
            failure["propertyName"].as_str(),
            failure["errorMessage"].as_str()
        ),
        (Some("TmdbId"), Some("This series has already been added"))
    );
    let mut by_tvdb = request.clone();
    by_tvdb["tmdbId"] = json!(0);
    by_tvdb["tvdbId"] = json!(70001);
    let again = send(&app, "POST", "/api/v5/series", Some(by_tvdb.clone())).await;
    assert_eq!(
        first_validation_failure(spec, &again.body)["propertyName"],
        "TvdbId"
    );

    // Delete: an unreadable deleteFiles is refused, never guessed (the
    // folder delete itself is in `series_folders_move_and_are_deleted_on_request`).
    let refused = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{id}?deleteFiles=maybe"),
        None,
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{id}?deleteFiles=false&addImportListExclusion=true"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/series/{id}",
        deleted.status,
        &deleted.body,
    );
    assert_eq!(
        send(&app, "GET", &format!("/api/v5/series/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&app, "DELETE", &format!("/api/v5/series/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM episodes")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "episodes go with the series");

    // A client that only knows the TVDB id: resolved through TMDB's /find.
    fake.serve(
        "/find/70001",
        json!({"tv_results": [{"id": SHOW, "name": "Possible Agents"}]}),
    );
    let added = send(&app, "POST", "/api/v5/series", Some(by_tvdb)).await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert_eq!(added.body["tmdbId"], SHOW);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn adding_a_series_is_validated_as_upstream(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&fake)));
    let (disk, root) = root_folder(&app).await;
    let failures = |body: &Value| -> Vec<(String, String)> {
        first_validation_failure(spec, body);
        body.as_array()
            .unwrap()
            .iter()
            .map(|failure| {
                (
                    failure["propertyName"].as_str().unwrap().to_owned(),
                    failure["errorCode"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let pair = |property: &str, code: &str| (property.to_owned(), code.to_owned());

    let empty = send(&app, "POST", "/api/v5/series", Some(json!({}))).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        failures(&empty.body),
        vec![
            pair("Path", "NotEmptyValidator"),
            pair("RootFolderPath", "NotEmptyValidator"),
            pair("QualityProfileId", "GreaterThanValidator"),
            pair("SeasonType", "NotEmptyValidator"),
            pair("Title", "NotEmptyValidator"),
            pair("TvdbId", "GreaterThanValidator"),
        ]
    );
    assert_eq!(
        empty.body[2]["errorMessage"],
        "'Quality Profile Id' must be greater than '0'."
    );

    let valid = json!({"title": "Possible Agents", "tmdbId": SHOW, "rootFolderPath": root,
                       "qualityProfileId": 1, "seasonType": "official"});
    let with = |field: &str, value: Value| {
        let mut body = valid.clone();
        body[field] = value;
        body
    };
    for (body, expected) in [
        (
            with("rootFolderPath", json!(format!("{root}/elsewhere"))),
            pair("RootFolderPath", "RootFolderExistsValidator"),
        ),
        (
            with("tags", json!([42])),
            pair("Tags", "TagExistsValidator"),
        ),
        (
            with("path", json!(root)),
            pair("Path", "RootFolderValidator"),
        ),
        (
            with("path", json!("/usr/bin/show")),
            pair("Path", "SystemFolderValidator"),
        ),
    ] {
        let reply = send(&app, "POST", "/api/v5/series", Some(body)).await;
        assert_eq!(failures(&reply.body), vec![expected], "{}", reply.body);
    }

    // A root folder named like the series.
    std::fs::create_dir(disk.path().join("Possible Agents")).unwrap();
    let named = format!("{root}/Possible Agents");
    send(
        &app,
        "POST",
        "/api/v5/rootfolder",
        Some(json!({"path": named})),
    )
    .await;
    let reply = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(with("rootFolderPath", json!(named))),
    )
    .await;
    assert_eq!(
        failures(&reply.body),
        vec![pair("RootFolderPath", "SeriesFolderAsRootFolderValidator")]
    );

    // An unknown id at TMDB (its /find answers an empty list).
    fake.serve("/find/5", json!({"tv_results": []}));
    let reply = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(with("tmdbId", json!(123))),
    )
    .await;
    assert_eq!(
        failures(&reply.body),
        vec![pair("TmdbId", "SeriesNotFound")]
    );
    let reply = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(
            with("tvdbId", json!(5))
                .as_object()
                .map(|object| {
                    let mut object = object.clone();
                    object.remove("tmdbId");
                    Value::Object(object)
                })
                .unwrap(),
        ),
    )
    .await;
    assert_eq!(
        failures(&reply.body),
        vec![pair("TvdbId", "SeriesNotFound")]
    );

    // A series inside another's folder makes that folder an ancestor.
    let first = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(with("path", json!(format!("{root}/shows/inner")))),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    let reply = send(
        &app,
        "POST",
        "/api/v5/series",
        Some(
            json!({"title": "Other", "tmdbId": 900_002, "path": format!("{root}/shows"),
        "qualityProfileId": 1, "seasonType": "official"}),
        ),
    )
    .await;
    assert_eq!(
        failures(&reply.body),
        vec![pair("Path", "SeriesAncestorValidator")]
    );

    // A valid request without TMDB: 503, nothing added.
    let without = send(
        &app_with_tmdb(pool.clone(), None),
        "POST",
        "/api/v5/series",
        Some(with("tmdbId", json!(900_003))),
    )
    .await;
    assert_eq!(without.status, StatusCode::SERVICE_UNAVAILABLE);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM series")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

/// `(seasonNumber, monitored)` of every listed episode, in order.
async fn episode_flags(app: &Router, series: i32) -> Vec<(i64, i64, bool)> {
    let episodes = send(
        app,
        "GET",
        &format!("/api/v5/episode?seriesId={series}"),
        None,
    )
    .await;
    episodes
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|episode| {
            (
                episode["seasonNumber"].as_i64().unwrap(),
                episode["episodeNumber"].as_i64().unwrap(),
                episode["monitored"].as_bool().unwrap(),
            )
        })
        .collect()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn editing_a_series_applies_upstream_fields_seasons_and_season_type(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('kids') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let app = app(pool.clone());
    let uri = format!("/api/v5/series/{}", show.series);
    let mut body = send(&app, "GET", &uri, None).await.body;
    body["monitored"] = json!(false);
    body["qualityProfileId"] = json!(2);
    body["seasonFolder"] = json!(false);
    body["monitorNewItems"] = json!("none");
    body["seriesType"] = json!("anime");
    body["tags"] = json!([tag]);
    body["seasons"][1]["monitored"] = json!(false);
    // The DVD order, though S01E01 has a file: files cover episodes, not
    // numbers, so switching is safe (upstream refuses).
    body["seasonType"] = json!("dvd");

    let updated = send(&app, "PUT", &uri, Some(body.clone())).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check("put", "/api/v5/series/{id}", updated.status, &updated.body);
    assert_eq!(updated.body["monitored"], false);
    assert_eq!(updated.body["qualityProfileId"], 2);
    assert_eq!(updated.body["seasonFolder"], false);
    assert_eq!(updated.body["monitorNewItems"], "none");
    assert_eq!(updated.body["seriesType"], "anime");
    assert_eq!(updated.body["tags"], json!([tag]));
    assert_eq!(updated.body["seasonType"], "dvd");
    // Season 1 was switched off in the aired order the client saw: its three
    // episodes are off. Shown now in DVD numbers, where 1101 and 1102 swap.
    assert_eq!(
        episode_flags(&app, show.series).await,
        vec![
            (1, 1, false),
            (1, 2, false),
            (1, 3, false),
            (2, 1, true),
            (2, 2, true)
        ]
    );
    let first = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    assert_eq!(
        (
            first.body["seasonNumber"].as_i64(),
            first.body["episodeNumber"].as_i64()
        ),
        (Some(1), Some(2))
    );
    assert_eq!(first.body["hasFile"], true, "the file follows the episode");

    // Path: unchanged with moveFiles is fine; a new path with moveFiles is
    // refused until files can be moved; without it the path just changes.
    let same = send(
        &app,
        "PUT",
        &format!("{uri}?moveFiles=true"),
        Some(updated.body.clone()),
    )
    .await;
    assert_eq!(same.status, StatusCode::ACCEPTED);
    let mut moved = updated.body.clone();
    moved["path"] = json!("/tv/Elsewhere/");
    // A move is queued (D49): the path waits for it.
    let queued = send(
        &app,
        "PUT",
        &format!("{uri}?moveFiles=true"),
        Some(moved.clone()),
    )
    .await;
    assert_eq!(queued.status, StatusCode::ACCEPTED, "{}", queued.body);
    assert_eq!(queued.body["pendingPath"], "/tv/Elsewhere");
    assert_ne!(queued.body["path"], "/tv/Elsewhere");
    // The old folder doesn't exist here, so the move only sets the path.
    let command: i32 = sqlx::query_scalar("SELECT id FROM commands WHERE name = 'MoveSeries'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let command = commands::get(&pool, command).await.unwrap().unwrap();
    denkeeper_server::import::series_folder::move_series(&pool, &command)
        .await
        .unwrap();
    let changed = send(&app, "PUT", &uri, Some(moved)).await;
    assert_eq!(changed.body["path"], "/tv/Elsewhere");
    assert!(
        changed.body.get("pendingPath").is_none(),
        "{}",
        changed.body
    );

    // Validation, every failing property at once.
    let mut bad = updated.body.clone();
    bad["path"] = json!("");
    bad["qualityProfileId"] = json!(0);
    bad["seasonType"] = json!("nope");
    bad["tags"] = json!([999]);
    let reply = send(&app, "PUT", &uri, Some(bad)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    first_validation_failure(spec, &reply.body);
    let codes: Vec<&str> = reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["errorCode"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        vec![
            "NotEmptyValidator",
            "GreaterThanValidator",
            "SeasonTypeExistsValidator",
            "TagExistsValidator"
        ]
    );
    assert_eq!(
        reply.body[2]["errorMessage"],
        "This series has no 'nope' season type; it has: official, dvd, absolute"
    );
    let mut unknown = updated.body.clone();
    unknown["qualityProfileId"] = json!(999);
    let reply = send(&app, "PUT", &uri, Some(unknown)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &reply.body)["errorMessage"],
        "Quality Profile does not exist"
    );

    let missing = send(
        &app,
        "PUT",
        "/api/v5/series/999999",
        Some(updated.body.clone()),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    spec.check("put", "/api/v5/series/{id}", missing.status, &missing.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_database_log_is_paged_and_filtered_by_level(pool: PgPool) {
    use denkeeper_db::log_events::{self, NewLogEvent};
    let spec = Spec::load();
    let app = app(pool.clone());
    let now = chrono::Utc::now();
    let event = |level: &'static str, message: &str, minutes: i64| NewLogEvent {
        time: now - chrono::Duration::minutes(minutes),
        level,
        logger: "server::scheduler".to_owned(),
        message: message.to_owned(),
    };
    log_events::insert_log_events(
        &pool,
        &[
            event("info", "started", 30),
            event("warn", "slow indexer", 20),
            event("error", "import failed", 10),
            event("info", "old", 60 * 24 * 8),
        ],
    )
    .await
    .unwrap();
    // Upstream's seven days.
    let trimmed = log_events::trim_log_events(&pool, now - chrono::Duration::days(7))
        .await
        .unwrap();
    assert_eq!(trimmed, 1);

    let page = send(
        &app,
        "GET",
        "/api/v5/log?page=1&pageSize=2&sortKey=time&sortDirection=descending",
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    spec.check("get", "/api/v5/log", page.status, &page.body);
    assert_eq!(page.body["totalRecords"], 3);
    assert_eq!(page.body["sortKey"], "time");
    let messages = |body: &Value| -> Vec<String> {
        body["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| record["message"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(messages(&page.body), ["import failed", "slow indexer"]);
    assert_eq!(page.body["records"][0]["level"], "error");
    // A level shows it and those above it.
    let warn = send(&app, "GET", "/api/v5/log?level=warn", None).await;
    assert_eq!(messages(&warn.body), ["import failed", "slow indexer"]);
    let oldest = send(
        &app,
        "GET",
        "/api/v5/log?sortDirection=ascending&pageSize=1",
        None,
    )
    .await;
    assert_eq!(messages(&oldest.body), ["started"]);

    assert_eq!(log_events::clear_log_events(&pool).await.unwrap(), 3);
    let empty = send(&app, "GET", "/api/v5/log", None).await;
    assert_eq!(empty.body["totalRecords"], 0);
}

fn auto_tag_rule(name: &str, tag: i32, remove: bool, condition: Value) -> Value {
    json!({
        "name": name, "removeTagsAutomatically": remove, "tags": [tag],
        "specifications": [condition],
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn auto_tagging_rules_are_validated_and_tag_series(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let mut tags = Vec::new();
    for label in ["anime", "hq"] {
        let created = send(&app, "POST", "/api/v5/tag", Some(json!({"label": label}))).await;
        tags.push(i32::try_from(created.body["id"].as_i64().unwrap()).unwrap());
    }
    let (anime, hq) = (tags[0], tags[1]);

    let schema = send(&app, "GET", "/api/v5/autotagging/schema", None).await;
    spec.check(
        "get",
        "/api/v5/autotagging/schema",
        schema.status,
        &schema.body,
    );
    let implementations: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(implementations.len(), 11);
    assert_eq!(implementations.last(), Some(&"SeriesTypeSpecification"));
    let status = &schema.body[7];
    assert_eq!(status["implementationName"], "Status");
    assert_eq!(status["fields"][0]["name"], "status");
    assert_eq!(
        status["fields"][0]["selectOptions"][0],
        json!({"value": -1, "name": "Deleted", "order": -1})
    );
    assert_eq!(schema.body[9]["fields"][1]["label"], "Maximum Year");

    // Upstream's shared validators, then the condition's.
    let refused = send(&app, "POST", "/api/v5/autotagging", Some(json!({}))).await;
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
            "'Name' must not be empty.",
            "'Tags' must not be empty.",
            "Must contain at least one Condition"
        ]
    );
    let empty_genre = json!({"name": "g", "implementation": "GenreSpecification", "fields": []});
    let refused = send(
        &app,
        "POST",
        "/api/v5/autotagging",
        Some(auto_tag_rule("Dramas", anime, false, empty_genre)),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["errorMessage"],
        "'Value' must not be empty."
    );

    let anime_type = json!({
        "name": "Anime", "implementation": "SeriesTypeSpecification",
        "fields": [{"name": "value", "value": 2}],
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/autotagging",
        Some(auto_tag_rule("Anime", anime, false, anime_type)),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v5/autotagging", created.status, &created.body);
    assert_eq!(created.body["specifications"][0]["fields"][0]["value"], 2);
    let taken = send(
        &app,
        "POST",
        "/api/v5/autotagging",
        Some(auto_tag_rule(
            "Anime",
            anime,
            false,
            json!({"name": "m", "implementation": "MonitoredSpecification"}),
        )),
    )
    .await;
    assert_eq!(taken.body[0]["errorMessage"], "Must be unique.");
    let profile_two = json!({
        "name": "Two", "implementation": "QualityProfileSpecification",
        "fields": [{"name": "value", "value": "2"}],
    });
    let second = send(
        &app,
        "POST",
        "/api/v5/autotagging",
        Some(auto_tag_rule("Better", hq, true, profile_two)),
    )
    .await;
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.body);
    let second_id = second.body["id"].as_i64().unwrap();
    let list = send(&app, "GET", "/api/v5/autotagging", None).await;
    spec.check("get", "/api/v5/autotagging", list.status, &list.body);
    assert_eq!(list.body.as_array().unwrap().len(), 2);

    // A series edit applies the rules: both match...
    let uri = format!("/api/v5/series/{}", show.series);
    let mut body = send(&app, "GET", &uri, None).await.body;
    body["seriesType"] = json!("anime");
    body["qualityProfileId"] = json!(2);
    let updated = send(&app, "PUT", &uri, Some(body.clone())).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    assert_eq!(updated.body["tags"], json!([anime, hq]));
    // ...then neither: the second rule takes its tag off, the first keeps
    // its own.
    body["seriesType"] = json!("standard");
    body["qualityProfileId"] = json!(1);
    body["tags"] = json!([anime, hq]);
    let updated = send(&app, "PUT", &uri, Some(body)).await;
    assert_eq!(updated.body["tags"], json!([anime]));

    // The tag's details name the rule, and it can't be deleted.
    let detail = send(&app, "GET", &format!("/api/v5/tag/detail/{hq}"), None).await;
    assert_eq!(detail.body["autoTagIds"], json!([second_id]));
    let refused = send(&app, "DELETE", &format!("/api/v5/tag/{hq}"), None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);

    let rule_uri = format!("/api/v5/autotagging/{second_id}");
    let mut rule = send(&app, "GET", &rule_uri, None).await;
    spec.check("get", "/api/v5/autotagging/{id}", rule.status, &rule.body);
    rule.body["name"] = json!("Profile two");
    let saved = send(&app, "PUT", &rule_uri, Some(rule.body)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v5/autotagging/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["name"], "Profile two");
    let deleted = send(&app, "DELETE", &rule_uri, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = send(&app, "GET", &rule_uri, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let freed = send(&app, "DELETE", &format!("/api/v5/tag/{hq}"), None).await;
    assert_eq!(freed.status, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn season_pass_sets_flags_and_monitoring(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let series = show.series;
    let flags = |all: &[(i64, i64, bool)]| {
        let mut on: Vec<(i64, i64)> = all
            .iter()
            .filter(|(_, _, monitored)| *monitored)
            .map(|(season, episode, _)| (*season, *episode))
            .collect();
        on.sort_unstable();
        on
    };
    let season_flags = |body: &Value| -> Vec<(i64, bool)> {
        body["seasons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["seasonNumber"].as_i64().unwrap(),
                    s["monitored"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    let before = flags(&episode_flags(&app, series).await);

    // Flags only: episodes keep theirs.
    let reply = send(
        &app,
        "POST",
        "/api/v5/seasonpass",
        Some(json!({"series": [{"id": series, "monitored": false,
                                "seasons": [{"seasonNumber": 2, "monitored": false}]}]})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
    spec.check("post", "/api/v5/seasonpass", reply.status, &reply.body);
    let body = send(&app, "GET", &format!("/api/v5/series/{series}"), None)
        .await
        .body;
    assert_eq!(body["monitored"], false);
    assert!(season_flags(&body).contains(&(2, false)), "{body}");
    assert_eq!(
        flags(&episode_flags(&app, series).await),
        before,
        "episodes untouched"
    );

    // A monitoring choice: only the episode with a file (S01E01).
    let reply = send(
        &app,
        "POST",
        "/api/v5/seasonpass",
        Some(json!({"series": [{"id": series, "monitored": true}],
                    "monitoringOptions": {"monitor": "existing"}})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
    assert_eq!(flags(&episode_flags(&app, series).await), [(1, 1)]);
    let body = send(&app, "GET", &format!("/api/v5/series/{series}"), None)
        .await
        .body;
    assert_eq!(body["monitored"], true);
    assert!(season_flags(&body).contains(&(1, true)) && season_flags(&body).contains(&(2, false)));

    // An unknown series changes nothing; a bad choice is refused.
    let reply = send(
        &app,
        "POST",
        "/api/v5/seasonpass",
        Some(json!({"series": [{"id": series}, {"id": 99999}],
                    "monitoringOptions": {"monitor": "none"}})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(
        flags(&episode_flags(&app, series).await),
        [(1, 1)],
        "rolled back"
    );
    let reply = send(
        &app,
        "POST",
        "/api/v5/seasonpass",
        Some(json!({"series": [{"id": series}], "monitoringOptions": {"monitor": "sometimes"}})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);

    // None unmonitors the series and every episode.
    let reply = send(
        &app,
        "POST",
        "/api/v5/seasonpass",
        Some(json!({"series": [{"id": series}], "monitoringOptions": {"monitor": "none"}})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(flags(&episode_flags(&app, series).await).is_empty());
    let body = send(&app, "GET", &format!("/api/v5/series/{series}"), None)
        .await
        .body;
    assert_eq!(body["monitored"], false);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn season_and_episode_monitoring(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let season_uri = format!("/api/v5/series/{}/season", show.series);

    let off = send(
        &app,
        "PUT",
        &season_uri,
        Some(json!({"SeasonNumber": 2, "monitored": false})),
    )
    .await;
    assert_eq!(off.status, StatusCode::OK, "{}", off.body);
    spec.check("put", "/api/v5/series/{id}/season", off.status, &off.body);
    assert_eq!(off.body, json!({"seasonNumber": 2, "monitored": false}));
    assert_eq!(
        episode_flags(&app, show.series).await,
        vec![
            (0, 1, true),
            (1, 1, true),
            (1, 2, true),
            (1, 3, true),
            (2, 1, false),
            (2, 2, false)
        ]
    );

    // One episode back on.
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}&seasonNumber=2", show.series),
        None,
    )
    .await;
    let two_one = episodes.body[0]["id"].as_i64().unwrap();
    let on = send(
        &app,
        "PUT",
        &format!("/api/v5/episode/{two_one}"),
        Some(json!({"monitored": true})),
    )
    .await;
    assert_eq!(on.status, StatusCode::OK);
    spec.check("put", "/api/v5/episode/{id}", on.status, &on.body);
    assert_eq!(on.body["monitored"], true);

    // The same season flag again changes nothing, so the episode stays on.
    send(
        &app,
        "PUT",
        &season_uri,
        Some(json!({"seasonNumber": 2, "monitored": false})),
    )
    .await;
    assert_eq!(episode_flags(&app, show.series).await[4], (2, 1, true));

    // Many at once.
    let ids = json!([episodes.body[0]["id"], episodes.body[1]["id"]]);
    let both = send(
        &app,
        "PUT",
        "/api/v5/episode/monitor",
        Some(json!({"episodeIds": ids, "monitored": true})),
    )
    .await;
    assert_eq!(both.status, StatusCode::OK);
    spec.check("put", "/api/v5/episode/monitor", both.status, &both.body);
    assert_eq!(both.body.as_array().map(Vec::len), Some(2));
    assert!(
        both.body
            .as_array()
            .unwrap()
            .iter()
            .all(|episode| episode["monitored"] == true)
    );
    let none = send(
        &app,
        "PUT",
        "/api/v5/episode/monitor",
        Some(json!({"episodeIds": [], "monitored": true})),
    )
    .await;
    assert_eq!(none.body, json!([]));

    let no_season = send(
        &app,
        "PUT",
        &season_uri,
        Some(json!({"seasonNumber": 9, "monitored": true})),
    )
    .await;
    assert_eq!(no_season.status, StatusCode::NOT_FOUND);
    spec.check(
        "put",
        "/api/v5/series/{id}/season",
        no_season.status,
        &no_season.body,
    );
    let no_episode = send(
        &app,
        "PUT",
        "/api/v5/episode/999999",
        Some(json!({"monitored": true})),
    )
    .await;
    assert_eq!(no_episode.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn parse_matches_releases_to_the_library(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let spec = &spec;
    let parse = |query: String| {
        let app = app.clone();
        async move {
            let reply = send(&app, "GET", &format!("/api/v5/parse?{query}"), None).await;
            assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
            spec.check("get", "/api/v5/parse", reply.status, &reply.body);
            reply.body
        }
    };
    let episode_ids = |body: &Value| -> Vec<i64> {
        body["episodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].as_i64().unwrap())
            .collect()
    };
    let numbers = |body: &Value| -> Vec<(i64, i64)> {
        body["episodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["seasonNumber"].as_i64().unwrap(),
                    e["episodeNumber"].as_i64().unwrap(),
                )
            })
            .collect()
    };

    // S01E03 is the same episode in the aired and DVD orders.
    let agreed = parse("title=Possible.Agents.S01E03.720p.HDTV.x264-GRP".to_owned()).await;
    assert_eq!(agreed["series"]["id"], show.series);
    assert_eq!(numbers(&agreed), vec![(1, 3)]);
    let info = &agreed["parsedEpisodeInfo"];
    assert_eq!(info["seriesTitle"], "Possible Agents");
    assert_eq!(info["releaseGroup"], "GRP");
    assert_eq!(info["quality"]["quality"]["name"], "HDTV-720p");
    assert_eq!(info["releaseType"], "singleEpisode");
    assert_eq!(agreed["customFormats"], json!([]));
    assert_eq!(agreed["customFormatScore"], 0);

    // S01E01 differs (aired: 1101, DVD: 1102); the display (aired) order wins.
    let differing = parse("title=Possible.Agents.S01E01.720p.HDTV.x264-GRP".to_owned()).await;
    assert_eq!(episode_ids(&differing), vec![i64::from(show.first)]);

    // Absolute 4 is S02E01 in both the aired order and the absolute group.
    let absolute =
        parse("title=%5BGrp%5D%20Possible%20Agents%20-%2004%20%5B1080p%5D".to_owned()).await;
    assert_eq!(numbers(&absolute), vec![(2, 1)]);
    assert_eq!(
        absolute["parsedEpisodeInfo"]["absoluteEpisodeNumbers"],
        json!([4])
    );

    // A season pack: the whole season, in order.
    let pack = parse("title=Possible.Agents.S01.1080p.BluRay.x264-GRP".to_owned()).await;
    assert_eq!(numbers(&pack), vec![(1, 1), (1, 2), (1, 3)]);
    assert_eq!(pack["parsedEpisodeInfo"]["releaseType"], "seasonPack");

    // A path wins over the title.
    let by_path = parse(
        "title=x&path=%2Ftv%2FPossible%20Agents%2FSeason%202%2FPossible.Agents.S02E02.mkv"
            .to_owned(),
    )
    .await;
    assert_eq!(numbers(&by_path), vec![(2, 2)]);

    // An unknown series: what was parsed, no series, no episodes.
    let unknown = parse("title=Unknown.Show.S01E01.720p.HDTV-GRP".to_owned()).await;
    assert!(unknown.get("series").is_none(), "{unknown}");
    assert_eq!(unknown["episodes"], json!([]));
    assert_eq!(unknown["parsedEpisodeInfo"]["seriesTitle"], "Unknown Show");

    // Nothing parsable, or no title: the title alone, as upstream.
    // (`!!!` would parse as a season title: upstream's ParseSeasonTitle
    // takes anything without brackets.)
    let nothing = parse("title=%5Bnothing%5D".to_owned()).await;
    assert_eq!(
        nothing,
        json!({"id": 0, "title": "[nothing]", "customFormatScore": 0})
    );
    let empty = parse(String::new()).await;
    assert_eq!(empty, json!({"id": 0, "customFormatScore": 0}));

    // Custom formats are matched and scored by the series' profile; a
    // release of no series lists its formats with a score of 0.
    let created = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Good groups", "^GRP$")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let good = created.body["id"].as_i64().unwrap();
    let mut profile = send(&app, "GET", "/api/v5/qualityprofile/1", None)
        .await
        .body;
    profile["formatItems"][0]["score"] = json!(25);
    let saved = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(profile)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let scored = parse("title=Possible.Agents.S01E03.720p.HDTV.x264-GRP".to_owned()).await;
    assert_eq!(
        scored["customFormats"],
        json!([{"id": good, "name": "Good groups"}])
    );
    assert_eq!(scored["customFormatScore"], 25);
    let other = parse("title=Possible.Agents.S01E03.720p.HDTV.x264-OTHER".to_owned()).await;
    assert_eq!(other["customFormats"], json!([]));
    assert_eq!(other["customFormatScore"], 0);
    let no_series = parse("title=Unknown.Show.S01E01.720p.HDTV-GRP".to_owned()).await;
    assert_eq!(
        no_series["customFormats"],
        json!([{"id": good, "name": "Good groups"}])
    );
    assert_eq!(no_series["customFormatScore"], 0);
}

/// A Transmission client resource for the fake, as the UI sends it.
fn transmission_client(port: u16, password: &str) -> Value {
    json!({
        "name": "Transmission",
        "implementation": "Transmission",
        "configContract": "TransmissionSettings",
        "enable": true,
        "priority": 1,
        "removeCompletedDownloads": true,
        "removeFailedDownloads": true,
        "tags": [],
        "fields": [
            {"name": "host", "value": "127.0.0.1"},
            {"name": "port", "value": port},
            {"name": "urlBase", "value": "/transmission/"},
            {"name": "username", "value": "admin"},
            {"name": "password", "value": password},
            {"name": "tvCategory", "value": "tv-sonarr"}
        ]
    })
}

fn field<'a>(resource: &'a Value, name: &str) -> &'a Value {
    &resource["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == name)
        .unwrap()["value"]
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn download_clients_are_validated_tested_and_masked(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let fake = transmission_support::FakeTransmission::start().await;
    fake.with(|fake| fake.credentials = Some(("admin".to_owned(), "pass".to_owned())));

    let schema = send(&app, "GET", "/api/v5/downloadclient/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/downloadclient/schema",
        schema.status,
        &schema.body,
    );
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Deluge",
            "Nzbget",
            "QBittorrent",
            "RTorrent",
            "Sabnzbd",
            "TorrentBlackhole",
            "Transmission",
            "UsenetBlackhole"
        ]
    );
    assert_eq!(schema.body[7]["protocol"], "usenet");
    assert_eq!(field(&schema.body[0], "port"), &json!(8112));
    assert_eq!(schema.body[2]["implementationName"], "qBittorrent");
    assert_eq!(field(&schema.body[2], "port"), &json!(8080));
    assert_eq!(schema.body[3]["implementationName"], "rTorrent");
    assert_eq!(schema.body[1]["protocol"], "usenet");
    assert_eq!(schema.body[4]["protocol"], "usenet");
    let template = &schema.body[6];
    assert_eq!(template["implementation"], "Transmission");
    assert_eq!(template["protocol"], "torrent");
    assert_eq!(field(template, "port"), &json!(9091), "{template}");
    assert_eq!(field(template, "tvCategory"), &json!("tv-sonarr"));
    assert_eq!(template["fields"][5]["privacy"], "password");

    // The controller's rules come first.
    let mut invalid = transmission_client(fake.port, "pass");
    invalid["name"] = json!("");
    invalid["priority"] = json!(0);
    let reply = send(&app, "POST", "/api/v5/downloadclient", Some(invalid)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    let names: Vec<&str> = reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Name", "Priority"], "{}", reply.body);
    assert_eq!(
        reply.body[1]["errorMessage"],
        "'Priority' must be between 1 and 50. You entered 0."
    );

    // Then the settings validator, then the client's test.
    let mut bad_host = transmission_client(fake.port, "pass");
    bad_host["fields"][0]["value"] = json!("http://box");
    let reply = send(&app, "POST", "/api/v5/downloadclient", Some(bad_host)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(
        reply.body[0]["errorMessage"],
        "must be valid Host without http://"
    );
    let reply = send(
        &app,
        "POST",
        "/api/v5/downloadclient",
        Some(transmission_client(fake.port, "wrong")),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    first_validation_failure(spec, &reply.body);
    assert_eq!(reply.body[0]["propertyName"], "Username");
    assert_eq!(reply.body[0]["errorMessage"], "Authentication Failure");

    let created = send(
        &app,
        "POST",
        "/api/v5/downloadclient",
        Some(transmission_client(fake.port, "pass")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v5/downloadclient",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v5/downloadclient/{id}").as_str())
    );
    assert_eq!(
        field(&created.body, "password"),
        &json!("********"),
        "secrets go out masked"
    );
    assert_eq!(field(&created.body, "username"), &json!("admin"));

    let duplicate = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(fake.port, "pass")),
    )
    .await;
    assert_eq!(duplicate.status, StatusCode::BAD_REQUEST);
    assert_eq!(duplicate.body[0]["errorMessage"], "Should be unique");

    // The mask sent back keeps the stored password: the test passes.
    let mut edited = created.body.clone();
    edited["priority"] = json!(3);
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v5/downloadclient/{id}"),
        Some(edited.clone()),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/downloadclient/{id}",
        updated.status,
        &updated.body,
    );
    assert_eq!(updated.body["priority"], 3);
    let stored = sqlx::query_scalar!(
        "SELECT settings->>'password' FROM download_clients WHERE id = $1",
        id as i32
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored.as_deref(), Some("pass"), "stored secret kept");
    let tested = send(&app, "POST", "/api/v5/downloadclient/test", Some(edited)).await;
    assert_eq!(tested.status, StatusCode::NO_CONTENT, "{}", tested.body);

    let all = send(&app, "POST", "/api/v5/downloadclient/testall", None).await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.body);
    spec.check(
        "post",
        "/api/v5/downloadclient/testall",
        all.status,
        &all.body,
    );
    assert_eq!(
        all.body,
        json!([{"id": id, "isValid": true, "validationFailures": []}])
    );

    let listed = send(&app, "GET", "/api/v5/downloadclient", None).await;
    spec.check("get", "/api/v5/downloadclient", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 1);

    let bulk = send(
        &app,
        "PUT",
        "/api/v5/downloadclient/bulk",
        Some(json!({"ids": [id], "enable": false, "priority": 7})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check(
        "put",
        "/api/v5/downloadclient/bulk",
        bulk.status,
        &bulk.body,
    );
    assert_eq!(bulk.body[0]["enable"], false);
    assert_eq!(bulk.body[0]["priority"], 7);

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/downloadclient/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = send(&app, "GET", &format!("/api/v5/downloadclient/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

fn torrent(hash: &str, name: &str, label: &str, left: i64) -> Value {
    json!({
        "hashString": hash,
        "name": name,
        "downloadDir": "/downloads",
        "totalSize": 1000,
        "leftUntilDone": left,
        "isFinished": left == 0,
        "status": if left == 0 { 6 } else { 4 },
        "labels": [label],
        "eta": if left == 0 { -1 } else { 600 },
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_queue_shows_what_the_client_holds(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let fake = transmission_support::FakeTransmission::start().await;
    fake.with(|fake| {
        fake.torrents = vec![
            torrent(
                "aaa",
                "Possible.Agents.S01E03.720p.HDTV.x264-GRP",
                "tv-sonarr",
                0,
            ),
            torrent(
                "bbb",
                "Unknown.Show.S01E01.1080p.WEB-DL-GRP",
                "tv-sonarr",
                400,
            ),
            torrent("ccc", "Some.Movie.2020.1080p", "movies", 0),
        ];
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(fake.port, "")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let client = created.body["id"].as_i64().unwrap() as i32;

    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let queue = send(
        &app,
        "GET",
        "/api/v5/queue?includeSubresources=series",
        None,
    )
    .await;
    assert_eq!(queue.status, StatusCode::OK, "{}", queue.body);
    spec.check("get", "/api/v5/queue", queue.status, &queue.body);
    assert_eq!(
        queue.body["totalRecords"], 2,
        "the movie isn't ours: {}",
        queue.body
    );
    let records = queue.body["records"].as_array().unwrap();
    // By time left: the downloading item (10 minutes) before the finished one.
    assert_eq!(records[0]["downloadId"], "BBB");
    assert_eq!(records[0]["timeLeft"], "00:10:00");
    assert_eq!(records[0]["status"], "downloading");
    assert!(records[0].get("seriesId").is_none(), "{}", records[0]);
    let done = &records[1];
    assert_eq!(done["downloadId"], "AAA");
    assert_eq!(done["seriesId"], show.series);
    assert_eq!(done["series"]["id"], show.series, "series embedded");
    assert_eq!(done["episodeIds"].as_array().unwrap().len(), 1);
    assert_eq!(
        done["seasons"],
        json!([{"seasonNumber": 1, "episodeCount": 1, "episodesWithFilesCount": 0}])
    );
    assert_eq!(done["status"], "completed");
    // Finished, but its files aren't on this machine: the import is
    // blocked with the reason (D28).
    assert_eq!(done["trackedDownloadState"], "importBlocked");
    assert_eq!(done["trackedDownloadStatus"], "warning");
    assert!(
        done["statusMessages"][0]["messages"][0]
            .as_str()
            .unwrap()
            .starts_with("Import failed, path does not exist"),
        "{done}"
    );
    assert_eq!(done["quality"]["quality"]["name"], "HDTV-720p");
    assert_eq!(done["downloadClient"], "Transmission");
    assert_eq!(
        done["outputPath"],
        "/downloads/Possible.Agents.S01E03.720p.HDTV.x264-GRP"
    );

    let known_only = send(
        &app,
        "GET",
        "/api/v5/queue?includeUnknownSeriesItems=false",
        None,
    )
    .await;
    assert_eq!(known_only.body["totalRecords"], 1);
    let page_two = send(
        &app,
        "GET",
        "/api/v5/queue?page=2&pageSize=1&sortKey=title&sortDirection=descending",
        None,
    )
    .await;
    assert_eq!(
        page_two.body["records"][0]["downloadId"], "AAA",
        "{}",
        page_two.body
    );
    assert_eq!(page_two.body["sortKey"], "title");
    // The largest page size neither overflows nor loses records (D179).
    let all = send(
        &app,
        "GET",
        "/api/v5/queue?page=3&pageSize=2147483647&includeUnknownSeriesItems=true",
        None,
    )
    .await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.body);
    assert_eq!(all.body["page"], 1, "{}", all.body);
    assert_eq!(all.body["records"].as_array().map(Vec::len), Some(2));

    let status = send(&app, "GET", "/api/v5/queue/status", None).await;
    spec.check("get", "/api/v5/queue/status", status.status, &status.body);
    assert_eq!(status.body["totalCount"], 2);
    assert_eq!(status.body["count"], 1);
    assert_eq!(status.body["unknownCount"], 1);

    let details = send(
        &app,
        "GET",
        &format!(
            "/api/v5/queue/details?seriesId={}&includeSubresources=episodes",
            show.series
        ),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/queue/details",
        details.status,
        &details.body,
    );
    assert_eq!(details.body.as_array().unwrap().len(), 1);
    assert_eq!(details.body[0]["episodes"][0]["seasonNumber"], 1);

    // Removal needs both methods; blocklisting needs a grab to fail.
    let id = done["id"].as_i64().unwrap();
    let missing = send(&app, "DELETE", &format!("/api/v5/queue/{id}"), None).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    let blocklist = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=removeFromClient&blocklistMethod=blocklistOnly"),
        None,
    )
    .await;
    assert_eq!(blocklist.status, StatusCode::BAD_REQUEST);
    let removed = send(
        &app,
        "DELETE",
        &format!(
            "/api/v5/queue/{id}?removalMethod=removeFromClient&blocklistMethod=doNotBlocklist"
        ),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(
        fake.calls("torrent-remove"),
        vec![json!({"ids": ["aaa"], "delete-local-data": true})]
    );
    let unknown_id = records[0]["id"].as_i64().unwrap();
    let ignored = send(
        &app,
        "DELETE",
        "/api/v5/queue/bulk?removalMethod=ignore&blocklistMethod=doNotBlocklist",
        Some(json!({"ids": [unknown_id]})),
    )
    .await;
    assert_eq!(ignored.status, StatusCode::NO_CONTENT, "{}", ignored.body);
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
    let not_found = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=ignore&blocklistMethod=doNotBlocklist"),
        None,
    )
    .await;
    assert_eq!(not_found.status, StatusCode::NOT_FOUND);

    // The client still lists both: the removed one comes back (the fake
    // didn't drop it), the ignored one stays out.
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let ids: Vec<&str> = queue.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["downloadId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["AAA"], "{}", queue.body);

    // A client that can't be reached keeps its rows and records why.
    sqlx::query!(
        "UPDATE download_clients SET settings = jsonb_set(settings, '{port}', '1') WHERE id = $1",
        client
    )
    .execute(&pool)
    .await
    .unwrap();
    let message = denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    assert_eq!(message.as_deref(), Some("Unable to reach: Transmission"));
    let error = sqlx::query_scalar!(
        "SELECT poll_error FROM download_clients WHERE id = $1",
        client
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        error.is_some_and(|error| error.contains("Unable to connect")),
        "poll error recorded"
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 1, "rows kept: {}", queue.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_ignored_queue_item_is_recorded_in_history(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let fake = transmission_support::FakeTransmission::start().await;
    fake.with(|fake| {
        fake.torrents = vec![torrent(
            "aaa",
            "Possible.Agents.S01E03.720p.HDTV.x264-GRP",
            "tv-sonarr",
            0,
        )];
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(fake.port, "")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    assert_eq!(item["seriesId"], show.series, "{}", queue.body);
    let id = item["id"].as_i64().unwrap();

    let ignored = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=ignore&blocklistMethod=doNotBlocklist"),
        None,
    )
    .await;
    assert_eq!(ignored.status, StatusCode::NO_CONTENT, "{}", ignored.body);
    assert!(
        fake.calls("torrent-remove").is_empty(),
        "an ignored download stays in the client"
    );
    // Sonarr's `HistoryService.Handle(DownloadIgnoredEvent)`.
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=downloadIgnored",
            show.series
        ),
        None,
    )
    .await;
    let rows = history.body.as_array().unwrap();
    assert_eq!(rows.len(), 1, "one episode, one row: {}", history.body);
    assert_eq!(
        rows[0]["sourceTitle"], "Possible.Agents.S01E03.720p.HDTV.x264-GRP",
        "{}",
        rows[0]
    );
    assert_eq!(rows[0]["downloadId"], "AAA", "{}", rows[0]);
    assert_eq!(
        rows[0]["data"]["message"], "Manually ignored",
        "{}",
        rows[0]
    );
    assert_eq!(
        rows[0]["quality"]["quality"]["name"], "HDTV-720p",
        "{}",
        rows[0]
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
}

const TORZNAB_FEED: &str = r#"<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel>
<item><title>Possible.Agents.S01E03.720p.HDTV.x264-GRP</title><guid>abc</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/a.torrent" length="1000" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="5"/></item>
</channel></rss>"#;

/// A Torznab indexer resource for the fake, as the UI sends it.
fn torznab_indexer(base_url: &str) -> Value {
    json!({
        "name": "Jackett tracker",
        "implementation": "Torznab",
        "configContract": "TorznabSettings",
        "enableRss": true,
        "enableAutomaticSearch": true,
        "enableInteractiveSearch": true,
        "priority": 25,
        "tags": [],
        "fields": [
            {"name": "baseUrl", "value": base_url},
            {"name": "apiPath", "value": "/api"},
            {"name": "apiKey", "value": "jackett-key"},
            {"name": "categories", "value": [5000, 5040]}
        ]
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn indexers_are_validated_tested_and_masked(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let fake = indexer_support::FakeIndexer::start().await;
    fake.with(|state| state.feed = TORZNAB_FEED.to_owned());

    let schema = send(&app, "GET", "/api/v5/indexer/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK);
    spec.check("get", "/api/v5/indexer/schema", schema.status, &schema.body);
    let templates = schema.body.as_array().unwrap();
    let names: Vec<&str> = templates
        .iter()
        .map(|t| t["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Newznab", "Torznab"]);
    assert_eq!(
        templates[0]["presets"].as_array().unwrap().len(),
        9,
        "Newznab presets"
    );
    assert_eq!(templates[1]["protocol"], "torrent");
    assert_eq!(templates[1]["priority"], 25);
    let categories = templates[1]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "categories")
        .unwrap();
    assert_eq!(
        categories["selectOptionsProviderAction"],
        "newznabCategories"
    );
    assert_eq!(categories["value"], json!([5030, 5040]));

    let mut no_categories = torznab_indexer(&fake.base_url());
    no_categories["fields"][3]["value"] = json!([]);
    let reply = send(&app, "POST", "/api/v5/indexer", Some(no_categories)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    first_validation_failure(spec, &reply.body);
    assert_eq!(
        reply.body[0]["errorMessage"],
        "Either 'Categories' or 'Anime Categories' must be provided"
    );

    let mut missing_client = torznab_indexer(&fake.base_url());
    missing_client["downloadClientId"] = json!(42);
    let reply = send(&app, "POST", "/api/v5/indexer", Some(missing_client)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(
        reply.body[0]["errorMessage"],
        "Download Client does not exist"
    );

    // Seed goals at zero only warn, which blocks unless warnings are skipped.
    let mut zero_ratio = torznab_indexer(&fake.base_url());
    zero_ratio["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "seedCriteria.seedRatio", "value": 0}));
    let reply = send(&app, "POST", "/api/v5/indexer", Some(zero_ratio.clone())).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(reply.body[0]["severity"], "warning");
    let created = send(
        &app,
        "POST",
        "/api/v5/indexer?skipValidation=warnings",
        Some(zero_ratio),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v5/indexer", created.status, &created.body);
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        field(&created.body, "apiKey"),
        &json!("********"),
        "API keys go out masked"
    );
    assert_eq!(created.body["supportsSearch"], true);
    assert_eq!(created.body["downloadClientId"], 0);
    assert!(
        fake.requests()
            .iter()
            .any(|query| query.contains("t=caps") && query.contains("apikey=jackett-key")),
        "tested against the indexer: {:?}",
        fake.requests()
    );

    let fetched = send(&app, "GET", &format!("/api/v5/indexer/{id}"), None).await;
    spec.check("get", "/api/v5/indexer/{id}", fetched.status, &fetched.body);
    let tested = send(
        &app,
        "POST",
        "/api/v5/indexer/test",
        Some(fetched.body.clone()),
    )
    .await;
    assert_eq!(
        tested.status,
        StatusCode::BAD_REQUEST,
        "the zero ratio still warns: {}",
        tested.body
    );
    let tested = send(
        &app,
        "POST",
        "/api/v5/indexer/test?skipValidation=warnings",
        Some(fetched.body.clone()),
    )
    .await;
    assert_eq!(
        tested.status,
        StatusCode::NO_CONTENT,
        "masked key kept: {}",
        tested.body
    );

    let action = send(
        &app,
        "POST",
        "/api/v5/indexer/action/newznabCategories",
        Some(fetched.body.clone()),
    )
    .await;
    assert_eq!(action.status, StatusCode::OK, "{}", action.body);
    let values: Vec<i64> = action.body["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["value"].as_i64().unwrap())
        .collect();
    assert_eq!(values, [5000, 5040, 5070], "the fake's categories");

    let bulk = send(
        &app,
        "PUT",
        "/api/v5/indexer/bulk",
        Some(json!({"ids": [id], "enableRss": false, "priority": 10})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v5/indexer/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body[0]["enableRss"], false);
    assert_eq!(bulk.body[0]["priority"], 10);

    let deleted = send(
        &app,
        "DELETE",
        "/api/v5/indexer/bulk",
        Some(json!({"ids": [id]})),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let listed = send(&app, "GET", "/api/v5/indexer", None).await;
    assert_eq!(listed.body, json!([]));
}

/// A 1 GiB release: within every default size for a 22-minute episode.
fn torznab_item(guid: &str, title: &str, seeders: i32) -> String {
    torznab_sized(guid, title, seeders, 1 << 30)
}

fn torznab_sized(guid: &str, title: &str, seeders: i32, size: i64) -> String {
    format!(
        r#"<item><title>{title}</title><guid>{guid}</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/{guid}.torrent" length="{size}" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="{seeders}"/><torznab:attr name="peers" value="{}"/></item>"#,
        seeders + 2
    )
}

fn torznab_feed(items: &[String]) -> String {
    format!(
        r#"<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel>{}</channel></rss>"#,
        items.join("")
    )
}

/// The id of the episode numbered `(season, episode)` in the display ordering.
async fn episode_id(app: &Router, series: i32, season: i64, number: i64) -> i64 {
    let reply = send(
        app,
        "GET",
        &format!("/api/v5/episode?seriesId={series}"),
        None,
    )
    .await;
    reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["seasonNumber"] == season && e["episodeNumber"] == number)
        .unwrap()["id"]
        .as_i64()
        .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn interactive_search_matches_and_judges_releases(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let fake = indexer_support::FakeIndexer::start().await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            torznab_item("wanted", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 50),
            torznab_item("other", "Possible.Agents.S01E02.1080p.WEB-DL-GRP", 50),
            torznab_item("stranger", "Unknown.Show.S01E03.720p.HDTV-GRP", 50),
            torznab_item("lonely", "Possible.Agents.S01E03.1080p.WEB-DL-LONE", 0),
            torznab_item("noise", "[nothing]", 5),
            torznab_item("uhd", "Possible.Agents.S01E03.2160p.WEB-DL-GRP", 50),
            torznab_sized(
                "tiny",
                "Possible.Agents.S01E03.720p.HDTV.x264-TINY",
                50,
                1000,
            ),
        ]);
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/indexer?skipTesting=true",
        Some(torznab_indexer(&fake.base_url())),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let indexer = created.body["id"].as_i64().unwrap();

    let missing = send(&app, "GET", "/api/v5/release?seriesId=1", None).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);

    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    spec.check("get", "/api/v5/release", reply.status, &reply.body);
    let releases = reply.body.as_array().unwrap();
    assert_eq!(releases.len(), 7, "{}", reply.body);
    let by_guid = |guid: &str| {
        releases
            .iter()
            .find(|r| r["release"]["guid"] == guid)
            .unwrap()
    };
    let reasons = |guid: &str| -> Vec<String> {
        by_guid(guid)["decision"]["rejections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["reason"].as_str().unwrap().to_owned())
            .collect()
    };

    // Upstream's order: the series' releases by the profile's quality order
    // (an earlier episode first among equals), then what matched no series.
    let order: Vec<&str> = releases
        .iter()
        .map(|r| r["release"]["guid"].as_str().unwrap())
        .collect();
    assert_eq!(
        order,
        [
            "uhd", "other", "lonely", "wanted", "tiny", "stranger", "noise"
        ]
    );
    let wanted = by_guid("wanted");
    assert_eq!(wanted["decision"]["approved"], true);
    assert_eq!(wanted["mappedSeriesId"], show.series);
    assert_eq!(wanted["mappedEpisodeNumbers"], json!([3]));
    assert_eq!(wanted["mappedSeasonNumber"], 1);
    assert_eq!(wanted["episodeRequested"], true);
    assert_eq!(wanted["release"]["indexerId"], indexer);
    assert_eq!(wanted["release"]["indexer"], "Jackett tracker");
    assert_eq!(wanted["release"]["seeders"], 50);
    assert_eq!(wanted["release"]["leechers"], 2);
    assert_eq!(
        wanted["parsedInfo"]["quality"]["quality"]["name"],
        "HDTV-720p"
    );
    assert_eq!(wanted["releaseWeight"], 3);
    assert_eq!(
        wanted["qualityWeight"], 601,
        "HDTV-720p is the profile's 7th entry"
    );

    // The "Any" profile wants neither 2160p nor a 1000-byte episode.
    assert_eq!(reasons("uhd"), ["qualityNotWanted"]);
    assert_eq!(
        by_guid("tiny")["decision"]["rejections"][0]["message"],
        "1000.0 B is smaller than minimum allowed 66.0 MB (for 22min)"
    );

    // Sonarr's `EpisodeRequestedSpecification` and
    // `SingleEpisodeSearchMatchSpecification` both turn it down.
    assert_eq!(
        reasons("other"),
        ["wrongEpisode", "wrongEpisode"],
        "S01E02 in the search for S01E03"
    );
    assert_eq!(
        by_guid("other")["downloadAllowed"],
        true,
        "mapped, just not asked for"
    );
    assert_eq!(reasons("stranger"), ["unknownSeries"]);
    assert_eq!(reasons("lonely"), ["minimumSeeders"]);
    assert_eq!(
        by_guid("lonely")["decision"]["rejections"][0]["message"],
        "Not enough seeders: 0. Minimum seeders: 1"
    );
    assert_eq!(reasons("noise"), ["unableToParse"]);
    assert!(by_guid("noise").get("parsedInfo").is_none());

    // The indexer was asked by the series' TMDB id and the episode's numbers.
    let searches: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|q| q.contains("t=tvsearch"))
        .collect();
    assert!(
        searches[0].contains(&format!("tmdbid={SHOW}")) && searches[0].contains("season=1&ep=3"),
        "{searches:?}"
    );

    // A season search asks for the season; releases from it are requested.
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?seriesId={}&seasonNumber=1", show.series),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let releases = reply.body.as_array().unwrap();
    let other = releases
        .iter()
        .find(|r| r["release"]["guid"] == "other")
        .unwrap();
    assert_eq!(
        other["decision"]["approved"], true,
        "S01E02 is in season 1: {other}"
    );
    let last = fake
        .requests()
        .into_iter()
        .rfind(|q| q.contains("t=tvsearch"))
        .unwrap();
    assert!(last.contains("season=1") && !last.contains("ep="), "{last}");

    // A file on disk meets the profile's cutoff (upgrades off: the first
    // allowed quality, SDTV).
    let mut connection = pool.acquire().await.unwrap();
    let file = denkeeper_db::library::NewEpisodeFile {
        series_id: show.series,
        relative_path: "Season 01/E03.mkv".to_owned(),
        size: 1 << 30,
        scene_name: None,
        release_group: None,
        quality: json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}),
    };
    denkeeper_db::library::insert_episode_file(
        &mut connection,
        &file,
        &[denkeeper_db::library::Coverage {
            episode_id: i32::try_from(episode).unwrap(),
            part: 0,
        }],
    )
    .await
    .unwrap();
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    let releases = reply.body.as_array().unwrap();
    let wanted = releases
        .iter()
        .find(|r| r["release"]["guid"] == "wanted")
        .unwrap();
    assert_eq!(
        wanted["decision"]["rejections"][0]["message"], "Existing file meets cutoff: SDTV",
        "{wanted}"
    );
    let other = releases
        .iter()
        .find(|r| r["release"]["guid"] == "lonely")
        .unwrap();
    let reasons: Vec<&str> = other["decision"]["rejections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["reason"].as_str().unwrap())
        .collect();
    assert_eq!(
        reasons,
        ["qualityUpgradesDisabled", "diskCutoffMet", "minimumSeeders"]
    );
}

const TORRENT: &[u8] =
    b"d8:announce5:dummy4:infod6:lengthi1e4:name5:a.mkv12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn grabbing_sends_to_the_client_and_records_the_grab(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let transmission = transmission_support::FakeTransmission::start().await;
    let fake = indexer_support::FakeIndexer::start().await;
    let magnet = "magnet:?xt=urn:btih:9fb267cff5ae5603f07a347676ec3bf3e35f75e1&dn=x";
    let file_item = format!(
        r#"<item><title>Possible.Agents.S01E03.720p.HDTV.x264-GRP</title><guid>file</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{}/download/a.torrent" length="1000" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="9"/></item>"#,
        fake.base_url()
    );
    let magnet_item = format!(
        r#"<item><title>Possible Agents Double Pack 1080p</title><guid>magnet</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{magnet_xml}" length="1000" type="application/x-bittorrent;x-scheme-handler/magnet"/>
<torznab:attr name="magneturl" value="{magnet_xml}"/><torznab:attr name="seeders" value="9"/></item>"#,
        magnet_xml = magnet.replace('&', "&amp;")
    );
    fake.with(|state| {
        state.feed = torznab_feed(&[file_item, magnet_item]);
        state.files = vec![("a.torrent".to_owned(), TORRENT.to_vec())];
    });
    let client = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(transmission.port, "")),
    )
    .await;
    assert_eq!(client.status, StatusCode::CREATED, "{}", client.body);
    let indexer = send(
        &app,
        "POST",
        "/api/v5/indexer?skipTesting=true",
        Some(torznab_indexer(&fake.base_url())),
    )
    .await;
    assert_eq!(indexer.status, StatusCode::CREATED, "{}", indexer.body);
    let indexer = indexer.body["id"].as_i64().unwrap();

    // Grabbing needs a search first; the request itself is validated.
    let invalid = send(
        &app,
        "POST",
        "/api/v5/release",
        Some(json!({"guid": "", "indexerId": 0})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let names: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Guid", "IndexerId"]);
    let unknown = send(
        &app,
        "POST",
        "/api/v5/release",
        Some(json!({"guid": "file", "indexerId": indexer})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(
        unknown.body["message"],
        "Couldn't find requested release in cache, try searching again"
    );

    let episode = episode_id(&app, show.series, 1, 3).await;
    let search = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);

    // The torrent file: fetched from the indexer, sent to Transmission.
    let body = json!({"guid": "file", "indexerId": indexer, "searchInfo": {"episodeId": episode}});
    let grabbed = send(&app, "POST", "/api/v5/release", Some(body.clone())).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    spec.check("post", "/api/v5/release", grabbed.status, &grabbed.body);
    assert_eq!(grabbed.body, body, "the request echoed");
    let added = transmission.calls("torrent-add");
    assert_eq!(added.len(), 1, "{added:?}");
    assert!(
        added[0]["metainfo"]
            .as_str()
            .is_some_and(|data| !data.is_empty()),
        "{added:?}"
    );
    assert_eq!(added[0]["labels"], json!(["tv-sonarr"]));
    let hash = denkeeper_download::info_hash_from_torrent(TORRENT).unwrap();

    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    spec.check("get", "/api/v5/queue", queue.status, &queue.body);
    let item = &queue.body["records"][0];
    assert_eq!(item["downloadId"], hash.as_str(), "{}", queue.body);
    assert_eq!(item["indexer"], "Jackett tracker");
    assert!(item.get("added").is_some(), "grab time recorded: {item}");
    assert_eq!(item["seriesId"], show.series);
    assert_eq!(item["episodeIds"], json!([episode]));

    let history = send(
        &app,
        "GET",
        "/api/v5/history?includeSubresources=episode",
        None,
    )
    .await;
    assert_eq!(history.status, StatusCode::OK, "{}", history.body);
    spec.check("get", "/api/v5/history", history.status, &history.body);
    assert_eq!(history.body["totalRecords"], 1);
    let row = &history.body["records"][0];
    assert_eq!(row["eventType"], "grabbed");
    assert_eq!(row["downloadId"], hash.as_str());
    assert_eq!(row["data"]["guid"], "file");
    assert_eq!(row["data"]["indexer"], "Jackett tracker");
    assert_eq!(row["data"]["downloadClientName"], "Transmission");
    assert_eq!(row["episode"]["id"], episode);
    assert_eq!(row["quality"]["quality"]["name"], "HDTV-720p");

    // The magnet, declared by the user to hold S01E01 and S01E02 (D14), at
    // the quality and languages they say (upstream's override).
    let first = episode_id(&app, show.series, 1, 1).await;
    let second = episode_id(&app, show.series, 1, 2).await;
    let body = json!({"guid": "magnet", "indexerId": indexer,
                      "override": {"seriesId": show.series, "episodeIds": [first, second],
                                   "quality": {"quality": {"id": 9},
                                               "revision": {"version": 2, "real": 0}},
                                   "languages": [{"id": 2}]}});
    let grabbed = send(&app, "POST", "/api/v5/release", Some(body)).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    let added = transmission.calls("torrent-add");
    assert_eq!(added[1]["filename"], magnet, "{added:?}");
    let series_history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=grabbed",
            show.series
        ),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/history/series",
        series_history.status,
        &series_history.body,
    );
    let declared: Vec<&Value> = series_history
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["data"]["guid"] == "magnet")
        .collect();
    assert_eq!(declared.len(), 2, "a row per declared episode");
    assert!(declared.iter().all(|row| row["data"]["declared"] == "true"));
    for row in &declared {
        assert_eq!(
            row["quality"]["quality"]["name"], "HDTV-1080p",
            "the override's quality: {row}"
        );
        assert_eq!(
            row["quality"]["revision"]["version"], 2,
            "the override's revision: {row}"
        );
        assert_eq!(
            row["languages"],
            json!([{"id": 2, "name": "French"}]),
            "the override's languages: {row}"
        );
    }
    let episode_history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/episode?episodeId={second}&eventType=grabbed&includeSubresources=series"
        ),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/history/episode",
        episode_history.status,
        &episode_history.body,
    );
    let rows = episode_history.body.as_array().unwrap();
    assert_eq!(rows.len(), 1, "{}", episode_history.body);
    assert_eq!(rows[0]["episodeId"], second);
    assert_eq!(rows[0]["data"]["guid"], "magnet");
    assert_eq!(rows[0]["series"]["id"], show.series);
    let no_episode = send(
        &app,
        "GET",
        "/api/v5/history/episode?episodeId=999999",
        None,
    )
    .await;
    assert_eq!(no_episode.status, StatusCode::NOT_FOUND);
    let since = send(
        &app,
        "GET",
        "/api/v5/history/since?date=2000-01-01T00:00:00Z",
        None,
    )
    .await;
    spec.check("get", "/api/v5/history/since", since.status, &since.body);
    assert_eq!(since.body.as_array().unwrap().len(), 3);

    // The client lists the magnet under another name; the grab's declared
    // episodes stay.
    transmission.with(|fake| {
        fake.torrents = vec![json!({
            "hashString": "9fb267cff5ae5603f07a347676ec3bf3e35f75e1",
            "name": "Some.Other.Name",
            "downloadDir": "/downloads",
            "totalSize": 1000,
            "leftUntilDone": 500,
            "status": 4,
            "labels": ["tv-sonarr"],
            "eta": 60,
        })];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let magnet_item = queue.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["downloadId"] == "9FB267CFF5AE5603F07A347676EC3BF3E35F75E1")
        .unwrap()
        .clone();
    assert_eq!(
        magnet_item["episodeIds"],
        json!([first, second]),
        "{magnet_item}"
    );
    assert_eq!(magnet_item["title"], "Some.Other.Name");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn quality_definitions_list_and_retitle(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let listed = send(&app, "GET", "/api/v5/qualitydefinition", None).await;
    assert_eq!(listed.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/qualitydefinition",
        listed.status,
        &listed.body,
    );
    let all = listed.body.as_array().unwrap();
    assert_eq!(all.len(), 22, "every quality");
    assert_eq!(all[2]["quality"]["name"], "WEBRip-480p", "weight order");
    assert_eq!(all[2]["weight"], 3);
    assert_eq!(all[2]["quality"]["source"], "webRip");

    let mut one = all[1].clone();
    one["title"] = json!("Standard TV");
    one["weight"] = json!(99);
    let id = one["id"].as_i64().unwrap();
    let path = format!("/api/v5/qualitydefinition/{id}");
    let updated = send(&app, "PUT", &path, Some(one.clone())).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED);
    spec.check(
        "put",
        "/api/v5/qualitydefinition/{id}",
        updated.status,
        &updated.body,
    );
    assert_eq!(updated.body["title"], "Standard TV");
    assert_eq!(updated.body["weight"], 2, "weights are upstream's");

    one["title"] = json!(" ");
    let blank = send(&app, "PUT", &path, Some(one)).await;
    assert_eq!(blank.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &blank.body)["propertyName"],
        "Title"
    );

    let many = json!([{"id": 1, "title": "Mystery"}, {"id": 999, "title": "Nope"}]);
    let refused = send(&app, "PUT", "/api/v5/qualitydefinition", Some(many)).await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND, "unknown id");
    let many = json!([{"id": 1, "title": "Mystery"}]);
    let renamed = send(&app, "PUT", "/api/v5/qualitydefinition", Some(many)).await;
    assert_eq!(renamed.status, StatusCode::OK);
    spec.check(
        "put",
        "/api/v5/qualitydefinition",
        renamed.status,
        &renamed.body,
    );
    assert_eq!(renamed.body[0]["title"], "Mystery");
    assert_eq!(renamed.body[1]["title"], "Standard TV", "kept from before");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn quality_profiles_are_validated_and_kept_while_used(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let listed = send(&app, "GET", "/api/v5/qualityprofile", None).await;
    assert_eq!(listed.status, StatusCode::OK);
    spec.check("get", "/api/v5/qualityprofile", listed.status, &listed.body);
    let names: Vec<&str> = listed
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

    let schema = send(&app, "GET", "/api/v5/qualityprofile/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/qualityprofile/schema",
        schema.status,
        &schema.body,
    );
    assert_eq!(schema.body["cutoff"], 0, "Unknown");
    assert_eq!(schema.body["items"][2]["name"], "WEB 480p");
    assert_eq!(schema.body["items"][2]["id"], 1000);

    // The schema as it comes allows nothing, so its cutoff isn't allowed.
    let mut profile = schema.body.clone();
    profile["name"] = json!("Mine");
    let refused = send(
        &app,
        "POST",
        "/api/v5/qualityprofile",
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
            "Cutoff must be an allowed quality or group",
            "Must contain at least one allowed quality"
        ]
    );
    first_validation_failure(spec, &refused.body);

    // Allow the WEB 720p group and make it the cutoff.
    let web = profile["items"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|item| item["name"] == "WEB 720p")
        .unwrap();
    web["allowed"] = json!(true);
    profile["cutoff"] = json!(web["id"].clone());
    profile["upgradeAllowed"] = json!(true);
    let created = send(
        &app,
        "POST",
        "/api/v5/qualityprofile",
        Some(profile.clone()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v5/qualityprofile",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(id, 7, "after the six defaults");
    assert_eq!(
        created.location.as_deref(),
        Some("/api/v5/qualityprofile/7")
    );
    assert_eq!(created.body["cutoff"], 1001);

    let mut changed = created.body.clone();
    changed["items"][1]["maxSize"] = json!(1001);
    let path = format!("/api/v5/qualityprofile/{id}");
    let too_big = send(&app, "PUT", &path, Some(changed.clone())).await;
    assert_eq!(too_big.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &too_big.body)["propertyName"],
        "Items[1].MaxSize"
    );

    changed["items"][1]["maxSize"] = json!(150.5);
    changed["name"] = json!("Mine, renamed");
    let updated = send(&app, "PUT", &path, Some(changed)).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED);
    spec.check(
        "put",
        "/api/v5/qualityprofile/{id}",
        updated.status,
        &updated.body,
    );
    let read = send(&app, "GET", &path, None).await;
    spec.check(
        "get",
        "/api/v5/qualityprofile/{id}",
        read.status,
        &read.body,
    );
    assert_eq!(read.body["name"], "Mine, renamed");
    assert_eq!(read.body["items"][1]["maxSize"], 150.5);
    assert_eq!(
        send(&app, "GET", "/api/v5/qualityprofile/99", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // A profile a series uses stays.
    sqlx::query("INSERT INTO series (title, sort_title, clean_title, title_slug, path, metadata_provider, series_type, quality_profile_id, monitored, season_folder) VALUES ('X', 'x', 'x', 'x', '/tv/X', 'tmdb', 'standard', $1, true, true)")
        .bind(i32::try_from(id).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let in_use = send(&app, "DELETE", &path, None).await;
    assert_eq!(in_use.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        in_use.body["message"],
        "QualityProfile [Mine, renamed] is in use."
    );
    let unused = send(&app, "DELETE", "/api/v5/qualityprofile/2", None).await;
    assert_eq!(unused.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/qualityprofile/{id}",
        unused.status,
        &unused.body,
    );
    assert_eq!(
        send(&app, "GET", "/api/v5/qualityprofile/2", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

/// A command as the worker hands it to a handler.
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

/// A magnet release (no torrent file to fetch); `n` makes the hash.
fn magnet_item(guid: &str, title: &str, n: u8) -> String {
    let hash = format!("{:040x}", u128::from(n));
    format!(
        r#"<item><title>{title}</title><guid>{guid}</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="magnet:?xt=urn:btih:{hash}&amp;dn=x" length="{}" type="application/x-bittorrent;x-scheme-handler/magnet"/>
<torznab:attr name="magneturl" value="magnet:?xt=urn:btih:{hash}&amp;dn=x"/><torznab:attr name="seeders" value="9"/></item>"#,
        1u64 << 30
    )
}

/// The show monitored throughout, a Transmission and a Jackett indexer.
async fn automatic_setup(
    pool: &PgPool,
) -> (
    Library,
    Router,
    transmission_support::FakeTransmission,
    indexer_support::FakeIndexer,
) {
    let show = library_with_show(pool).await;
    sqlx::query("UPDATE episodes SET monitored = true WHERE series_id = $1")
        .bind(show.series)
        .execute(pool)
        .await
        .unwrap();
    let app = app(pool.clone());
    let transmission = transmission_support::FakeTransmission::start().await;
    let fake = indexer_support::FakeIndexer::start().await;
    let client = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(transmission.port, "")),
    )
    .await;
    assert_eq!(client.status, StatusCode::CREATED, "{}", client.body);
    let indexer = send(
        &app,
        "POST",
        "/api/v5/indexer?skipTesting=true",
        Some(torznab_indexer(&fake.base_url())),
    )
    .await;
    assert_eq!(indexer.status, StatusCode::CREATED, "{}", indexer.body);
    (show, app, transmission, fake)
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn rss_sync_grabs_the_best_release_per_episode_once(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 1),
            magnet_item("web", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 2),
            magnet_item("sd", "Possible.Agents.S01E02.HDTV.x264-GRP", 3),
            magnet_item("uhd", "Possible.Agents.S01E02.2160p.WEB-DL-GRP", 4),
            magnet_item("stranger", "Unknown.Show.S01E03.720p.HDTV-GRP", 5),
        ]);
    });
    let message = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("RSS Sync Completed. Reports found: 5, Reports grabbed: 2")
    );
    let added: Vec<String> = transmission
        .calls("torrent-add")
        .iter()
        .map(|call| call["filename"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(added.len(), 2, "{added:?}");
    assert!(
        added[0].contains(&format!("{:040x}", 2)),
        "WEB-DL beats HDTV: {added:?}"
    );
    assert!(
        added[1].contains(&format!("{:040x}", 3)),
        "2160p isn't wanted: {added:?}"
    );

    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    let sources: Vec<&str> = history
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["data"]["releaseSource"].as_str().unwrap())
        .collect();
    assert_eq!(sources, ["Rss", "Rss"], "{}", history.body);

    // The next sync finds the same releases and grabs nothing: they are
    // queued and recently grabbed.
    let message = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("RSS Sync Completed. Reports found: 5, Reports grabbed: 0")
    );
    assert_eq!(transmission.calls("torrent-add").len(), 2);
}

/// Upstream's `GetRss`: without an episode or a season, the feeds' first
/// pages judged as RSS, best first per series, kept for a grab; nothing
/// grabbed by the listing, no mark moved (D192).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn releases_without_a_search_list_the_rss_feeds(pool: PgPool) {
    let spec = Spec::load();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 1),
            magnet_item("web", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 2),
            magnet_item("stranger", "Unknown.Show.S01E03.720p.HDTV-GRP", 5),
            magnet_item("sd", "Possible.Agents.S01E02.HDTV.x264-GRP", 3),
        ]);
    });
    let feeds = send(&app, "GET", "/api/v5/release", None).await;
    assert_eq!(feeds.status, StatusCode::OK, "{}", feeds.body);
    spec.check("get", "/api/v5/release", feeds.status, &feeds.body);
    let releases = feeds.body.as_array().unwrap();
    let order: Vec<&str> = releases
        .iter()
        .map(|r| r["release"]["guid"].as_str().unwrap())
        .collect();
    assert_eq!(
        order,
        ["web", "hdtv", "sd", "stranger"],
        "the series' releases best first, then what matched none"
    );
    let by_guid = |guid: &str| {
        releases
            .iter()
            .find(|r| r["release"]["guid"] == guid)
            .unwrap()
    };
    assert_eq!(
        by_guid("sd")["decision"]["approved"],
        true,
        "RSS asks for no episode: {}",
        by_guid("sd")
    );
    assert_eq!(by_guid("sd")["mappedSeriesId"], show.series);
    assert_eq!(
        by_guid("stranger")["decision"]["rejections"][0]["reason"],
        "unknownSeries"
    );
    assert_eq!(by_guid("web")["releaseWeight"], 0);
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "a look at the feeds grabs nothing"
    );
    let indexer = by_guid("web")["release"]["indexerId"].as_i64().unwrap();
    let mark = denkeeper_db::indexers::last_rss_release(&pool, i32::try_from(indexer).unwrap())
        .await
        .unwrap();
    assert_eq!(mark, None, "a look at the feeds moves no mark");

    // The listed releases are kept for a grab, as a search's.
    let grabbed = send(
        &app,
        "POST",
        "/api/v5/release",
        Some(json!({"guid": "web", "indexerId": indexer})),
    )
    .await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(transmission.calls("torrent-add").len(), 1);
}

/// Upstream's `AddHistory`: a searched release says when it was grabbed
/// and when that download failed, from the episode's history or the
/// season's.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn searched_releases_carry_their_grab_history(pool: PgPool) {
    let spec = Spec::load();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("web", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 1),
            magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 2),
        ]);
    });
    let by_guid = |body: &Value, guid: &str| -> Value {
        body.as_array()
            .unwrap()
            .iter()
            .find(|r| r["release"]["guid"] == guid)
            .unwrap()
            .clone()
    };
    let episode = episode_id(&app, show.series, 1, 3).await;
    let path = format!("/api/v5/release?episodeId={episode}");
    let first = send(&app, "GET", &path, None).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert!(
        by_guid(&first.body, "web").get("history").is_none(),
        "nothing grabbed yet: {}",
        first.body
    );
    let indexer = by_guid(&first.body, "web")["release"]["indexerId"].clone();
    let grabbed = send(
        &app,
        "POST",
        "/api/v5/release",
        Some(json!({"guid": "web", "indexerId": indexer})),
    )
    .await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    let rows = send(
        &app,
        "GET",
        &format!("/api/v5/history/episode?episodeId={episode}"),
        None,
    )
    .await;
    let grab = rows.body[0].clone();
    assert_eq!(grab["eventType"], "grabbed", "{}", rows.body);

    let again = send(&app, "GET", &path, None).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    spec.check("get", "/api/v5/release", again.status, &again.body);
    let web = by_guid(&again.body, "web");
    assert_eq!(web["history"]["grabbed"], grab["date"], "{web}");
    assert!(web["history"].get("failed").is_none(), "{web}");
    assert!(
        by_guid(&again.body, "hdtv").get("history").is_none(),
        "another release wasn't grabbed: {}",
        again.body
    );

    // The download fails: the season's search says so too.
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::history::NewHistory {
        series_id: show.series,
        episode_ids: vec![i32::try_from(episode).unwrap()],
        source_title: "Possible.Agents.S01E03.1080p.WEB-DL-GRP".to_owned(),
        quality: grab["quality"].clone(),
        languages: json!([]),
        event_type: HistoryEventType::DownloadFailed,
        download_id: grab["downloadId"].as_str().map(str::to_owned),
        data: json!({}),
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    let rows = send(
        &app,
        "GET",
        &format!("/api/v5/history/episode?episodeId={episode}"),
        None,
    )
    .await;
    let failed = rows
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["eventType"] == "downloadFailed")
        .unwrap()
        .clone();
    let season = send(
        &app,
        "GET",
        &format!("/api/v5/release?seriesId={}&seasonNumber=1", show.series),
        None,
    )
    .await;
    assert_eq!(season.status, StatusCode::OK, "{}", season.body);
    spec.check("get", "/api/v5/release", season.status, &season.body);
    let web = by_guid(&season.body, "web");
    assert_eq!(web["history"]["grabbed"], grab["date"], "{web}");
    assert_eq!(web["history"]["failed"], failed["date"], "{web}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn episode_search_grabs_and_records_the_search(pool: PgPool) {
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "web",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            7,
        )]);
    });
    let episode = i32::try_from(episode_id(&app(pool.clone()), show.series, 1, 3).await).unwrap();
    let message = denkeeper_server::search::search_commands::episode_search(
        &pool,
        &command("EpisodeSearch", json!({"episodeIds": [episode]})),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("1 episode(s) grabbed"));
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    let searched: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT last_search_time FROM episodes WHERE id = $1")
            .bind(episode)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(searched.is_some(), "last search time set");
}

/// Sonarr's `SingleEpisodeSearchMatchSpecification`: an episode search
/// turns down a season pack, however good.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_episode_search_turns_down_season_packs(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("pack", "Possible.Agents.S01.1080p.WEB-DL-GRP", 1),
            magnet_item("single", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 2),
        ]);
    });
    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let pack = reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["release"]["guid"] == "pack")
        .unwrap();
    assert_eq!(
        pack["decision"]["rejections"][0]["reason"], "fullSeason",
        "{pack}"
    );
    assert_eq!(
        pack["decision"]["rejections"][0]["message"], "Full season pack",
        "{pack}"
    );
    let message = denkeeper_server::search::search_commands::episode_search(
        &pool,
        &command(
            "EpisodeSearch",
            json!({"episodeIds": [i32::try_from(episode).unwrap()]}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("1 episode(s) grabbed"),
        "one release for the episode"
    );
    let added = transmission.calls("torrent-add");
    assert_eq!(added.len(), 1, "{added:?}");
    assert!(
        added[0]["filename"]
            .as_str()
            .unwrap()
            .contains(&format!("{:040x}", 2)),
        "the single, not the better pack: {added:?}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cutoff_unmet_search_upgrades_files_below_the_cutoff(pool: PgPool) {
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    // S01E01's file is HDTV-720p; the profile wants Bluray-1080p.
    sqlx::query("UPDATE episode_files SET quality = $2 WHERE id = $1")
        .bind(show.file)
        .bind(json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("web", "Possible.Agents.S01E01.1080p.WEB-DL-GRP", 7),
            magnet_item("missing", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 8),
        ]);
    });

    // Unmonitored episodes aren't searched unless asked for.
    let none = denkeeper_server::search::search_commands::cutoff_unmet_episode_search(
        &pool,
        &command("CutoffUnmetEpisodeSearch", json!({"monitored": false})),
    )
    .await
    .unwrap();
    assert_eq!(none.as_deref(), Some("0 release(s) grabbed"));

    let message = denkeeper_server::search::search_commands::cutoff_unmet_episode_search(
        &pool,
        &command("CutoffUnmetEpisodeSearch", json!({})),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("1 release(s) grabbed"));
    let added = transmission.calls("torrent-add");
    assert_eq!(added.len(), 1, "only E01 is below its cutoff");
    assert!(
        added[0]["filename"]
            .as_str()
            .unwrap()
            .contains(&format!("{:040x}", 7)),
        "{added:?}"
    );

    // Queued now: a second run leaves it alone.
    let again = denkeeper_server::search::search_commands::cutoff_unmet_episode_search(
        &pool,
        &command("CutoffUnmetEpisodeSearch", json!({})),
    )
    .await
    .unwrap();
    assert_eq!(again.as_deref(), Some("0 release(s) grabbed"));
    assert_eq!(transmission.calls("torrent-add").len(), 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn anime_seasons_search_packs_first(pool: PgPool) {
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    make_anime(&pool, show.series).await;
    let anime_queries = |fake: &indexer_support::FakeIndexer| -> Vec<String> {
        fake.requests()
            .into_iter()
            .filter(|query| !query.contains("t=caps"))
            .collect()
    };

    // A pack covers the season: no episode queries.
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "pack",
            "Possible.Agents.S01.1080p.WEB-DL-GRP",
            8,
        )]);
    });
    let message = denkeeper_server::search::search_commands::season_search(
        &pool,
        &command(
            "SeasonSearch",
            json!({"seriesId": show.series, "seasonNumber": 1}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("1 release(s) grabbed"));
    let queries = anime_queries(&fake);
    assert!(
        queries.iter().all(|query| query.contains("season=1")),
        "pack queries only: {queries:?}"
    );
    assert_eq!(transmission.calls("torrent-add").len(), 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn anime_seasons_fall_back_to_uncovered_episodes(pool: PgPool) {
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    make_anime(&pool, show.series).await;
    // Only episode 2 is out; the pack queries find it, episode 3 needs its
    // own query, episode 1 has a file.
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item("two", "[GRP] Possible Agents - 02 [1080p]", 9)]);
    });
    let message = denkeeper_server::search::search_commands::season_search(
        &pool,
        &command(
            "SeasonSearch",
            json!({"seriesId": show.series, "seasonNumber": 1}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("1 release(s) grabbed"));
    let queries: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|query| !query.contains("t=caps"))
        .collect();
    assert!(
        queries.iter().any(|query| query.contains("q=03")),
        "{queries:?}"
    );
    assert!(
        !queries
            .iter()
            .any(|query| query.contains("q=02") || query.contains("q=01")),
        "covered and filed episodes aren't searched: {queries:?}"
    );
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "one release for episode 2"
    );
}

/// Upstream's `CutoffNotMet` reads the file's custom format score: a file
/// at the cutoff quality whose score meets the cutoff score isn't wanted,
/// so the anime season search leaves its episode out.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_file_meeting_the_cutoff_score_isnt_searched_again(pool: PgPool) {
    let (show, app, _transmission, fake) = automatic_setup(&pool).await;
    make_anime(&pool, show.series).await;
    // S01E01's file is HDTV-720p from GRP: the cutoff quality, and a
    // format scoring the cutoff score.
    sqlx::query("UPDATE episode_files SET quality = $2 WHERE id = $1")
        .bind(show.file)
        .bind(json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}))
        .execute(&pool)
        .await
        .unwrap();
    let format = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Ours", "^GRP$")),
    )
    .await;
    assert_eq!(format.status, StatusCode::CREATED, "{}", format.body);
    let mut profile = send(&app, "GET", "/api/v5/qualityprofile/1", None)
        .await
        .body;
    for item in profile["formatItems"].as_array_mut().unwrap() {
        item["score"] = json!(10);
    }
    profile["upgradeAllowed"] = json!(true);
    profile["cutoff"] = json!(4);
    profile["cutoffFormatScore"] = json!(10);
    let saved = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(profile)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item("two", "[GRP] Possible Agents - 02 [1080p]", 9)]);
    });
    denkeeper_server::search::search_commands::season_search(
        &pool,
        &command(
            "SeasonSearch",
            json!({"seriesId": show.series, "seasonNumber": 1}),
        ),
    )
    .await
    .unwrap();
    let queries: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|query| !query.contains("t=caps"))
        .collect();
    assert!(
        queries.iter().any(|query| query.contains("q=03")),
        "episode 3 is still wanted: {queries:?}"
    );
    assert!(
        !queries.iter().any(|query| query.contains("q=01")),
        "episode 1's file meets the cutoff and its score: {queries:?}"
    );
}

/// The show as anime, with the indexer searching an anime category.
async fn make_anime(pool: &PgPool, series: i32) {
    sqlx::query("UPDATE series SET series_type = 'anime' WHERE id = $1")
        .bind(series)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE indexers SET settings = jsonb_set(settings, '{animeCategories}', '[5070]')",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// The commands waiting in the queue, by name and body.
async fn queued_commands(pool: &PgPool) -> Vec<(String, Value)> {
    sqlx::query_as("SELECT name, body FROM commands WHERE status = 'queued' ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn blocklisting_from_the_queue_fails_and_replaces_the_release(pool: PgPool) {
    let spec = Spec::load();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 1),
            magnet_item("web", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 2),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    assert!(item["title"].as_str().unwrap().contains("WEB-DL"), "{item}");
    let id = item["id"].as_i64().unwrap();

    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=removeFromClient&blocklistMethod=blocklistAndSearch&message=Bad%20audio"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(
        transmission.calls("torrent-remove").len(),
        1,
        "removed once, by the queue"
    );

    let listed = send(&app, "GET", "/api/v5/blocklist", None).await;
    assert_eq!(listed.status, StatusCode::OK);
    spec.check("get", "/api/v5/blocklist", listed.status, &listed.body);
    assert_eq!(listed.body["totalRecords"], 1);
    let entry = &listed.body["records"][0];
    assert_eq!(
        entry["sourceTitle"],
        "Possible.Agents.S01E03.1080p.WEB-DL-GRP"
    );
    assert_eq!(entry["message"], "Bad audio");
    assert_eq!(entry["protocol"], "torrent");
    assert_eq!(entry["series"]["id"], show.series);

    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=downloadFailed",
            show.series
        ),
        None,
    )
    .await;
    assert_eq!(
        history.body.as_array().unwrap().len(),
        1,
        "{}",
        history.body
    );
    assert_eq!(history.body[0]["data"]["message"], "Bad audio");
    let episode = i32::try_from(episode_id(&app, show.series, 1, 3).await).unwrap();
    assert_eq!(
        queued_commands(&pool).await,
        [("EpisodeSearch".to_owned(), json!({"episodeIds": [episode]}))],
        "the replacement search"
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);

    // The blocklisted release is skipped; the HDTV one replaces it.
    let message = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("RSS Sync Completed. Reports found: 2, Reports grabbed: 1")
    );
    let added = transmission.calls("torrent-add");
    assert!(
        added.last().unwrap()["filename"]
            .as_str()
            .unwrap()
            .contains(&format!("{:040x}", 1)),
        "{added:?}"
    );

    // Deleting from the blocklist, one and many.
    let blocked = listed.body["records"][0]["id"].as_i64().unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/blocklist/{blocked}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/blocklist/{id}",
        deleted.status,
        &deleted.body,
    );
    let bulk = send(
        &app,
        "DELETE",
        "/api/v5/blocklist/bulk",
        Some(json!({"ids": [blocked, 99]})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::NO_CONTENT);
    spec.check("delete", "/api/v5/blocklist/bulk", bulk.status, &bulk.body);
    let listed = send(&app, "GET", "/api/v5/blocklist?protocols=torrent", None).await;
    assert_eq!(listed.body["totalRecords"], 0);
}

/// An imported download goes from the client only once the client holds
/// it whole: a manual import can finish a download mid-way, and a stopped,
/// partly downloaded torrent reads removable under Transmission's global
/// idle limit.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_imported_download_still_downloading_stays_in_the_client(pool: PgPool) {
    let (_show, _app, transmission, fake) = automatic_setup(&pool).await;
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = format!("{:040x}", 6);
    let mut stopped = torrent(&hash, name, "tv-sonarr", 400);
    stopped["status"] = json!(0);
    transmission.with(|state| {
        state
            .config
            .insert("idle-seeding-limit-enabled".to_owned(), json!(true));
        state.torrents = vec![stopped];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    // As a manual import of all its episodes leaves it.
    sqlx::query("UPDATE tracked_downloads SET state = 'imported'")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let removable: bool = sqlx::query_scalar("SELECT can_be_removed FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(removable, "the client calls the stopped torrent removable");
    assert!(
        transmission.calls("torrent-remove").is_empty(),
        "a partly downloaded torrent isn't removed: {:?}",
        transmission.calls("torrent-remove")
    );

    // Finished, it goes.
    let mut finished = torrent(&hash, name, "tv-sonarr", 0);
    finished["status"] = json!(0);
    transmission.with(|state| state.torrents = vec![finished]);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    assert_eq!(
        transmission.calls("torrent-remove").len(),
        1,
        "the finished download is removed"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn failed_downloads_from_the_client_and_from_history(pool: PgPool) {
    let spec = Spec::load();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("two", "Possible.Agents.S01E02.1080p.WEB-DL-GRP", 3),
            magnet_item("three", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 4),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = |n: u128| format!("{n:040x}");
    transmission.with(|state| {
        state.torrents = vec![
            torrent(
                &hash(3),
                "Possible.Agents.S01E02.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
            torrent(
                &hash(4),
                "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();

    // The client failed E02's download: the next poll fails it here too.
    sqlx::query(
        "UPDATE tracked_downloads SET state = 'failedPending' WHERE upper(download_id) = upper($1)",
    )
    .bind(hash(3))
    .execute(&pool)
    .await
    .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar(
        "SELECT state FROM tracked_downloads WHERE upper(download_id) = upper($1)",
    )
    .bind(hash(3))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "failed");
    // Upstream removes a failed download only once the client allows it
    // (Transmission: seed goal reached), which this one hasn't.
    assert!(transmission.calls("torrent-remove").is_empty());
    let listed = send(&app, "GET", "/api/v5/blocklist", None).await;
    assert_eq!(
        listed.body["records"][0]["source"],
        "Denkeeper Failed Download Handling"
    );

    // E03 failed by hand from its grab in history: it leaves the queue but
    // stays in the client.
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=grabbed",
            show.series
        ),
        None,
    )
    .await;
    let grab = history
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["sourceTitle"] == "Possible.Agents.S01E03.1080p.WEB-DL-GRP")
        .unwrap();
    let failed = send(
        &app,
        "POST",
        &format!("/api/v5/history/failed/{}", grab["id"]),
        None,
    )
    .await;
    assert_eq!(failed.status, StatusCode::NO_CONTENT, "{}", failed.body);
    spec.check(
        "post",
        "/api/v5/history/failed/{id}",
        failed.status,
        &failed.body,
    );
    assert!(
        transmission.calls("torrent-remove").is_empty(),
        "left in the client"
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
    let listed = send(
        &app,
        "GET",
        "/api/v5/blocklist?sortKey=sourceTitle&sortDirection=ascending",
        None,
    )
    .await;
    assert_eq!(listed.body["totalRecords"], 2);
    assert_eq!(
        listed.body["records"][1]["sourceTitle"],
        "Possible.Agents.S01E03.1080p.WEB-DL-GRP"
    );
    assert_eq!(queued_commands(&pool).await.len(), 2, "a search for each");
    assert_eq!(
        send(&app, "POST", "/api/v5/history/failed/9999", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_client_added_again_takes_its_downloads_grabs_from_history(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let version = denkeeper_db::library::add_series_version(&pool, show.series, "2160p", 1, true)
        .await
        .unwrap();
    let version_row = denkeeper_db::library::series_version(&pool, show.series, version)
        .await
        .unwrap()
        .unwrap();
    let first = episode_id(&app, show.series, 1, 1).await as i32;
    let second = episode_id(&app, show.series, 1, 2).await as i32;
    let third = episode_id(&app, show.series, 1, 3).await as i32;
    let pack = "Possible.Agents.S01E01.1080p.WEB-DL-GRP";
    let versioned = "Possible.Agents.S01E03.1080p.WEB-DL-VER";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("pack", pack, 21),
            magnet_item("ver", versioned, 22),
        ]);
    });
    // S01E01 and S01E02 declared by the user (D14), and S01E03 for the
    // version (D186).
    let grabs = [
        (first, vec![first, second], true, pack, None),
        (third, vec![third], false, versioned, Some(version_row)),
    ];
    for (episode, episode_ids, declared, title, version_row) in grabs {
        let version_id = version_row.as_ref().map(|row| row.id);
        let decisions = denkeeper_server::search::release_search::interactive_search_for(
            &pool,
            denkeeper_server::search::release_search::SearchTarget::Episode(episode),
            version_row,
        )
        .await
        .unwrap();
        let decision = decisions
            .iter()
            .find(|decision| decision.release.title == title)
            .unwrap();
        denkeeper_server::search::grab::grab(
            &pool,
            &denkeeper_server::search::grab::GrabRequest {
                decision: decision.clone(),
                series_id: show.series,
                episode_ids,
                declared,
                download_client_id: None,
                series_tags: Vec::new(),
                recent: false,
                source: denkeeper_server::search::grab::ReleaseSource::InteractiveSearch,
                version_id,
            },
        )
        .await
        .unwrap();
    }
    // The client names them so that no title matches the show.
    transmission.with(|state| {
        state.torrents = vec![
            torrent(&format!("{:040x}", 21), "Some.Name", "tv-sonarr", 500),
            torrent(&format!("{:040x}", 22), "Another.Name", "tv-sonarr", 500),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();

    // The client deleted and added again with the same settings: its rows
    // went with it.
    let clients = send(&app, "GET", "/api/v5/downloadclient", None).await;
    let client = clients.body[0]["id"].as_i64().unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/downloadclient/{client}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0, "the client's rows went with it");
    let added = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(transmission.port, "")),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();

    // Each download takes its grab again: the series, the declared
    // episodes, the grab's time and indexer, and the version.
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.status, StatusCode::OK, "{}", queue.body);
    let records = queue.body["records"].as_array().unwrap();
    let record = |n: u8| {
        records
            .iter()
            .find(|record| record["downloadId"] == format!("{n:040X}"))
            .unwrap_or_else(|| panic!("download {n} in the queue: {}", queue.body))
    };
    let declared = record(21);
    assert_eq!(declared["seriesId"], show.series, "{declared}");
    assert_eq!(
        declared["episodeIds"],
        json!([first, second]),
        "the declared episodes: {declared}"
    );
    assert!(
        declared.get("added").is_some(),
        "the grab's time, so it counts as grabbed: {declared}"
    );
    assert_eq!(declared["indexer"], "Jackett tracker", "{declared}");
    assert_eq!(declared["trackedDownloadStatus"], "ok", "{declared}");
    let for_version = record(22);
    assert_eq!(for_version["seriesId"], show.series, "{for_version}");
    assert_eq!(for_version["episodeIds"], json!([third]), "{for_version}");
    assert_eq!(
        denkeeper_db::library::series_version_downloads_in_queue(&pool, version)
            .await
            .unwrap(),
        1,
        "the version's download is the version's again"
    );
    let linked: Vec<String> = sqlx::query_scalar(
        "SELECT d.download_id FROM tracked_downloads d
         JOIN tracked_download_series_versions v ON v.tracked_download_id = d.id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(linked, [format!("{:040x}", 22)], "the version's only");
}

/// A download that lost its row comes back as its history left it
/// (upstream's `GetStateFromHistory`): imported, it isn't imported again.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_client_added_again_leaves_an_imported_download_imported(pool: PgPool) {
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 7)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    transmission.with(|state| {
        state.torrents = vec![torrent(&format!("{:040x}", 7), name, "tv-sonarr", 0)];
    });
    // Imported from the download: its history says so.
    let imported = sqlx::query(
        "INSERT INTO history (series_id, episode_id, event_type, quality_id, source_title,
                              download_id)
         SELECT series_id, episode_id, 'downloadFolderImported'::history_event_type,
                quality_id, source_title, download_id
         FROM history WHERE event_type = 'grabbed'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(imported.rows_affected(), 1, "one episode imported");

    // The client deleted and added again: its rows went with it.
    let clients = send(&app, "GET", "/api/v5/downloadclient", None).await;
    let client = clients.body[0]["id"].as_i64().unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/downloadclient/{client}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let added = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(transmission.port, "")),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();

    let states: Vec<String> = sqlx::query_scalar("SELECT state FROM tracked_downloads")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(states, ["imported"], "back as its history left it");
    let imports: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history WHERE event_type = 'downloadFolderImported'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(imports, 1, "not imported again");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn stalled_downloads_are_failed_once_the_setting_allows(pool: PgPool) {
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("two", "Possible.Agents.S01E02.1080p.WEB-DL-GRP", 3),
            magnet_item("three", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 4),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = |n: u128| format!("{n:040x}");
    let mut paused = torrent(
        &hash(4),
        "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
        "tv-sonarr",
        500,
    );
    // Transmission's queued status (a stopped torrent with data left is
    // still downloading, as upstream reads it).
    paused["status"] = json!(3);
    transmission.with(|state| {
        state.torrents = vec![
            torrent(
                &hash(3),
                "Possible.Agents.S01E02.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
            paused,
        ];
    });
    let poll = || denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool);
    poll().await.unwrap();
    let state_of = |n: u128| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT state FROM tracked_downloads WHERE upper(download_id) = upper($1)",
            )
            .bind(hash(n))
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    // Neither has moved for two hours.
    let stand_still = || {
        sqlx::query("UPDATE tracked_downloads SET progress_at = now() - interval '2 hours'")
            .execute(&pool)
    };
    stand_still().await.unwrap();

    // Off by default: nothing is failed.
    assert_eq!(
        denkeeper_db::downloads::stalled_download_minutes(&pool)
            .await
            .unwrap(),
        0
    );
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "downloading");

    // A poll with the same values leaves the time alone; a change moves it.
    let moved: bool = sqlx::query_scalar(
        "SELECT progress_at < now() - interval '1 hour' FROM tracked_downloads
         WHERE upper(download_id) = upper($1)",
    )
    .bind(hash(3))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(moved, "unchanged values keep the clock running");

    denkeeper_db::downloads::save_stalled_download_minutes(&pool, 60)
        .await
        .unwrap();
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "failed", "stalled for two hours");
    assert_eq!(state_of(4).await, "downloading", "queued ones don't count");
    let listed = send(&app, "GET", "/api/v5/blocklist", None).await;
    assert_eq!(listed.body["totalRecords"], 1, "{}", listed.body);
    assert_eq!(
        listed.body["records"][0]["message"],
        "Download stalled: no progress for 60 minutes"
    );
    assert_eq!(queued_commands(&pool).await.len(), 1, "searched for again");

    // A download that moves again starts over.
    transmission.with(|state| {
        state.torrents[1]["status"] = json!(4);
    });
    poll().await.unwrap();
    assert_eq!(state_of(4).await, "downloading", "it just started");
}

/// D192: only time a client was watched counts. A poll error, a long
/// pause between polls (a restart, a paused queue) and a disabled
/// client restart the clock or leave the downloads alone; a torrent
/// Transmission holds (stopped, as `addPaused` leaves a grab) never
/// stalls, and still shows as downloading, as upstream shows it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn only_watched_time_stalls_a_download(pool: PgPool) {
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("two", "Possible.Agents.S01E02.1080p.WEB-DL-GRP", 3),
            magnet_item("three", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 4),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = |n: u128| format!("{n:040x}");
    let mut stopped = torrent(
        &hash(4),
        "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
        "tv-sonarr",
        500,
    );
    stopped["status"] = json!(0);
    stopped["eta"] = json!(-1);
    transmission.with(|state| {
        state.torrents = vec![
            torrent(
                &hash(3),
                "Possible.Agents.S01E02.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
            stopped,
        ];
    });
    denkeeper_db::downloads::save_stalled_download_minutes(&pool, 60)
        .await
        .unwrap();
    let poll = || denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool);
    poll().await.unwrap();
    let state_of = |n: u128| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT state FROM tracked_downloads WHERE upper(download_id) = upper($1)",
            )
            .bind(hash(n))
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let stand_still = || {
        sqlx::query("UPDATE tracked_downloads SET progress_at = now() - interval '2 hours'")
            .execute(&pool)
    };
    let set_client = |statement: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
    };

    // The first good poll after an error starts the clock over.
    stand_still().await.unwrap();
    set_client("UPDATE download_clients SET poll_error = 'Unable to connect'").await;
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "downloading", "after a poll error");
    let restarted: bool = sqlx::query_scalar(
        "SELECT progress_at > now() - interval '1 minute' FROM tracked_downloads
         WHERE upper(download_id) = upper($1)",
    )
    .bind(hash(3))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(restarted, "the clock started over");

    // So does the first poll after hours without one.
    stand_still().await.unwrap();
    set_client("UPDATE download_clients SET polled_at = now() - interval '3 hours'").await;
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "downloading", "after a long pause");

    // A disabled client isn't read, so its downloads aren't judged.
    stand_still().await.unwrap();
    set_client("UPDATE download_clients SET enable = false").await;
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "downloading", "a disabled client");

    // Watched for two hours without moving: failed; the stopped one stays.
    set_client("UPDATE download_clients SET enable = true").await;
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "failed", "stalled while watched");
    assert_eq!(state_of(4).await, "downloading", "held by the client");
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let held = queue.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["title"] == "Possible.Agents.S01E03.1080p.WEB-DL-GRP")
        .cloned()
        .expect("the held download is queued");
    assert_eq!(held["status"], "downloading", "as upstream shows it");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_deleted_series_downloads_leave_the_client(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("two", "Possible.Agents.S01E02.1080p.WEB-DL-GRP", 3),
            magnet_item("three", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 4),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = |n: u128| format!("{n:040x}");
    transmission.with(|state| {
        state.torrents = vec![
            // Still downloading, and finished but blocked from importing.
            torrent(
                &hash(3),
                "Possible.Agents.S01E02.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
            torrent(
                &hash(4),
                "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
                "tv-sonarr",
                0,
            ),
            // Not Denkeeper's: left alone.
            torrent(&hash(9), "Someone.Elses.Download", "tv-sonarr", 500),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let queued = queued_commands(&pool).await;
    let (_, body) = queued
        .iter()
        .find(|(name, _)| name == "RemoveDeletedDownloads")
        .expect("queued with the delete");
    // Each download with its client, and the series' files (D192).
    assert!(
        body["downloads"].as_array().is_some_and(|listed| {
            listed.len() == 2 && listed.iter().all(|entry| entry["clientId"].is_i64())
        }) && body["files"].is_array(),
        "{body}"
    );
    let message = denkeeper_server::downloads::cleanup::remove_deleted_downloads(
        &pool,
        &command("RemoveDeletedDownloads", body.clone()),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("Removed 2 download(s)"));
    let removed: Vec<Value> = transmission
        .calls("torrent-remove")
        .iter()
        .map(|call| call["ids"][0].clone())
        .collect();
    assert_eq!(removed.len(), 2, "{removed:?}");
    for call in transmission.calls("torrent-remove") {
        assert_eq!(call["delete-local-data"], true, "with their data");
    }
    let stranger = hash(9).to_uppercase();
    assert!(
        !removed.iter().any(|id| id
            .as_str()
            .is_some_and(|id| id.eq_ignore_ascii_case(&stranger))),
        "{removed:?}"
    );

    // Off: a delete queues nothing.
    denkeeper_db::downloads::save_remove_deleted_downloads(&pool, false)
        .await
        .unwrap();
    sqlx::query("DELETE FROM commands")
        .execute(&pool)
        .await
        .unwrap();
    let other = library_with_show(&pool).await;
    // The stranger, as if it were the other series'.
    sqlx::query("UPDATE tracked_downloads SET series_id = $1 WHERE upper(download_id) = $2")
        .bind(other.series)
        .bind(&stranger)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        denkeeper_db::downloads::item_download_ids(&pool, "series", other.series)
            .await
            .unwrap()
            .len(),
        1
    );
    send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", other.series),
        None,
    )
    .await;
    assert!(
        queued_commands(&pool)
            .await
            .iter()
            .all(|(name, _)| name != "RemoveDeletedDownloads")
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failing_indexer_rests_then_recovers(pool: PgPool) {
    let (_show, _app, _transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| state.status = Some(503));
    let feeds = |fake: &indexer_support::FakeIndexer| {
        fake.requests()
            .iter()
            .filter(|query| query.contains("t=search") || query.contains("t=tvsearch"))
            .count()
    };
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let asked = feeds(&fake);
    let level: i32 = sqlx::query_scalar("SELECT escalation_level FROM indexer_status")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(level, 1, "one failure");
    // Why it rests, kept and said by the health check (D191).
    let reason: Option<String> = sqlx::query_scalar("SELECT last_failure FROM indexer_status")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        reason
            .as_deref()
            .is_some_and(|reason| reason.contains("503")),
        "{reason:?}"
    );
    let health = denkeeper_server::health::health_checks::health_report(
        &pool,
        32,
        denkeeper_profiles::Library::Series,
    )
    .await
    .unwrap();
    let status = health
        .iter()
        .find(|issue| issue.source == "IndexerStatusCheck")
        .expect("the indexer's issue");
    assert!(status.message.contains("503"), "{}", status.message);
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(feeds(&fake), asked, "resting: not asked");

    // Once its rest is over and it answers, it steps back down.
    fake.with(|state| {
        state.status = None;
        state.feed = torznab_feed(&[]);
    });
    sqlx::query("UPDATE indexer_status SET disabled_till = now() - interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(feeds(&fake) > asked, "asked again");
    let (level, till): (i32, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT escalation_level, disabled_till FROM indexer_status")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((level, till), (0, None));
    let reason: Option<String> = sqlx::query_scalar("SELECT last_failure FROM indexer_status")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(reason, None, "forgotten once usable again");
}

/// A custom format matching release groups by `pattern`.
fn group_format(name: &str, pattern: &str) -> Value {
    json!({
        "name": name,
        "includeCustomFormatWhenRenaming": false,
        "specifications": [{
            "name": "Group",
            "implementation": "ReleaseGroupSpecification",
            "negate": false,
            "required": false,
            "fields": [{"name": "value", "value": pattern}]
        }]
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn custom_formats_are_validated_and_scored_in_profiles(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let schema = send(&app, "GET", "/api/v5/customformat/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/customformat/schema",
        schema.status,
        &schema.body,
    );
    let implementations: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(
        implementations,
        [
            "ReleaseTitleSpecification",
            "LanguageSpecification",
            "IndexerFlagSpecification",
            "SourceSpecification",
            "ResolutionSpecification",
            "SizeSpecification",
            "ReleaseGroupSpecification",
            "ReleaseTypeSpecification",
            // Denkeeper's own (D191).
            "IndexerSpecification"
        ]
    );
    assert_eq!(schema.body[0]["presets"][0]["name"], "x264");
    assert_eq!(
        schema.body[3]["fields"][0]["selectOptions"][3]["name"],
        "Web"
    );
    let language = &schema.body[1]["fields"];
    assert_eq!(
        language[0]["selectOptions"][0],
        json!({"value": -2, "name": "Original", "order": 0})
    );
    assert_eq!(
        (
            language[1]["name"].clone(),
            language[1]["type"].clone(),
            language[1]["value"].clone()
        ),
        (json!("exceptLanguage"), json!("checkbox"), json!(false))
    );
    assert_eq!(
        schema.body[2]["fields"][0]["selectOptions"][2],
        json!({"value": 4, "name": "DoubleUpload", "order": 4})
    );

    let created = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Good groups", "^(NTb|FLUX)$")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v5/customformat",
        created.status,
        &created.body,
    );
    let good = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.body["specifications"][0]["fields"][0]["value"],
        "^(NTb|FLUX)$"
    );
    assert_eq!(
        created.body["specifications"][0]["implementationName"],
        "Release Group"
    );

    let taken = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Good groups", "x")),
    )
    .await;
    assert_eq!(taken.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &taken.body)["errorMessage"],
        "Must be unique."
    );
    let broken = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Broken", "(")),
    )
    .await;
    assert_eq!(broken.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &broken.body)["propertyName"],
        "Value"
    );
    let empty = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(json!({"name": "Empty", "specifications": []})),
    )
    .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);

    let mut renamed = created.body.clone();
    renamed["name"] = json!("Preferred groups");
    let path = format!("/api/v5/customformat/{good}");
    let updated = send(&app, "PUT", &path, Some(renamed)).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/customformat/{id}",
        updated.status,
        &updated.body,
    );
    let read = send(&app, "GET", &path, None).await;
    spec.check("get", "/api/v5/customformat/{id}", read.status, &read.body);
    assert_eq!(read.body["name"], "Preferred groups");
    let bulk = send(
        &app,
        "PUT",
        "/api/v5/customformat/bulk",
        Some(json!({"ids": [good], "includeCustomFormatWhenRenaming": true})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK);
    spec.check("put", "/api/v5/customformat/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body[0]["includeCustomFormatWhenRenaming"], true);

    // Profiles list every format; a profile must send them all back.
    let profile = send(&app, "GET", "/api/v5/qualityprofile/1", None).await;
    assert_eq!(
        profile.body["formatItems"],
        json!([{"format": good, "name": "Preferred groups", "score": 0}])
    );
    let mut scored = profile.body.clone();
    scored["formatItems"][0]["score"] = json!(50);
    scored["minFormatScore"] = json!(60);
    let unreachable = send(
        &app,
        "PUT",
        "/api/v5/qualityprofile/1",
        Some(scored.clone()),
    )
    .await;
    assert_eq!(unreachable.status, StatusCode::BAD_REQUEST);
    scored["minFormatScore"] = json!(0);
    let saved = send(
        &app,
        "PUT",
        "/api/v5/qualityprofile/1",
        Some(scored.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(saved.body["formatItems"][0]["score"], 50);
    scored["formatItems"] = json!([]);
    let missing = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(scored)).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &missing.body)["propertyName"],
        "FormatItems"
    );

    // Deleting the last format resets the profiles' format scores.
    let deleted = send(&app, "DELETE", &path, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/customformat/{id}",
        deleted.status,
        &deleted.body,
    );
    let profile = send(&app, "GET", "/api/v5/qualityprofile/1", None).await;
    assert_eq!(profile.body["formatItems"], json!([]));
    let another = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Other", "^X$")),
    )
    .await;
    let bulk = send(
        &app,
        "DELETE",
        "/api/v5/customformat/bulk",
        Some(json!({"ids": [another.body["id"]]})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/customformat/bulk",
        bulk.status,
        &bulk.body,
    );
    let listed = send(&app, "GET", "/api/v5/customformat", None).await;
    spec.check("get", "/api/v5/customformat", listed.status, &listed.body);
    assert_eq!(listed.body, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn preferred_groups_win_and_avoided_groups_are_rejected(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let preferred = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Preferred", "^GOOD$")),
    )
    .await;
    let avoided = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Avoided", "^BAD$")),
    )
    .await;
    let mut profile = send(&app, "GET", "/api/v5/qualityprofile/1", None)
        .await
        .body;
    for item in profile["formatItems"].as_array_mut().unwrap() {
        item["score"] = if item["format"] == preferred.body["id"] {
            json!(100)
        } else {
            json!(-1000)
        };
    }
    let saved = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(profile)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let _ = avoided;

    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("bad", "Possible.Agents.S01E03.1080p.WEB-DL-BAD", 1),
            magnet_item("plain", "Possible.Agents.S01E03.1080p.WEB-DL-PLAIN", 2),
            magnet_item("good", "Possible.Agents.S01E03.1080p.WEB-DL-GOOD", 3),
        ]);
    });
    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    let order: Vec<&str> = reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["release"]["guid"].as_str().unwrap())
        .collect();
    assert_eq!(
        order,
        ["good", "plain", "bad"],
        "same quality: score decides"
    );
    let good = &reply.body[0];
    assert_eq!(good["customFormatScore"], 100);
    assert_eq!(good["customFormats"][0]["name"], "Preferred");
    let bad = &reply.body[2];
    assert_eq!(
        bad["decision"]["rejections"][0]["reason"],
        "customFormatMinimumScore"
    );
    assert_eq!(
        bad["decision"]["rejections"][0]["message"],
        "Custom Formats Avoided have score -1000 below Series profile minimum 0"
    );

    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let added = transmission.calls("torrent-add");
    assert_eq!(added.len(), 1);
    assert!(
        added[0]["filename"]
            .as_str()
            .unwrap()
            .contains(&format!("{:040x}", 3)),
        "{added:?}"
    );
    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(
        history.body[0]["customFormatScore"], 100,
        "{}",
        history.body
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(
        queue.body["records"][0]["customFormatScore"], 100,
        "{}",
        queue.body
    );
}

/// D191's Indexer condition: releases from the indexer score, and so do
/// the grab's history and queue rows and a file grabbed from it, so the
/// file doesn't look worse than the releases it came from.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_indexer_format_scores_its_releases_grabs_and_files(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let format = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(json!({
            "name": "Trusted tracker",
            "includeCustomFormatWhenRenaming": false,
            "specifications": [{
                "name": "Jackett",
                "implementation": "IndexerSpecification",
                "negate": false,
                "required": false,
                "fields": [{"name": "value", "value": "^jackett tracker$"}]
            }]
        })),
    )
    .await;
    assert_eq!(format.status, StatusCode::CREATED, "{}", format.body);
    let mut profile = send(&app, "GET", "/api/v5/qualityprofile/1", None)
        .await
        .body;
    profile["formatItems"][0]["score"] = json!(30);
    let saved = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(profile)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let file = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile/{}", show.file),
        None,
    )
    .await;
    assert_eq!(
        file.body["customFormatScore"], 0,
        "no indexer known: {}",
        file.body
    );
    sqlx::query("UPDATE episode_files SET indexer = 'Jackett tracker' WHERE id = $1")
        .bind(show.file)
        .execute(&pool)
        .await
        .unwrap();
    let file = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile/{}", show.file),
        None,
    )
    .await;
    assert_eq!(file.body["customFormatScore"], 30, "{}", file.body);
    assert_eq!(file.body["customFormats"][0]["name"], "Trusted tracker");

    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "one",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            1,
        )]);
    });
    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(reply.body[0]["customFormatScore"], 30, "{}", reply.body);
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(history.body[0]["customFormatScore"], 30, "{}", history.body);
}

/// A library folder and a download folder for import tests, the series
/// pointed at the first.
struct ImportFolders {
    _root: tempfile::TempDir,
    series: std::path::PathBuf,
    downloads: std::path::PathBuf,
}

async fn import_folders(pool: &PgPool, series: i32) -> ImportFolders {
    let root = tempfile::tempdir().unwrap();
    let series_path = root.path().join("tv/Possible Agents");
    let downloads = root.path().join("downloads");
    std::fs::create_dir_all(root.path().join("tv")).unwrap();
    std::fs::create_dir_all(&downloads).unwrap();
    sqlx::query("UPDATE series SET path = $2, season_folder = true WHERE id = $1")
        .bind(series)
        .bind(series_path.to_string_lossy().into_owned())
        .execute(pool)
        .await
        .unwrap();
    // The fake library's E01 file isn't on disk; start from no files.
    sqlx::query("DELETE FROM episode_files WHERE series_id = $1")
        .bind(series)
        .execute(pool)
        .await
        .unwrap();
    ImportFolders {
        _root: root,
        series: series_path,
        downloads,
    }
}

/// A finished torrent in `folder` (seeding).
fn finished_torrent(hash: &str, name: &str, folder: &std::path::Path) -> Value {
    let mut torrent = torrent(hash, name, "tv-sonarr", 0);
    torrent["downloadDir"] = json!(folder.to_string_lossy());
    torrent
}

fn write_file(path: &std::path::Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![7u8; bytes]).unwrap();
}

async fn episode_has_file(app: &Router, series: i32, season: i64, number: i64) -> bool {
    let reply = send(
        app,
        "GET",
        &format!("/api/v5/episode?seriesId={series}"),
        None,
    )
    .await;
    reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|episode| episode["seasonNumber"] == season && episode["episodeNumber"] == number)
        .map(|episode| episode["hasFile"] == true)
        .unwrap()
}

/// A Webhook connection on every event; the receiver keeps it alive for
/// the save's test message.
async fn hear_everything(app: &Router) -> receiver_support::FakeReceiver {
    let receiver = receiver_support::FakeReceiver::start().await;
    let mut webhook = json!({
        "name": "Everything",
        "implementation": "Webhook",
        "configContract": "WebhookSettings",
        "includeHealthWarnings": true,
        "tags": [],
        "fields": [
            {"name": "url", "value": receiver.url("/hook")},
            {"name": "method", "value": 1}
        ]
    });
    for event in [
        "onGrab",
        "onDownload",
        "onUpgrade",
        "onImportComplete",
        "onRename",
        "onSeriesAdd",
        "onSeriesDelete",
        "onEpisodeFileDelete",
        "onEpisodeFileDeleteForUpgrade",
        "onHealthIssue",
        "onHealthRestored",
        "onApplicationUpdate",
        "onManualInteractionRequired",
    ] {
        webhook[event] = json!(true);
    }
    let created = send(app, "POST", "/api/v5/connection", Some(webhook)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    receiver
}

/// The queued notices, oldest first: (event, notice).
async fn queued_notices(pool: &PgPool) -> Vec<(String, Value)> {
    sqlx::query_as("SELECT event, notice FROM notification_events ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_finished_torrent_is_hardlinked_into_the_series_folder(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let receiver = hear_everything(&app).await;
    let folders = import_folders(&pool, show.series).await;
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 5)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let source = folders.downloads.join(name).join(format!("{name}.mkv"));
    write_file(&source, 2048);
    write_file(
        &folders
            .downloads
            .join(name)
            .join("Sample")
            .join("sample.mkv"),
        10,
    );
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 5),
            name,
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();

    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
    let destination = folders.series.join("Season 1").join(format!("{name}.mkv"));
    assert!(destination.exists(), "{}", destination.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            std::fs::metadata(&source).unwrap().ino(),
            std::fs::metadata(&destination).unwrap().ino(),
            "hardlinked: the torrent keeps seeding the same file"
        );
    }
    assert!(episode_has_file(&app, show.series, 1, 3).await);
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=downloadFolderImported",
            show.series
        ),
        None,
    )
    .await;
    let imported = &history.body[0];
    assert_eq!(imported["sourceTitle"], name, "{}", history.body);
    assert_eq!(
        imported["data"]["importedPath"],
        destination.to_string_lossy().as_ref()
    );
    assert_eq!(imported["quality"]["quality"]["name"], "WEBDL-1080p");
    let states: Vec<(String, String)> =
        sqlx::query_as("SELECT relative_path, state FROM download_files ORDER BY relative_path")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        states,
        [(format!("{name}.mkv"), "imported".to_owned())],
        "the sample isn't listed: its folder is skipped"
    );
    let events: Vec<String> = queued_notices(&pool)
        .await
        .into_iter()
        .map(|(e, _)| e)
        .collect();
    assert_eq!(events, ["Grab", "Download", "ImportComplete"]);
    let complete = queued_notices(&pool).await[2].1.clone();
    assert_eq!(
        complete["destinationPath"],
        folders.series.join("Season 1").to_string_lossy().as_ref()
    );
    assert_eq!(complete["release"]["quality"], "WEBDL-1080p", "{complete}");
    denkeeper_server::notifications::delivery::deliver_due(&pool)
        .await
        .unwrap();
    let payload = receiver.received().last().unwrap().body.clone();
    assert_eq!(
        payload["eventType"], "Download",
        "import complete, as upstream"
    );
    assert_eq!(
        payload["episodeFiles"][0]["relativePath"],
        format!("Season 1/{name}.mkv")
    );
    assert_eq!(payload["downloadClientType"], "Transmission", "{payload}");

    // Another poll changes nothing (D8): the download stays imported.
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "imported");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_imported_download_moves_to_the_post_import_category_once(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let clients = send(&app, "GET", "/api/v5/downloadclient", None).await;
    let mut client = clients.body[0].clone();
    for field in client["fields"].as_array_mut().unwrap() {
        if field["name"] == "tvImportedCategory" {
            field["value"] = json!("tv-imported");
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/downloadclient/{}?skipTesting=true", client["id"]),
        Some(client),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let folders = import_folders(&pool, show.series).await;
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 5)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    write_file(
        &folders.downloads.join(name).join(format!("{name}.mkv")),
        2048,
    );
    let hash = format!("{:040x}", 5);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(&hash, name, &folders.downloads)];
    });
    let marks = || {
        transmission
            .calls("torrent-set")
            .into_iter()
            .filter(|arguments| arguments.get("labels").is_some())
            .collect::<Vec<Value>>()
    };
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "imported", "the poll imports the download");
    assert_eq!(
        marks(),
        [json!({"ids": [hash], "labels": ["tv-imported"]})],
        "the import moves the torrent to the post-import category"
    );

    // The fake keeps listing it in its category: the next poll doesn't
    // mark it again.
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    assert_eq!(marks().len(), 1, "marked once: {:?}", marks());
}

/// A download grabbed again after its library file was deleted is a new
/// grab of it (upstream's latest history event is the grab): imported
/// again and marked in the client again, not left settled by the first
/// import (D8) while the episode stays missing.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_download_grabbed_again_is_imported_again(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let clients = send(&app, "GET", "/api/v5/downloadclient", None).await;
    let mut client = clients.body[0].clone();
    for field in client["fields"].as_array_mut().unwrap() {
        if field["name"] == "tvImportedCategory" {
            field["value"] = json!("tv-imported");
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/downloadclient/{}?skipTesting=true", client["id"]),
        Some(client),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let folders = import_folders(&pool, show.series).await;
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 5)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    write_file(
        &folders.downloads.join(name).join(format!("{name}.mkv")),
        2048,
    );
    let hash = format!("{:040x}", 5);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(&hash, name, &folders.downloads)];
    });
    let marks = || {
        transmission
            .calls("torrent-set")
            .into_iter()
            .filter(|arguments| arguments.get("labels").is_some())
            .collect::<Vec<Value>>()
    };
    let state = || async {
        sqlx::query_scalar::<_, String>("SELECT state FROM tracked_downloads")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let destination = folders.series.join("Season 1").join(format!("{name}.mkv"));
    assert!(destination.exists(), "imported: {}", destination.display());
    assert_eq!(state().await, "imported", "the first import");
    assert_eq!(marks().len(), 1, "marked once: {:?}", marks());

    // The library's file is deleted; the torrent keeps seeding its own.
    std::fs::remove_file(&destination).unwrap();
    sqlx::query("DELETE FROM episode_files WHERE series_id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    assert!(
        !destination.exists(),
        "a poll alone leaves the download settled"
    );

    // Grabbed again: the client answers with the download it holds.
    let indexer = send(&app, "GET", "/api/v5/indexer", None).await.body[0]["id"].clone();
    let episode = episode_id(&app, show.series, 1, 3).await;
    let search = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    let grabbed = send(
        &app,
        "POST",
        "/api/v5/release",
        Some(json!({"guid": "web", "indexerId": indexer})),
    )
    .await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(
        state().await,
        "downloading",
        "the grab starts the download over"
    );
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    assert!(
        destination.exists(),
        "imported again: {}",
        destination.display()
    );
    assert!(
        episode_has_file(&app, show.series, 1, 3).await,
        "the episode has its file again"
    );
    assert_eq!(state().await, "imported", "the second import");
    assert_eq!(
        marks().len(),
        2,
        "marked again after the new import: {:?}",
        marks()
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn imports_are_named_by_the_naming_settings(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] = json!(
        "{Series Title} - S{season:00}E{episode:00} - {Episode Title} [{Quality Full}]{-Release Group}"
    );
    naming["seasonFolderFormat"] = json!("S{season:00}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 7)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    write_file(&folders.downloads.join(name).join("abc.mkv"), 2048);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 7),
            name,
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let placed: Vec<String> = std::fs::read_dir(folders.series.join("S01"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(placed.len(), 1, "{placed:?}");
    assert!(
        placed[0].starts_with("Possible Agents - S01E03 - ")
            && placed[0].ends_with(" [WEBDL-1080p]-GRP.mkv"),
        "{placed:?}"
    );
    assert!(episode_has_file(&app, show.series, 1, 3).await);
    let (relative, scene): (String, Option<String>) =
        sqlx::query_as("SELECT relative_path, scene_name FROM episode_files WHERE series_id = $1")
            .bind(show.series)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(relative, format!("S01/{}", placed[0]));
    assert_eq!(scene.as_deref(), Some(name), "the download's title");
    // The grab's indexer is kept on the file (D191).
    let indexer: Option<String> =
        sqlx::query_scalar("SELECT indexer FROM episode_files WHERE series_id = $1")
            .bind(show.series)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(indexer.as_deref(), Some("Jackett tracker"));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn files_are_previewed_and_renamed_to_the_naming_settings(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let _receiver = hear_everything(&app).await;
    let folders = import_folders(&pool, show.series).await;
    let old = "Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv";
    write_file(&folders.series.join(old), 1024);
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();

    // Renaming off: the scan's file keeps its own name, nothing to do.
    let none = send(
        &app,
        "GET",
        &format!("/api/v5/rename?seriesId={}", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/rename", none.status, &none.body);
    assert_eq!(none.body, json!([]));
    let missing = send(&app, "GET", "/api/v5/rename?seriesId=999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let empty = send(&app, "GET", "/api/v5/rename/bulk", None).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(empty.body["message"], "seriesIds must be provided");

    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] =
        json!("{Series Title} - S{season:00}E{episode:00}{ - Release Group}");
    naming["seasonFolderFormat"] = json!("S{season:00}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let new = "S01/Possible Agents - S01E03 - OLD.mkv";
    let previews = send(
        &app,
        "GET",
        &format!("/api/v5/rename?seriesId={}&seasonNumber=1", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/rename", previews.status, &previews.body);
    assert_eq!(previews.body[0]["existingPath"], old, "{}", previews.body);
    assert_eq!(previews.body[0]["newPath"], new);
    assert_eq!(previews.body[0]["episodeNumbers"], json!([3]));
    let bulk = send(
        &app,
        "GET",
        &format!(
            "/api/v5/rename/bulk?seriesIds={}&seriesIds=999",
            show.series
        ),
        None,
    )
    .await;
    spec.check("get", "/api/v5/rename/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body.as_array().unwrap().len(), 1);
    let other_season = send(
        &app,
        "GET",
        &format!("/api/v5/rename?seriesId={}&seasonNumber=2", show.series),
        None,
    )
    .await;
    assert_eq!(other_season.body, json!([]));

    let file_id = previews.body[0]["episodeFileId"].as_i64().unwrap();
    let result = denkeeper_server::import::rename::rename_series_files(
        &pool,
        show.series,
        Some(&[i32::try_from(file_id).unwrap()]),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.renamed, 1);
    assert!(folders.series.join(new).exists());
    assert!(
        !folders.series.join("Season 1").exists(),
        "the emptied folder is removed"
    );
    let relative: String =
        sqlx::query_scalar("SELECT relative_path FROM episode_files WHERE id = $1")
            .bind(i32::try_from(file_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(relative, new);
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=episodeFileRenamed",
            show.series
        ),
        None,
    )
    .await;
    assert_eq!(
        history.body[0]["data"]["relativePath"], new,
        "{}",
        history.body
    );
    assert_eq!(history.body[0]["data"]["sourceRelativePath"], old);
    let events: Vec<(String, Value)> = queued_notices(&pool).await;
    let (event, notice) = events.last().unwrap();
    assert_eq!(event, "Rename");
    assert_eq!(notice["files"][0]["previousRelativePath"], old);
    let again = send(
        &app,
        "GET",
        &format!("/api/v5/rename?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(again.body, json!([]), "nothing left to rename");
}

/// An upgrade named as the file it replaces: the old one goes to the
/// recycle bin rather than being overwritten (D179).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_upgrade_of_the_same_name_recycles_the_old_file(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] = json!("{Series Title} - S{season:00}E{episode:00}");
    naming["seasonFolderFormat"] = json!("Season {season}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let bin = folders.downloads.parent().unwrap().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let mut media = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    media["recycleBin"] = json!(bin.to_string_lossy());
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(media),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let named = folders.series.join("Season 1/Possible Agents - S01E03.mkv");
    write_file(&named, 1024);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1);

    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1, "an upgrade");
    write_file(&folders.downloads.join(format!("{name}.mkv")), 2048);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 6),
            &format!("{name}.mkv"),
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    assert_eq!(
        std::fs::metadata(&named).unwrap().len(),
        2048,
        "the new file is in place"
    );
    let recycled = bin.join("Possible Agents/Season 1/Possible Agents - S01E03.mkv");
    assert_eq!(
        std::fs::metadata(&recycled).map(|file| file.len()).ok(),
        Some(1024),
        "the old file is in the recycle bin"
    );
}

/// An import script asking for its file to be named (`RenameRequested`)
/// onto the file it upgrades: the old one is set aside and recycled, as
/// in any import (D181), not overwritten.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_scripts_rename_onto_the_upgraded_file_recycles_it(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] = json!("{Series Title} - S{season:00}E{episode:00}");
    naming["seasonFolderFormat"] = json!("Season {season}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("import.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\nplaced=\"$(dirname \"$2\")/scripted.mkv\"\n\
         mkdir -p \"$(dirname \"$2\")\" && cp \"$1\" \"$placed\"\n\
         echo \"[MediaFile] $placed\"\necho '[MoveStatus] RenameRequested'\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin = folders.downloads.parent().unwrap().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let mut media = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    media["recycleBin"] = json!(bin.to_string_lossy());
    media["useScriptImport"] = json!(true);
    media["scriptImportPath"] = json!(script.to_string_lossy());
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(media),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let named = folders.series.join("Season 1/Possible Agents - S01E03.mkv");
    write_file(&named, 1024);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1);

    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1, "an upgrade");
    write_file(&folders.downloads.join(format!("{name}.mkv")), 2048);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 6),
            &format!("{name}.mkv"),
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    assert_eq!(
        std::fs::metadata(&named).unwrap().len(),
        2048,
        "the script's file took the name"
    );
    assert!(
        !folders.series.join("Season 1/scripted.mkv").exists(),
        "the script's name goes"
    );
    let recycled = bin.join("Possible Agents/Season 1/Possible Agents - S01E03.mkv");
    assert_eq!(
        std::fs::metadata(&recycled).map(|file| file.len()).ok(),
        Some(1024),
        "the old file is in the recycle bin"
    );
}

/// Upstream's `MediaFileDeletionService` on an upgrade's
/// `EpisodeFileDeletedEvent` (D93): with "Delete Empty Folders" on, the
/// season folder the replaced file leaves empty goes as the import
/// finishes, not at the next scan.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_upgrade_removes_the_folder_its_old_file_left_empty(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    // The old file sits in a season folder named otherwise than the
    // naming settings name it ("Season {season}").
    let old_folder = folders.series.join("Season 01");
    let old = old_folder.join("Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv");
    write_file(&old, 1024);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the old file is the episode's");
    let mut media = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    media["deleteEmptyFolders"] = json!(true);
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(media),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1, "an upgrade");
    write_file(&folders.downloads.join(format!("{name}.mkv")), 2048);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 6),
            &format!("{name}.mkv"),
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    assert!(
        folders.series.join(format!("Season 1/{name}.mkv")).exists(),
        "the new file is in its season folder"
    );
    assert!(!old.exists(), "the replaced file is gone");
    assert!(
        !old_folder.exists(),
        "the season folder the replaced file left empty goes with it"
    );
    assert!(folders.series.is_dir(), "the series folder stays");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_disk_scan_finds_files_and_an_import_upgrades_them(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let _receiver = hear_everything(&app).await;
    let folders = import_folders(&pool, show.series).await;
    // Upgrades on, up to Bluray-1080p.
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let old = folders
        .series
        .join("Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv");
    write_file(&old, 1024);
    // S01E01 and S01E02 swap places in the DVD order, so a file for either
    // is left for review (D14); the scan test uses an episode every order
    // agrees on.
    write_file(
        &folders
            .series
            .join("Season 2/Possible.Agents.S02E01.720p.HDTV.x264-OLD.mkv"),
        1024,
    );
    write_file(&folders.series.join("Season 1/notes.mkv"), 10);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(
        (scanned.added, scanned.removed, scanned.unmatched),
        (2, 0, 1)
    );
    assert!(episode_has_file(&app, show.series, 1, 3).await);

    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "an upgrade over HDTV"
    );
    write_file(&folders.downloads.join(format!("{name}.mkv")), 2048);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 6),
            &format!("{name}.mkv"),
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    assert!(!old.exists(), "the replaced file is deleted");
    assert!(
        folders.series.join(format!("Season 1/{name}.mkv")).exists(),
        "{:?}",
        std::fs::read_dir(folders.series.join("Season 1"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>()
    );
    let deleted = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=episodeFileDeleted",
            show.series
        ),
        None,
    )
    .await;
    assert_eq!(
        deleted.body[0]["data"]["reason"], "Upgrade",
        "{}",
        deleted.body
    );

    // A file removed by hand is found missing by the next scan.
    std::fs::remove_file(
        folders
            .series
            .join("Season 2/Possible.Agents.S02E01.720p.HDTV.x264-OLD.mkv"),
    )
    .unwrap();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!((scanned.added, scanned.removed), (0, 1));
    assert!(!episode_has_file(&app, show.series, 2, 1).await);
    // Sonarr's `HistoryService` writes its `episodeFileDeleted` row.
    let deleted = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=episodeFileDeleted",
            show.series
        ),
        None,
    )
    .await;
    let missing: Vec<&Value> = deleted
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["data"]["reason"] == "MissingFromDisk")
        .collect();
    assert_eq!(missing.len(), 1, "one row for S02E01: {}", deleted.body);
    assert!(
        missing[0]["sourceTitle"]
            .as_str()
            .unwrap()
            .ends_with("Season 2/Possible.Agents.S02E01.720p.HDTV.x264-OLD.mkv"),
        "the full path: {}",
        missing[0]
    );

    let notices = queued_notices(&pool).await;
    let deletes: Vec<(String, Value, Value)> = notices
        .iter()
        .filter(|(event, _)| event.starts_with("EpisodeFileDelete"))
        .map(|(event, notice)| {
            (
                event.clone(),
                notice["deleteReason"].clone(),
                notice["file"]["relativePath"].clone(),
            )
        })
        .collect();
    assert_eq!(
        deletes,
        [
            (
                "EpisodeFileDeleteForUpgrade".to_owned(),
                json!("Upgrade"),
                json!("Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv")
            ),
            (
                "EpisodeFileDelete".to_owned(),
                json!("MissingFromDisk"),
                json!("Season 2/Possible.Agents.S02E01.720p.HDTV.x264-OLD.mkv")
            ),
        ]
    );
    let upgrade = notices
        .iter()
        .find(|(event, _)| event == "Download")
        .unwrap();
    assert_eq!(upgrade.1["replacedFiles"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_pack_missing_an_episode_leaves_the_queue_once_nothing_needs_the_user(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let _receiver = hear_everything(&app).await;
    let folders = import_folders(&pool, show.series).await;
    let name = "Possible.Agents.S02.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("pack", name, 7)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "the pack is grabbed"
    );
    let pack = folders.downloads.join(name);
    write_file(
        &pack.join("Possible.Agents.S02E01.1080p.WEB-DL-GRP.mkv"),
        2048,
    );
    write_file(&pack.join("bonus.mkv"), 2048);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 7),
            name,
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    assert_eq!(item["trackedDownloadState"], "importBlocked", "{item}");
    assert_eq!(item["statusMessages"][0]["title"], "bonus.mkv");
    assert_eq!(
        item["statusMessages"][0]["messages"][0],
        "Single episode file contains all episodes in seasons. Review file name or manually import",
        "an unparseable file takes the pack's title, as upstream"
    );
    assert!(
        episode_has_file(&app, show.series, 2, 1).await,
        "the good file is in"
    );
    // Blocked: connections hear it once, however many polls follow.
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let manual: Vec<Value> = queued_notices(&pool)
        .await
        .into_iter()
        .filter(|(event, _)| event == "ManualInteractionRequired")
        .map(|(_, notice)| notice)
        .collect();
    assert_eq!(manual.len(), 1);
    assert_eq!(manual[0]["downloadTitle"], name);
    assert_eq!(manual[0]["downloadStatus"], "Warning");
    assert_eq!(manual[0]["statusMessages"][0]["title"], "bonus.mkv");
    assert_eq!(manual[0]["series"]["title"], "Possible Agents");

    // The user deals with the odd file; S02E02 was never in the pack, which
    // doesn't keep the download in the queue (D8).
    std::fs::remove_file(pack.join("bonus.mkv")).unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
    assert!(
        !episode_has_file(&app, show.series, 2, 2).await,
        "S02E02 stays missing"
    );
    let imports: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history WHERE event_type = 'downloadFolderImported'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(imports, 1, "nothing imported twice");
}

/// A UI page with external sign-in (no session needed) and a same-origin
/// header: the activity pages over the downloads these tests make.
async fn ui_page(
    app: &Router,
    method: &str,
    uri: &str,
    form: Option<&str>,
) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "sonarr.test")
        .header(header::ORIGIN, "http://sonarr.test");
    let body = match form {
        Some(form) => {
            request = request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            Body::from(form.to_owned())
        }
        None => Body::empty(),
    };
    // Through the Unix socket, as nginx sends it: the tests sign in with
    // the External method, which only a trusted proxy's requests get.
    let mut request = request.body(body).unwrap();
    request.extensions_mut().insert(axum::extract::ConnectInfo(
        denkeeper_server::client_info::Peer::Unix,
    ));
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), 1 << 22).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_activity_pages_show_and_act_on_downloads(pool: PgPool) {
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    denkeeper_db::host_settings::api_key(&pool).await.unwrap();
    denkeeper_db::auth::set_auth_settings(
        &pool,
        &denkeeper_db::auth::AuthSettings {
            method: "external".to_owned(),
            required: "enabled".to_owned(),
        },
    )
    .await
    .unwrap();
    let (status, page) = ui_page(&app, "GET", "/activity/queue", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("Queue is empty"), "{page}");

    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 5)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    transmission.with(|state| {
        state.torrents = vec![torrent(&format!("{:040x}", 5), name, "tv-sonarr", 400)];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();

    let (_, page) = ui_page(&app, "GET", "/activity/queue", None).await;
    for text in [
        name,
        r#"href="/series/possible-agents""#,
        "1x03",
        "WEBDL-1080p",
        "Downloading",
        "60%",
        r#"data-live="queue""#,
    ] {
        assert!(page.contains(text), "{text}: {page}");
    }
    let (_, page) = ui_page(&app, "GET", "/activity/history", None).await;
    assert!(page.contains("Grabbed") && page.contains(name), "{page}");

    // Remove and blocklist from the queue's menu.
    let id: i32 = sqlx::query_scalar("SELECT id FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, _) = ui_page(
        &app,
        "POST",
        &format!("/activity/queue/{id}/remove"),
        Some("removalMethod=removeFromClient&blocklistMethod=blocklistOnly"),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (status, _) = ui_page(
        &app,
        "POST",
        &format!("/activity/queue/{id}/remove"),
        Some("removalMethod=removeFromClient&blocklistMethod=sometimes"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "only upstream's choices");
    assert_eq!(
        transmission.calls("torrent-remove").len(),
        1,
        "removed from the client"
    );
    let (_, page) = ui_page(&app, "GET", "/activity/queue", None).await;
    assert!(page.contains("Queue is empty"), "{page}");
    let (_, page) = ui_page(&app, "GET", "/activity/blocklist", None).await;
    assert!(page.contains(name) && page.contains("/clear"), "{page}");
    let blocked: i32 = sqlx::query_scalar("SELECT id FROM blocklist")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, _) = ui_page(
        &app,
        "POST",
        &format!("/activity/blocklist/{blocked}/remove"),
        Some(""),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (_, page) = ui_page(&app, "GET", "/activity/blocklist", None).await;
    assert!(page.contains("Blocklist is empty"), "{page}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn wanted_lists_match_the_spec(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());

    // Missing: aired, monitored, without a file; oldest first. E01 has the
    // fixture's file; the special airs with S01E01.
    let missing = send(
        &app,
        "GET",
        "/api/v5/wanted/missing?pageSize=10&includeSubresources=series",
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/wanted/missing",
        missing.status,
        &missing.body,
    );
    let numbers = |body: &Value| -> Vec<(i64, i64)> {
        body["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|episode| {
                (
                    episode["seasonNumber"].as_i64().unwrap(),
                    episode["episodeNumber"].as_i64().unwrap(),
                )
            })
            .collect()
    };
    // Air dates: the special and S01E01 to E03 in January 2003 (the
    // special and E01 on the 11th), season 2 in February.
    assert_eq!(
        numbers(&missing.body),
        [(0, 1), (1, 2), (1, 3), (2, 1), (2, 2)],
        "E01 has a file; oldest first: {}",
        missing.body
    );
    assert_eq!(missing.body["totalRecords"], 5);
    assert_eq!(
        missing.body["records"][0]["series"]["title"],
        "Possible Agents"
    );
    assert_eq!(missing.body["sortKey"], "episodes.airDateUtc");
    let no_specials = send(
        &app,
        "GET",
        "/api/v5/wanted/missing?includeSpecials=false",
        None,
    )
    .await;
    assert!(
        numbers(&no_specials.body)
            .iter()
            .all(|(season, _)| *season > 0)
    );
    let paged = send(
        &app,
        "GET",
        "/api/v5/wanted/missing?pageSize=1&page=2&sortDirection=descending",
        None,
    )
    .await;
    assert_eq!(numbers(&paged.body), [(2, 1)], "newest first, second page");
    assert_eq!(paged.body["totalRecords"], missing.body["totalRecords"]);
    assert!(
        paged.body["records"][0].get("series").is_none(),
        "series only when asked"
    );

    let past_the_end = send(
        &app,
        "GET",
        "/api/v5/wanted/missing?pageSize=10&page=9",
        None,
    )
    .await;
    assert_eq!(numbers(&past_the_end.body), []);
    assert_eq!(
        past_the_end.body["totalRecords"], missing.body["totalRecords"],
        "a page past the end still reports the total"
    );
    for key in ["episodes.lastSearchTime", "series.sortTitle"] {
        let sorted = send(
            &app,
            "GET",
            &format!("/api/v5/wanted/missing?sortKey={key}&sortDirection=descending"),
            None,
        )
        .await;
        assert_eq!(sorted.body["sortKey"], key);
        assert_eq!(sorted.body["totalRecords"], missing.body["totalRecords"]);
    }
    // One series, no searches yet: both orders fall back to newest first
    // (by air time, then id).
    let by_title = send(
        &app,
        "GET",
        "/api/v5/wanted/missing?sortKey=series.sortTitle&sortDirection=descending",
        None,
    )
    .await;
    assert_eq!(
        numbers(&by_title.body),
        [(2, 2), (2, 1), (1, 3), (1, 2), (0, 1)]
    );

    // Unmonitoring the series moves its episodes to `monitored=false`.
    sqlx::query("UPDATE series SET monitored = false WHERE id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let now_missing = send(&app, "GET", "/api/v5/wanted/missing", None).await;
    assert_eq!(now_missing.body["totalRecords"], 0);
    let unmonitored = send(&app, "GET", "/api/v5/wanted/missing?monitored=false", None).await;
    assert_eq!(
        unmonitored.body["totalRecords"],
        missing.body["totalRecords"]
    );
    sqlx::query("UPDATE series SET monitored = true WHERE id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();

    // Cutoff unmet: E01's HDTV-720p under a Bluray-1080p cutoff.
    let empty = send(&app, "GET", "/api/v5/wanted/cutoff", None).await;
    assert_eq!(
        empty.body["totalRecords"], 0,
        "an unreadable quality isn't listed"
    );
    sqlx::query("UPDATE episode_files SET quality = $2 WHERE id = $1")
        .bind(show.file)
        .bind(json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let cutoff = send(
        &app,
        "GET",
        "/api/v5/wanted/cutoff?includeSubresources=series",
        None,
    )
    .await;
    assert_eq!(cutoff.status, StatusCode::OK);
    spec.check("get", "/api/v5/wanted/cutoff", cutoff.status, &cutoff.body);
    assert_eq!(numbers(&cutoff.body), [(1, 1)], "{}", cutoff.body);
    assert_eq!(cutoff.body["records"][0]["hasFile"], true);
    let cutoff_past_the_end = send(&app, "GET", "/api/v5/wanted/cutoff?page=5", None).await;
    assert_eq!(numbers(&cutoff_past_the_end.body), []);
    assert_eq!(cutoff_past_the_end.body["totalRecords"], 1);
    let other_quality = send(&app, "GET", "/api/v5/wanted/cutoff?quality=3", None).await;
    assert_eq!(other_quality.body["totalRecords"], 0);
    sqlx::query("UPDATE quality_profiles SET cutoff = 4 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let met = send(&app, "GET", "/api/v5/wanted/cutoff", None).await;
    assert_eq!(met.body["totalRecords"], 0, "at the cutoff is met");

    let one = send(
        &app,
        "GET",
        &format!("/api/v5/wanted/missing/{}", show.first),
        None,
    )
    .await;
    assert_eq!(one.status, StatusCode::OK);
    spec.check("get", "/api/v5/wanted/missing/{id}", one.status, &one.body);
    assert_eq!(one.body["id"], show.first);
    let none = send(&app, "GET", "/api/v5/wanted/cutoff/999999", None).await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);
}

/// Upstream's `seriesTags` keeps the series carrying any of the tags
/// (`EpisodeRepository.BuildSeriesTagsWhereClause`), on both lists.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn wanted_lists_filter_by_series_tags(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let tagged: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('kept') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let other: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('other') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO series_tags (series_id, tag_id) VALUES ($1, $2)")
        .bind(show.series)
        .bind(tagged)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE episode_files SET quality = $2 WHERE id = $1")
        .bind(show.file)
        .bind(json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone());

    for (list, all) in [("missing", 5), ("cutoff", 1)] {
        let path = format!("/api/v5/wanted/{list}");
        let unfiltered = send(&app, "GET", &path, None).await;
        assert_eq!(
            unfiltered.body["totalRecords"], all,
            "{list} without seriesTags: {}",
            unfiltered.body
        );
        let kept = send(&app, "GET", &format!("{path}?seriesTags={tagged}"), None).await;
        assert_eq!(kept.status, StatusCode::OK, "{list}: {}", kept.body);
        spec.check("get", &path, kept.status, &kept.body);
        assert_eq!(
            kept.body["totalRecords"], all,
            "{list}: the series carries the tag: {}",
            kept.body
        );
        let either = send(
            &app,
            "GET",
            &format!("{path}?seriesTags={other}&seriesTags={tagged}"),
            None,
        )
        .await;
        assert_eq!(
            either.body["totalRecords"], all,
            "{list}: any of the tags is enough: {}",
            either.body
        );
        let dropped = send(&app, "GET", &format!("{path}?seriesTags={other}"), None).await;
        assert_eq!(
            dropped.body["totalRecords"], 0,
            "{list}: the series lacks the tag: {}",
            dropped.body
        );
        assert_eq!(
            dropped.body["records"],
            json!([]),
            "{list}: no records without the tag"
        );
    }
}

/// A form body from pairs, URL-encoded.
fn form_body(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| {
            let encode = |text: &str| -> String {
                text.bytes()
                    .map(|byte| match byte {
                        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                            char::from(byte).to_string()
                        }
                        _ => format!("%{byte:02X}"),
                    })
                    .collect()
            };
            format!("{}={}", encode(key), encode(value))
        })
        .collect::<Vec<_>>()
        .join("&")
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn provider_settings_pages_add_test_edit_and_remove(pool: PgPool) {
    let transmission = transmission_support::FakeTransmission::start().await;
    let fake = indexer_support::FakeIndexer::start().await;
    // Saving tests the indexer, which reads a feed.
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item("one", "Some.Show.S01E01.720p.HDTV-GRP", 1)]);
    });
    let app = app(pool.clone());
    denkeeper_db::host_settings::api_key(&pool).await.unwrap();
    denkeeper_db::auth::set_auth_settings(
        &pool,
        &denkeeper_db::auth::AuthSettings {
            method: "external".to_owned(),
            required: "enabled".to_owned(),
        },
    )
    .await
    .unwrap();

    // The add form comes from the schema's field list.
    let (_, page) = ui_page(&app, "GET", "/settings/downloadclients", None).await;
    assert!(page.contains("new?implementation=Transmission"), "{page}");
    let (status, page) = ui_page(
        &app,
        "GET",
        "/settings/downloadclients/new?implementation=Transmission",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for text in [
        r#"name="field.host""#,
        r#"name="field.port""#,
        r#"name="field.password""#,
        r#"name="enable" value="on" checked"#,
        "Older Priority",
    ] {
        assert!(page.contains(text), "{text}: {page}");
    }

    // Test, then save.
    let port = transmission.port.to_string();
    let client_form = |intent: &'static str, id: &'static str, name: &'static str| {
        form_body(&[
            ("id", id),
            ("implementation", "Transmission"),
            ("name", name),
            ("enable", "on"),
            ("removeCompletedDownloads", "on"),
            ("field.host", "127.0.0.1"),
            ("field.port", &port),
            ("field.urlBase", "/transmission/"),
            ("field.username", "admin"),
            ("field.password", ""),
            ("field.tvCategory", "tv-sonarr"),
            ("field.recentTvPriority", "0"),
            ("field.olderTvPriority", "1"),
            ("priority", "1"),
            ("intent", intent),
        ])
    };
    let (status, page) = ui_page(
        &app,
        "POST",
        "/settings/downloadclients/save",
        Some(&client_form("test", "0", "Transmission")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert!(page.contains("Test passed."), "{page}");
    let (status, _) = ui_page(
        &app,
        "POST",
        "/settings/downloadclients/save",
        Some(&client_form("save", "0", "Transmission")),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let clients = send(&app, "GET", "/api/v5/downloadclient", None).await;
    let client = &clients.body[0];
    assert_eq!(
        (
            client["enable"].clone(),
            client["removeFailedDownloads"].clone()
        ),
        (json!(true), json!(false))
    );
    let older = client["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "olderTvPriority")
        .unwrap();
    assert_eq!(older["value"], 1, "selects become numbers");
    let id = client["id"].as_i64().unwrap().to_string();

    // A refused save shows the API's messages and keeps the form.
    let bad = form_body(&[
        ("id", "0"),
        ("implementation", "Transmission"),
        ("name", "Broken"),
        ("enable", "on"),
        ("field.host", ""),
        ("field.port", "0"),
        ("intent", "save"),
    ]);
    let (status, page) = ui_page(&app, "POST", "/settings/downloadclients/save", Some(&bad)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{page}");
    assert!(
        page.contains("alert danger") && page.contains(r#"value="Broken""#),
        "{page}"
    );

    // Indexer: categories as a list, the API key masked and kept.
    let indexer = form_body(&[
        ("id", "0"),
        ("implementation", "Torznab"),
        ("name", "Jackett tracker"),
        ("enableRss", "on"),
        ("enableAutomaticSearch", "on"),
        ("field.baseUrl", &fake.base_url()),
        ("field.apiPath", "/api"),
        ("field.apiKey", "jackett-key"),
        ("field.categories", "5000, 5040"),
        ("field.minimumSeeders", "1"),
        ("downloadClientId", &id),
        ("priority", "25"),
        ("intent", "save"),
    ]);
    let (status, page) = ui_page(&app, "POST", "/settings/indexers/save", Some(&indexer)).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "{page}");
    let stored = send(&app, "GET", "/api/v5/indexer", None).await.body[0].clone();
    let field = |name: &str| {
        stored["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .unwrap()["value"]
            .clone()
    };
    assert_eq!(field("categories"), json!([5000, 5040]));
    assert_eq!(stored["enableInteractiveSearch"], false);
    assert_eq!(stored["downloadClientId"].as_i64().unwrap().to_string(), id);
    let indexer_id = stored["id"].as_i64().unwrap();
    let (_, page) = ui_page(
        &app,
        "GET",
        &format!("/settings/indexers/{indexer_id}"),
        None,
    )
    .await;
    assert!(
        page.contains(r#"type="password" name="field.apiKey" value="********""#),
        "{page}"
    );
    assert!(
        !page.contains("jackett-key"),
        "the key never reaches the page"
    );
    let renamed = form_body(&[
        ("id", &indexer_id.to_string()),
        ("implementation", "Torznab"),
        ("name", "Renamed"),
        ("enableRss", "on"),
        ("field.baseUrl", &fake.base_url()),
        ("field.apiPath", "/api"),
        ("field.apiKey", "********"),
        ("field.categories", "5000"),
        ("priority", "25"),
        ("intent", "save"),
    ]);
    let (status, page) = ui_page(&app, "POST", "/settings/indexers/save", Some(&renamed)).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "{page}");
    let stored: (String, Value) = sqlx::query_as("SELECT name, settings FROM indexers")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored.0, "Renamed");
    assert_eq!(stored.1["apiKey"], "jackett-key", "the masked key was kept");

    // Remove both.
    let (status, _) = ui_page(
        &app,
        "POST",
        &format!("/settings/indexers/{indexer_id}/delete"),
        Some(""),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (status, _) = ui_page(
        &app,
        "POST",
        &format!("/settings/downloadclients/{id}/delete"),
        Some(""),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        send(&app, "GET", "/api/v5/indexer", None).await.body,
        json!([])
    );
    assert_eq!(
        send(&app, "GET", "/api/v5/downloadclient", None).await.body,
        json!([])
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn health_lists_failing_checks(pool: PgPool) {
    let spec = Spec::load();
    // The show's folder, /tv/Possible Agents, sits in /tv, which this
    // machine doesn't have.
    library_with_show(&pool).await;
    let app = app(pool.clone());
    let health = send(&app, "GET", "/api/v5/health", None).await;
    assert_eq!(health.status, StatusCode::OK);
    spec.check("get", "/api/v5/health", health.status, &health.body);
    let reasons: Vec<&str> = health
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["reason"].as_str().unwrap())
        .collect();
    assert_eq!(
        reasons,
        [
            "downloadClientCheckNoneAvailable",
            "indexerRssNoIndexersEnabled",
            "indexerSearchNoAutomatic",
            "rootFolderMissing"
        ],
        "{}",
        health.body
    );
    let missing = &health.body[3];
    assert_eq!(missing["source"], "RootFolderCheck");
    assert_eq!(missing["type"], "error");
    assert_eq!(missing["message"], "Missing root folder: /tv");
    assert_eq!(
        missing["wikiUrl"],
        "https://wiki.servarr.com/sonarr/system#missing-root-folder"
    );

    // Dismissed (D190): gone from the report until restored; a snooze
    // that has run out shows it again; the movies' report is its own.
    use denkeeper_db::health_dismissals as dismissals;
    let reasons = |app: Router| async move {
        let health = send(&app, "GET", "/api/v5/health", None).await;
        health
            .body
            .as_array()
            .unwrap()
            .iter()
            .map(|check| check["reason"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    dismissals::dismiss_health_issue(
        &pool,
        "series",
        "RootFolderCheck",
        "Missing root folder: /tv",
        None,
    )
    .await
    .unwrap();
    dismissals::dismiss_health_issue(&pool, "movies", "IndexerRssCheck", "anything", None)
        .await
        .unwrap();
    assert!(
        !reasons(app.clone())
            .await
            .contains(&"rootFolderMissing".to_owned())
    );
    assert_eq!(reasons(app.clone()).await.len(), 3, "the others stay");
    dismissals::dismiss_health_issue(
        &pool,
        "series",
        "RootFolderCheck",
        "Missing root folder: /tv",
        Some(chrono::Utc::now() - chrono::Duration::minutes(1)),
    )
    .await
    .unwrap();
    assert!(
        reasons(app.clone())
            .await
            .contains(&"rootFolderMissing".to_owned()),
        "the snooze ran out"
    );
    let left = dismissals::health_dismissals(&pool).await.unwrap();
    assert_eq!(left.len(), 1, "run-out snoozes are deleted");
    assert!(
        dismissals::restore_health_issue(&pool, left[0].id)
            .await
            .unwrap()
    );

    // A long message can be dismissed, once (D192: keyed on its hash);
    // pruning drops a dismissal for good, never a snooze.
    // Noise, which doesn't compress under the btree row limit.
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let noise: String = (0..1500)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            format!("{state:016x}")
        })
        .collect();
    let long = format!("Missing root folder: /{noise}");
    for _ in 0..2 {
        dismissals::dismiss_health_issue(&pool, "series", "RootFolderCheck", &long, None)
            .await
            .unwrap();
    }
    let kept = dismissals::health_dismissals(&pool).await.unwrap();
    assert_eq!(kept.len(), 1, "one row per issue");
    dismissals::dismiss_health_issue(
        &pool,
        "series",
        "RootFolderCheck",
        "Missing root folder: /tv",
        Some(chrono::Utc::now() + chrono::Duration::days(1)),
    )
    .await
    .unwrap();
    let ids: Vec<i32> = dismissals::health_dismissals(&pool)
        .await
        .unwrap()
        .iter()
        .map(|dismissal| dismissal.id)
        .collect();
    assert_eq!(
        dismissals::prune_health_dismissals(&pool, &ids)
            .await
            .unwrap(),
        1,
        "the snooze stays"
    );
    let snoozed = dismissals::health_dismissals(&pool).await.unwrap();
    assert_eq!(snoozed.len(), 1);
    assert!(
        dismissals::restore_health_issue(&pool, snoozed[0].id)
            .await
            .unwrap()
    );

    // A quiet source's start and end aren't announced.
    use denkeeper_server::notifications::health_announce;
    let issue = denkeeper_server::health::health_checks::HealthIssue {
        source: "RootFolderCheck",
        kind: denkeeper_server::health::health_checks::IssueKind::Error,
        reason: "rootFolderMissing",
        message: "Missing root folder: /tv".to_owned(),
        wiki_fragment: "#missing-root-folder",
        wiki_app: "sonarr",
    };
    let quiet = std::collections::HashSet::from(["RootFolderCheck".to_owned()]);
    assert_eq!(
        health_announce::announce(&pool, std::slice::from_ref(&issue), false, &quiet)
            .await
            .unwrap(),
        (0, 0)
    );
    assert_eq!(
        health_announce::announce(&pool, &[], false, &quiet)
            .await
            .unwrap(),
        (0, 0)
    );
    assert_eq!(
        health_announce::announce(&pool, &[issue], false, &Default::default())
            .await
            .unwrap(),
        (1, 0),
        "restored: announced again"
    );
}

/// The issue of `source` in a health report, if it is there.
fn health_issue<'body>(body: &'body Value, source: &str) -> Option<&'body Value> {
    body.as_array()?
        .iter()
        .find(|issue| issue["source"] == source)
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn health_checks_the_recycle_bin(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let disk = tempfile::tempdir().unwrap();
    let bin = disk.path().join("Recycle");
    let bin_path = bin.display().to_string();
    // A bin that went away after it was saved.
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"recycleBin": &bin_path}),
    )
    .await
    .unwrap();
    let health = send(&app, "GET", "/api/v5/health", None).await;
    spec.check("get", "/api/v5/health", health.status, &health.body);
    let issue = health_issue(&health.body, "RecyclingBinCheck")
        .unwrap_or_else(|| panic!("a missing bin isn't writable: {}", health.body));
    let message = format!(
        "Unable to write to configured recycling bin folder: {bin_path}. Ensure this path exists and is writable by the user running Denkeeper"
    );
    assert_eq!(issue["type"], "error", "{issue}");
    assert_eq!(issue["reason"], "recycleBinUnableToWrite", "{issue}");
    assert_eq!(issue["message"], message, "upstream's message");
    assert_eq!(
        issue["wikiUrl"], "https://wiki.servarr.com/sonarr/system#cannot-write-recycle-bin",
        "upstream's wiki link"
    );
    for (path, wiki) in [("/api/v3/health", "radarr"), ("/api/v1/health", "lidarr")] {
        let other = send(&app, "GET", path, None).await;
        let issue = health_issue(&other.body, "RecyclingBinCheck")
            .unwrap_or_else(|| panic!("{path}: {}", other.body));
        assert_eq!(
            issue["wikiUrl"],
            format!("https://wiki.servarr.com/{wiki}/system#cannot-write-recycle-bin"),
            "{path}: its own wiki"
        );
    }

    std::fs::create_dir(&bin).unwrap();
    let health = send(&app, "GET", "/api/v5/health", None).await;
    assert!(
        health_issue(&health.body, "RecyclingBinCheck").is_none(),
        "a writable bin is fine: {}",
        health.body
    );
    let probes: Vec<_> = std::fs::read_dir(&bin).unwrap().collect();
    assert!(probes.is_empty(), "the probe file is removed: {probes:?}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn health_warns_while_completed_download_handling_is_off(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let health = send(&app, "GET", "/api/v5/health", None).await;
    assert!(
        health_issue(&health.body, "ImportMechanismCheck").is_none(),
        "on by default: {}",
        health.body
    );
    let mut settings = send(&app, "GET", "/api/v5/settings/downloadclient", None)
        .await
        .body;
    settings["enableCompletedDownloadHandling"] = json!(false);
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/downloadclient/1",
        Some(settings),
    )
    .await;
    assert!(saved.status.is_success(), "{}", saved.body);
    let health = send(&app, "GET", "/api/v5/health", None).await;
    spec.check("get", "/api/v5/health", health.status, &health.body);
    let issue = health_issue(&health.body, "ImportMechanismCheck")
        .unwrap_or_else(|| panic!("turned off: {}", health.body));
    assert_eq!(issue["type"], "warning", "{issue}");
    assert_eq!(
        issue["reason"], "importMechanismHandlingDisabled",
        "upstream's reason: {issue}"
    );
    assert_eq!(
        issue["message"], "Enable Completed Download Handling",
        "upstream's message"
    );
    assert_eq!(
        issue["wikiUrl"],
        "https://wiki.servarr.com/sonarr/system#completed-download-handling-is-disabled",
        "upstream's wiki link"
    );
    for (path, wiki) in [("/api/v3/health", "radarr"), ("/api/v1/health", "lidarr")] {
        let other = send(&app, "GET", path, None).await;
        let issue = health_issue(&other.body, "ImportMechanismCheck")
            .unwrap_or_else(|| panic!("{path}: {}", other.body));
        assert_eq!(
            issue["wikiUrl"],
            format!(
                "https://wiki.servarr.com/{wiki}/system#completed-download-handling-is-disabled"
            ),
            "{path}: one setting for every library, each its own wiki"
        );
    }
}

/// A listener on a free local port, with the port.
async fn local_listener() -> (tokio::net::TcpListener, u16) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

/// General settings with an HTTP proxy at 127.0.0.1:`port` turned on.
fn local_proxy(port: u16) -> Value {
    json!({
        "proxyEnabled": true,
        "proxyType": "http",
        "proxyHostname": "127.0.0.1",
        "proxyPort": port
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn health_tests_the_proxy_the_settings_turn_on(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    // Saved straight to the table: the settings route would put the proxy
    // in use for every test in this process (D97). Each step names another
    // port, so no answer kept for earlier settings is read.
    let closed = local_listener().await.1;
    denkeeper_db::client_settings::save_general_settings(&pool, &local_proxy(closed))
        .await
        .unwrap();
    let health = send(&app, "GET", "/api/v5/health", None).await;
    spec.check("get", "/api/v5/health", health.status, &health.body);
    let issue = health_issue(&health.body, "ProxyCheck")
        .unwrap_or_else(|| panic!("nothing listens there: {}", health.body));
    assert_eq!(issue["type"], "error", "{issue}");
    assert_eq!(issue["reason"], "proxyFailed", "{issue}");
    assert_eq!(
        issue["message"],
        format!("Failed to test proxy: http://127.0.0.1:{closed}"),
        "upstream's message, with the proxy's address"
    );
    assert_eq!(
        issue["wikiUrl"], "https://wiki.servarr.com/sonarr/system#proxy-failed-test",
        "upstream's wiki link"
    );

    let (_listening, open) = local_listener().await;
    denkeeper_db::client_settings::save_general_settings(&pool, &local_proxy(open))
        .await
        .unwrap();
    for path in ["/api/v5/health", "/api/v3/health", "/api/v1/health"] {
        let health = send(&app, "GET", path, None).await;
        assert!(
            health_issue(&health.body, "ProxyCheck").is_none(),
            "{path}: the proxy answers: {}",
            health.body
        );
    }

    let mut off = local_proxy(closed);
    off["proxyEnabled"] = json!(false);
    denkeeper_db::client_settings::save_general_settings(&pool, &off)
        .await
        .unwrap();
    let health = send(&app, "GET", "/api/v5/health", None).await;
    assert!(
        health_issue(&health.body, "ProxyCheck").is_none(),
        "no proxy, nothing to test: {}",
        health.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn system_and_calendar_reads_match_the_spec(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());

    let status = send(&app, "GET", "/api/v5/system/status", None).await;
    assert_eq!(status.status, StatusCode::OK);
    spec.check("get", "/api/v5/system/status", status.status, &status.body);
    assert_eq!(status.body["appName"], "Sonarr");
    assert_eq!(status.body["databaseType"], "postgreSQL");
    assert_eq!(status.body["authentication"], "forms");
    assert!(status.body["migrationVersion"].as_i64().unwrap() >= 16);
    assert!(
        status.body["databaseVersion"]
            .as_str()
            .unwrap()
            .starts_with("19"),
        "{}",
        status.body
    );

    denkeeper_db::commands::ensure_scheduled_task(&pool, "RssSync", 15)
        .await
        .unwrap();
    sqlx::query("UPDATE scheduled_tasks SET last_start = '2026-01-01T00:00:00Z', last_execution = '2026-01-01T00:00:02.5Z'")
        .execute(&pool)
        .await
        .unwrap();
    let tasks = send(&app, "GET", "/api/v5/system/task", None).await;
    spec.check("get", "/api/v5/system/task", tasks.status, &tasks.body);
    let rss = &tasks.body[0];
    assert_eq!(
        (
            rss["name"].clone(),
            rss["taskName"].clone(),
            rss["interval"].clone()
        ),
        (json!("Rss Sync"), json!("RssSync"), json!(15))
    );
    assert_eq!(rss["lastDuration"], "00:00:02.5000000");
    assert_eq!(rss["nextExecution"], "2026-01-01T00:15:02.500Z");
    let one = send(
        &app,
        "GET",
        &format!("/api/v5/system/task/{}", rss["id"]),
        None,
    )
    .await;
    assert_eq!(one.body["taskName"], "RssSync");
    assert_eq!(
        send(&app, "GET", "/api/v5/system/task/999", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // January 2003: the special and S01E01 to E03 (see `tmdb_episode`).
    let calendar = send(
        &app,
        "GET",
        "/api/v5/calendar?start=2003-01-01&end=2003-01-31&includeSubresources=series",
        None,
    )
    .await;
    assert_eq!(calendar.status, StatusCode::OK);
    spec.check("get", "/api/v5/calendar", calendar.status, &calendar.body);
    let numbers: Vec<(i64, i64)> = calendar
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["seasonNumber"].as_i64().unwrap(),
                e["episodeNumber"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        numbers,
        [(0, 1), (1, 1), (1, 2), (1, 3)],
        "{}",
        calendar.body
    );
    assert_eq!(calendar.body[0]["series"]["title"], "Possible Agents");
    let no_specials = send(
        &app,
        "GET",
        "/api/v5/calendar?start=2003-01-01&end=2003-01-31&includeSpecials=false",
        None,
    )
    .await;
    assert_eq!(no_specials.body.as_array().unwrap().len(), 3);
    sqlx::query("UPDATE series SET monitored = false WHERE id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let monitored_only = send(
        &app,
        "GET",
        "/api/v5/calendar?start=2003-01-01&end=2003-01-31",
        None,
    )
    .await;
    assert_eq!(monitored_only.body, json!([]));
    let all = send(
        &app,
        "GET",
        "/api/v5/calendar?start=2003-01-01&end=2003-01-31&includeUnmonitored=true",
        None,
    )
    .await;
    assert_eq!(all.body.as_array().unwrap().len(), 4);
    let bad = send(&app, "GET", "/api/v5/calendar?start=yesterday", None).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let one = send(
        &app,
        "GET",
        &format!("/api/v5/calendar/{}", show.first),
        None,
    )
    .await;
    spec.check("get", "/api/v5/calendar/{id}", one.status, &one.body);
}

/// History stores a quality as its id and revision and rebuilds the JSON
/// from the `qualities` table (migration 23): that table must be upstream's
/// quality list exactly as `denkeeper_parser` serializes it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_qualities_table_is_upstreams(pool: PgPool) {
    let stored: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', id, 'name', name, 'source', source,
                                   'resolution', resolution)
         FROM qualities ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut expected: Vec<Value> = denkeeper_parser::quality::Quality::ALL
        .iter()
        .map(|quality| serde_json::to_value(quality).unwrap())
        .collect();
    expected.sort_by_key(|quality| quality["id"].as_i64());
    assert_eq!(stored, expected);
}

/// A quality model written to history reads back as the same JSON.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn history_keeps_a_quality_model_whole(pool: PgPool) {
    use denkeeper_parser::quality::{Quality, QualityModel, Revision};
    let show = library_with_show(&pool).await;
    let mut connection = pool.acquire().await.unwrap();
    let mut model = QualityModel::new(Quality::BLURAY_1080P_REMUX);
    model.revision = Revision {
        version: 2,
        real: 1,
        is_repack: true,
    };
    let quality = serde_json::to_value(model).unwrap();
    denkeeper_db::history::NewHistory {
        series_id: show.series,
        episode_ids: vec![show.first],
        source_title: "Kim.Possible.S01E01.REPACK.PROPER.1080p.Remux".to_owned(),
        quality: quality.clone(),
        languages: json!([]),
        event_type: HistoryEventType::Grabbed,
        download_id: Some("HASH".to_owned()),
        data: json!({}),
    }
    .insert(&mut connection)
    .await
    .unwrap();
    let read = denkeeper_db::history::grabbed_history(&pool, "HASH")
        .await
        .unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].quality, quality);
    assert_eq!(read[0].event_type, HistoryEventType::Grabbed, "the grab");
}

/// Grabs of the show and of a second series, for the paged history's
/// filters and sorts: `A` (SDTV, English) and `B` (Bluray-1080p, French)
/// of the show, then `C` (HDTV-720p, English) of "Another Show", which
/// sorts first by title. Returns the second series' id.
async fn history_of_two_series(pool: &PgPool, show: &Library) -> i32 {
    let mut connection = pool.acquire().await.unwrap();
    let other = library::insert_series(
        &mut connection,
        &NewSeries {
            title: "Another Show".to_owned(),
            sort_title: "another show".to_owned(),
            clean_title: "anothershow".to_owned(),
            title_slug: "another-show".to_owned(),
            path: "/tv/Another Show".to_owned(),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: SeriesType::Standard,
            quality_profile_id: 1,
            monitored: true,
            season_folder: true,
        },
    )
    .await
    .unwrap();
    let episode = library::NewEpisode::default();
    let other_episode = library::insert_episode(&mut connection, other, &episode)
        .await
        .unwrap();
    let rows = [
        (show.series, show.first, "A", 1, 1, "English"),
        (show.series, show.first, "B", 7, 2, "French"),
        (other, other_episode, "C", 4, 1, "English"),
    ];
    for (series_id, episode_id, title, quality, language, name) in rows {
        denkeeper_db::history::NewHistory {
            series_id,
            episode_ids: vec![episode_id],
            source_title: title.to_owned(),
            quality: json!({"quality": {"id": quality}, "revision": {"version": 1, "real": 0}}),
            languages: json!([{"id": language, "name": name}]),
            event_type: HistoryEventType::Grabbed,
            download_id: None,
            data: json!({}),
        }
        .insert(&mut connection)
        .await
        .unwrap();
    }
    other
}

/// The paged history's titles, in order, after checking the page against
/// the spec.
async fn history_titles(app: &Router, spec: &Spec, query: &str) -> (Vec<String>, Value) {
    let reply = send(app, "GET", &format!("/api/v5/history?{query}"), None).await;
    assert_eq!(reply.status, StatusCode::OK, "{query}: {}", reply.body);
    spec.check("get", "/api/v5/history", reply.status, &reply.body);
    let titles = reply.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["sourceTitle"].as_str().unwrap().to_owned())
        .collect();
    (titles, reply.body)
}

/// Upstream's `GetHistory`: `languages` and `quality` filter the paged
/// history (any of each), and `sortKey` sorts it by `date`,
/// `series.sortTitle` or `quality` (the quality's rank in the series'
/// profile).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn paged_history_filters_by_language_and_quality_and_sorts(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    history_of_two_series(&pool, &show).await;
    let app = app(pool.clone());

    let (titles, body) = history_titles(&app, spec, "").await;
    assert_eq!(titles, ["C", "B", "A"], "newest first");
    assert_eq!(body["sortKey"], "date");
    assert_eq!(body["totalRecords"], 3);

    let (titles, body) = history_titles(&app, spec, "languages=2").await;
    assert_eq!(titles, ["B"], "French only");
    assert_eq!(body["totalRecords"], 1);
    let (titles, body) = history_titles(&app, spec, "quality=1&quality=4").await;
    assert_eq!(titles, ["C", "A"], "SDTV or HDTV-720p");
    assert_eq!(body["totalRecords"], 2);
    let (titles, _) = history_titles(&app, spec, "languages=1&quality=4,7").await;
    assert_eq!(titles, ["C"], "English and HDTV-720p or Bluray-1080p");
    let (titles, body) = history_titles(
        &app,
        spec,
        "languages=1&sortDirection=ascending&pageSize=1&page=2",
    )
    .await;
    assert_eq!(titles, ["C"], "the second English row, oldest first");
    assert_eq!(body["totalRecords"], 2);

    let (titles, body) =
        history_titles(&app, spec, "sortKey=quality&sortDirection=descending").await;
    assert_eq!(titles, ["B", "C", "A"], "best quality in the profile first");
    assert_eq!(body["sortKey"], "quality");
    let (titles, _) = history_titles(&app, spec, "sortKey=QUALITY&sortDirection=ascending").await;
    assert_eq!(titles, ["A", "C", "B"], "the key's case is ignored");
    let (titles, body) = history_titles(
        &app,
        spec,
        "sortKey=quality&sortDirection=descending&pageSize=2&page=2",
    )
    .await;
    assert_eq!(titles, ["A"], "the sorted rows page");
    assert_eq!(body["totalRecords"], 3);

    let (titles, body) = history_titles(
        &app,
        spec,
        "sortKey=series.sortTitle&sortDirection=ascending",
    )
    .await;
    assert_eq!(
        titles,
        ["C", "A", "B"],
        "another show first, then the show's rows by date"
    );
    assert_eq!(body["sortKey"], "series.sortTitle");
    let (titles, body) = history_titles(&app, spec, "sortKey=unknown").await;
    assert_eq!(titles, ["C", "B", "A"], "an unknown key sorts by date");
    assert_eq!(body["sortKey"], "date");
}

/// Upstream's `MapToResource`: `qualityCutoffNotMet` is the series'
/// profile's `QualityCutoffNotMet` for the recorded quality.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn history_says_whether_a_quality_is_below_the_cutoff(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    history_of_two_series(&pool, &show).await;
    let app = app(pool.clone());
    let below = |body: &Value| -> Vec<(String, bool)> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|record| {
                (
                    record["sourceTitle"].as_str().unwrap().to_owned(),
                    record["qualityCutoffNotMet"].as_bool().unwrap(),
                )
            })
            .collect()
    };

    // "Any" doesn't upgrade: its first allowed quality, SDTV, is the
    // cutoff, which every row meets.
    let (_, body) = history_titles(&app, spec, "").await;
    assert_eq!(
        below(&body["records"]),
        [
            ("C".to_owned(), false),
            ("B".to_owned(), false),
            ("A".to_owned(), false)
        ]
    );

    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 4 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let (_, body) = history_titles(&app, spec, "").await;
    assert_eq!(
        below(&body["records"]),
        [
            ("C".to_owned(), false),
            ("B".to_owned(), false),
            ("A".to_owned(), true)
        ],
        "only SDTV is below HDTV-720p"
    );
    let series = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/history/series", series.status, &series.body);
    assert_eq!(
        below(&series.body),
        [("B".to_owned(), false), ("A".to_owned(), true)],
        "the series' history too"
    );
}

/// Upstream's `GetSeasonHistory`: the series' rows of one season's
/// episodes, newest first, by event type, with the series and episodes
/// when asked.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn season_history_is_one_seasons_rows(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let rows = [
        ("one-grab", 1, 1, HistoryEventType::Grabbed),
        ("one-failed", 1, 2, HistoryEventType::DownloadFailed),
        ("two", 2, 1, HistoryEventType::Grabbed),
        ("special", 0, 1, HistoryEventType::Grabbed),
    ];
    for (title, season, number, event_type) in rows {
        let episode = episode_id(&app, show.series, season, number).await;
        let mut connection = pool.acquire().await.unwrap();
        denkeeper_db::history::NewHistory {
            series_id: show.series,
            episode_ids: vec![i32::try_from(episode).unwrap()],
            source_title: title.to_owned(),
            quality: json!({"quality": {"id": 1}, "revision": {"version": 1, "real": 0}}),
            languages: json!([]),
            event_type,
            download_id: None,
            data: json!({}),
        }
        .insert(&mut connection)
        .await
        .unwrap();
    }
    let season = |query: String| {
        let app = app.clone();
        async move {
            send(
                &app,
                "GET",
                &format!("/api/v5/history/season?{query}"),
                None,
            )
            .await
        }
    };
    let titles = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|row| row["sourceTitle"].as_str().unwrap().to_owned())
            .collect()
    };
    let series = show.series;

    let one = season(format!("seriesId={series}&seasonNumber=1")).await;
    assert_eq!(one.status, StatusCode::OK, "{}", one.body);
    spec.check("get", "/api/v5/history/season", one.status, &one.body);
    assert_eq!(
        titles(&one.body),
        ["one-failed", "one-grab"],
        "newest first"
    );
    assert!(
        one.body[0].get("series").is_none() && one.body[0].get("episode").is_none(),
        "no subresources unasked: {}",
        one.body
    );

    let grabs = season(format!(
        "seriesId={series}&seasonNumber=1&eventType=grabbed"
    ))
    .await;
    assert_eq!(titles(&grabs.body), ["one-grab"], "{}", grabs.body);

    let two = season(format!(
        "seriesId={series}&seasonNumber=2&includeSubresources=episode&includeSubresources=series"
    ))
    .await;
    spec.check("get", "/api/v5/history/season", two.status, &two.body);
    assert_eq!(titles(&two.body), ["two"], "{}", two.body);
    assert_eq!(two.body[0]["episode"]["seasonNumber"], 2, "{}", two.body);
    assert_eq!(two.body[0]["series"]["id"], series, "{}", two.body);

    let specials = season(format!("seriesId={series}")).await;
    assert_eq!(
        titles(&specials.body),
        ["special"],
        "no seasonNumber is season 0, as upstream binds it"
    );
    let empty = season(format!("seriesId={series}&seasonNumber=7")).await;
    assert_eq!(empty.status, StatusCode::OK, "{}", empty.body);
    assert_eq!(empty.body, json!([]), "a season of no episodes");
    let missing = season("seriesId=999&seasonNumber=1".to_owned()).await;
    assert_eq!(
        missing.status,
        StatusCode::NOT_FOUND,
        "upstream's GetSeries of a series that doesn't exist"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_poll_stores_client_folders_for_the_health_checks(pool: PgPool) {
    library_with_show(&pool).await;
    let app = app(pool.clone());
    let fake = transmission_support::FakeTransmission::start().await;
    // Transmission 3: the category is a subfolder of the download folder,
    // and the incomplete folder sits inside it.
    fake.with(|fake| {
        fake.version = "3.00".to_owned();
        fake.config.insert(
            "incomplete-dir".to_owned(),
            json!("C:/Downloads/Finished/transmission/tv-sonarr/.incomplete"),
        );
        fake.config
            .insert("incomplete-dir-enabled".to_owned(), json!(true));
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(fake.port, "")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);

    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let stored: Value = sqlx::query_scalar("SELECT folders FROM download_clients")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        stored,
        json!({
            "completed": "C:/Downloads/Finished/transmission/tv-sonarr",
            "incomplete": "C:/Downloads/Finished/transmission/tv-sonarr/.incomplete",
            "foreign": []
        })
    );
    let health = send(&app, "GET", "/api/v5/health", None).await;
    let incomplete = health
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["source"] == "DownloadClientIncompleteFolderCheck")
        .unwrap_or_else(|| panic!("{}", health.body));
    assert_eq!(incomplete["reason"], "downloadClientRootFolder");
    assert_eq!(incomplete["type"], "warning");

    // The next poll within 15 minutes leaves the stored folders alone.
    let checked = || async {
        sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(
            "SELECT folders_checked_at FROM download_clients",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let first = checked().await;
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    assert_eq!(checked().await, first);
}

fn discord_connection(url: &str) -> Value {
    json!({
        "name": "Discord",
        "implementation": "Discord",
        "configContract": "DiscordSettings",
        "onGrab": true,
        "onDownload": true,
        "onHealthIssue": true,
        "includeHealthWarnings": true,
        "tags": [],
        "fields": [
            {"name": "webHookUrl", "value": url},
            {"name": "username", "value": "Sonarr"}
        ]
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn kodi_metadata_starts_off_and_can_be_turned_on(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());

    let schema = send(&app, "GET", "/api/v5/metadata/schema", None).await;
    spec.check(
        "get",
        "/api/v5/metadata/schema",
        schema.status,
        &schema.body,
    );
    assert_eq!(schema.body[0]["implementation"], "XbmcMetadata");
    assert_eq!(schema.body[0]["enable"], false);

    // As upstream, the definition exists from the start, turned off.
    let listed = send(&app, "GET", "/api/v5/metadata", None).await;
    spec.check("get", "/api/v5/metadata", listed.status, &listed.body);
    let kodi = listed.body[0].clone();
    assert_eq!(kodi["name"], "Kodi (XBMC) / Emby");
    assert_eq!(kodi["enable"], false);
    let field = |body: &Value, name: &str| {
        body["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["name"] == name)
            .map(|field| field["value"].clone())
    };
    assert_eq!(field(&kodi, "seriesMetadata"), Some(json!(true)));
    assert_eq!(field(&kodi, "episodeImageThumb"), Some(json!(false)));

    let id = kodi["id"].as_i64().unwrap();
    let mut changed = kodi.clone();
    changed["enable"] = json!(true);
    for field in changed["fields"].as_array_mut().unwrap() {
        if field["name"] == "seriesMetadataUrl" {
            field["value"] = json!(true);
        }
    }
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v5/metadata/{id}"),
        Some(changed),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/metadata/{id}",
        updated.status,
        &updated.body,
    );
    let one = send(&app, "GET", &format!("/api/v5/metadata/{id}"), None).await;
    spec.check("get", "/api/v5/metadata/{id}", one.status, &one.body);
    assert_eq!(one.body["enable"], true);
    assert_eq!(field(&one.body, "seriesMetadataUrl"), Some(json!(true)));

    let tested = send(
        &app,
        "POST",
        "/api/v5/metadata/test",
        Some(one.body.clone()),
    )
    .await;
    assert_eq!(tested.status, StatusCode::NO_CONTENT, "{}", tested.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn connections_are_validated_tested_and_saved(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let receiver = receiver_support::FakeReceiver::start().await;

    let schema = send(&app, "GET", "/api/v5/connection/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/connection/schema",
        schema.status,
        &schema.body,
    );
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Discord", "MediaBrowser", "Telegram", "Webhook"]);
    assert_eq!(schema.body[0]["supportsOnGrab"], true);
    assert_eq!(schema.body[0]["onGrab"], false, "templates start off");
    assert!(
        schema.body[0].get("protocol").is_none(),
        "{}",
        schema.body[0]
    );

    let reply = send(
        &app,
        "POST",
        "/api/v5/connection",
        Some(discord_connection("not a url")),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(reply.body[0]["propertyName"], "WebHookUrl");
    assert_eq!(reply.body[0]["errorMessage"], "Invalid Url: 'not a url'");
    assert!(receiver.received().is_empty());

    // Saving tests it: one message reaches the channel.
    let url = receiver.url("/api/webhooks/1/token");
    let created = send(
        &app,
        "POST",
        "/api/v5/connection",
        Some(discord_connection(&url)),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v5/connection", created.status, &created.body);
    assert_eq!(receiver.received().len(), 1);
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(created.body["onGrab"], true);
    assert_eq!(created.body["onRename"], false);
    assert_eq!(created.body["includeHealthWarnings"], true);

    let listed = send(&app, "GET", "/api/v5/connection", None).await;
    spec.check("get", "/api/v5/connection", listed.status, &listed.body);
    assert_eq!(listed.body[0]["name"], "Discord");

    let mut changed = created.body.clone();
    changed["onGrab"] = json!(false);
    changed["onSeriesAdd"] = json!(true);
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v5/connection/{id}"),
        Some(changed),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/connection/{id}",
        updated.status,
        &updated.body,
    );
    let one = send(&app, "GET", &format!("/api/v5/connection/{id}"), None).await;
    spec.check("get", "/api/v5/connection/{id}", one.status, &one.body);
    assert_eq!(
        (one.body["onGrab"].clone(), one.body["onSeriesAdd"].clone()),
        (json!(false), json!(true))
    );

    // A failing service fails the test with upstream's message.
    receiver.answer(StatusCode::NOT_FOUND);
    let tested = send(
        &app,
        "POST",
        "/api/v5/connection/test",
        Some(one.body.clone()),
    )
    .await;
    assert_eq!(tested.status, StatusCode::BAD_REQUEST, "{}", tested.body);
    assert!(
        tested.body[0]["errorMessage"]
            .as_str()
            .unwrap()
            .starts_with("Unable to send test message: HTTP 404"),
        "{}",
        tested.body
    );

    let deleted = send(&app, "DELETE", &format!("/api/v5/connection/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = send(&app, "GET", &format!("/api/v5/connection/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn connections_hear_about_grabs_health_and_deletes(pool: PgPool) {
    use denkeeper_server::notifications::{delivery, health_announce};
    let (show, app, _transmission, fake) = automatic_setup(&pool).await;
    let receiver = receiver_support::FakeReceiver::start().await;
    let mut discord = discord_connection(&receiver.url("/hook"));
    discord["onSeriesDelete"] = json!(true);
    discord["onHealthRestored"] = json!(true);
    discord["includeHealthWarnings"] = json!(false);
    let created = send(&app, "POST", "/api/v5/connection", Some(discord)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    assert_eq!(receiver.received().len(), 1, "the save's test message");

    // A grab queues a notice; delivery sends Discord's embed.
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "web",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            7,
        )]);
    });
    let episode = i32::try_from(episode_id(&app, show.series, 1, 3).await).unwrap();
    denkeeper_server::search::search_commands::episode_search(
        &pool,
        &command("EpisodeSearch", json!({"episodeIds": [episode]})),
    )
    .await
    .unwrap();
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 1);
    let grab = &receiver.received()[1];
    let embed = &grab.body["embeds"][0];
    assert_eq!(embed["description"], "Episode Grabbed", "{}", grab.body);
    assert!(
        embed["title"].as_str().unwrap().contains("1x03"),
        "{}",
        grab.body
    );
    assert_eq!(grab.body["username"], "Sonarr");
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 0, "sent once");

    // Health: an error is announced once and its end too; a warning isn't
    // (includeHealthWarnings is off); nothing within the startup grace.
    let issue = |kind| denkeeper_server::health::health_checks::HealthIssue {
        source: "RootFolderCheck",
        kind,
        reason: "rootFolderMissing",
        message: "Missing root folder: /tv".to_owned(),
        wiki_fragment: "#missing-root-folder",
        wiki_app: "sonarr",
    };
    use denkeeper_server::health::health_checks::IssueKind;
    health_announce::announce(&pool, &[issue(IssueKind::Error)], true, &Default::default())
        .await
        .unwrap();
    health_announce::announce(&pool, &[], true, &Default::default())
        .await
        .unwrap();
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 0, "grace");
    assert_eq!(
        health_announce::announce(
            &pool,
            &[issue(IssueKind::Error)],
            false,
            &Default::default()
        )
        .await
        .unwrap(),
        (1, 0)
    );
    assert_eq!(
        health_announce::announce(
            &pool,
            &[issue(IssueKind::Error)],
            false,
            &Default::default()
        )
        .await
        .unwrap(),
        (0, 0),
        "still failing: not again"
    );
    health_announce::announce(&pool, &[], false, &Default::default())
        .await
        .unwrap();
    health_announce::announce(
        &pool,
        &[issue(IssueKind::Warning)],
        false,
        &Default::default(),
    )
    .await
    .unwrap();
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 2);
    let titles: Vec<String> = receiver.received()[2..]
        .iter()
        .map(|r| r.body["embeds"][0]["title"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        titles,
        ["RootFolderCheck", "Health Issue Resolved: RootFolderCheck"]
    );

    // A failing service gets the notice again later.
    receiver.answer(StatusCode::BAD_GATEWAY);
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 0);
    let (attempts, error): (i32, Option<String>) = sqlx::query_as(
        "SELECT attempts, last_error FROM notification_deliveries WHERE sent_at IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(attempts, 1);
    assert!(error.unwrap().starts_with("HTTP 502"));
    receiver.answer(StatusCode::NO_CONTENT);
    sqlx::query("UPDATE notification_deliveries SET next_attempt_at = now() WHERE sent_at IS NULL")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 1);
    let last = receiver.received().last().unwrap().body.clone();
    assert_eq!(
        last["embeds"][0]["description"],
        "Series removed, files were not deleted"
    );
    assert_eq!(last["embeds"][0]["title"], "Possible Agents");

    // D181: a connection that doesn't answer holds the others up no more.
    // The first one, claimed first, stops answering; a second one does.
    let mut answering = discord_connection(&receiver.url("/hook"));
    answering["name"] = json!("Answering");
    let created = send(&app, "POST", "/api/v5/connection", Some(answering)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    // The warning ends (only the first connection hears of it).
    health_announce::announce(&pool, &[], false, &Default::default())
        .await
        .unwrap();
    delivery::deliver_due(&pool).await.unwrap();
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let moved = sqlx::query(
        "UPDATE connections SET settings = jsonb_set(settings, '{webHookUrl}', to_jsonb($1::text))
         WHERE name = 'Discord' AND settings ? 'webHookUrl'",
    )
    .bind(format!("http://{}/hook", silent.local_addr().unwrap()))
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(moved.rows_affected(), 1);
    let before = receiver.received().len();
    assert_eq!(
        health_announce::announce(
            &pool,
            &[issue(IssueKind::Error)],
            false,
            &Default::default()
        )
        .await
        .unwrap(),
        (1, 0)
    );
    let pending = tokio::spawn({
        let pool = pool.clone();
        async move { delivery::deliver_due(&pool).await }
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while receiver.received().len() == before {
        assert!(
            std::time::Instant::now() < deadline,
            "the answering connection waited for the silent one"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!pending.is_finished(), "the silent one still waits");
    pending.abort();
    drop(silent);
}

/// A format of one condition.
fn one_condition_format(name: &str, implementation: &str, fields: Value) -> Value {
    json!({
        "name": name,
        "includeCustomFormatWhenRenaming": false,
        "specifications": [{
            "name": name,
            "implementation": implementation,
            "negate": false,
            "required": false,
            "fields": fields
        }]
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn language_and_indexer_flag_conditions_score_releases(pool: PgPool) {
    let (show, app, _transmission, fake) = automatic_setup(&pool).await;
    sqlx::query("UPDATE series SET original_language = 'en' WHERE id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    for format in [
        one_condition_format(
            "Freeleech",
            "IndexerFlagSpecification",
            json!([{"name": "value", "value": 1}]),
        ),
        one_condition_format(
            "Original",
            "LanguageSpecification",
            json!([{"name": "value", "value": -2}, {"name": "exceptLanguage", "value": false}]),
        ),
    ] {
        let created = send(&app, "POST", "/api/v5/customformat", Some(format)).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    }
    let broken = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(one_condition_format(
            "Broken",
            "LanguageSpecification",
            json!([{"name": "value", "value": 999}]),
        )),
    )
    .await;
    assert_eq!(broken.status, StatusCode::BAD_REQUEST, "{}", broken.body);

    let freeleech = magnet_item("free", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 1).replace(
        "</item>",
        r#"<torznab:attr name="downloadvolumefactor" value="0"/></item>"#,
    );
    let french = magnet_item(
        "french",
        "Possible.Agents.S01E03.FRENCH.1080p.WEB-DL-GRP",
        2,
    );
    fake.with(|state| state.feed = torznab_feed(&[freeleech, french]));
    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let summary: Vec<(String, Vec<String>, Vec<String>)> = reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|release| {
            let names = |list: &Value| -> Vec<String> {
                list.as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item["name"].as_str().unwrap().to_owned())
                    .collect()
            };
            (
                release["release"]["guid"].as_str().unwrap().to_owned(),
                names(&release["languages"]),
                names(&release["customFormats"]),
            )
        })
        .collect();
    let find = |guid: &str| summary.iter().find(|(g, _, _)| g == guid).unwrap().clone();
    assert_eq!(
        find("free"),
        (
            "free".to_owned(),
            vec!["English".to_owned()],
            vec!["Freeleech".to_owned(), "Original".to_owned()]
        ),
        "no language in the title: the series' own; flagged freeleech"
    );
    assert_eq!(
        find("french"),
        ("french".to_owned(), vec!["French".to_owned()], Vec::new())
    );
}

fn delay_profile(tags: &[i32], torrent_delay: i32) -> Value {
    json!({
        "enableUsenet": true,
        "enableTorrent": true,
        "preferredProtocol": "torrent",
        "usenetDelay": 0,
        "torrentDelay": torrent_delay,
        "bypassIfHighestQuality": false,
        "bypassIfAboveCustomFormatScore": false,
        "minimumCustomFormatScore": 0,
        "tags": tags
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn delay_profiles_are_validated_ordered_and_kept(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let mut tags = Vec::new();
    for label in ["anime", "kids", "docs"] {
        let id: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ($1) RETURNING id")
            .bind(label)
            .fetch_one(&pool)
            .await
            .unwrap();
        tags.push(id);
    }
    let listed = send(&app, "GET", "/api/v5/delayprofile", None).await;
    spec.check("get", "/api/v5/delayprofile", listed.status, &listed.body);
    assert_eq!(
        listed.body,
        json!([{"id": 1, "enableUsenet": true, "enableTorrent": true,
                "preferredProtocol": "usenet", "usenetDelay": 0, "torrentDelay": 0,
                "bypassIfHighestQuality": true, "bypassIfAboveCustomFormatScore": false,
                "minimumCustomFormatScore": 0, "order": 2147483647, "tags": []}])
    );

    // Upstream's rules: tags needed (not on the default), a tag in one
    // profile only, delays not negative, a protocol on.
    let untagged = send(
        &app,
        "POST",
        "/api/v5/delayprofile",
        Some(delay_profile(&[], 60)),
    )
    .await;
    assert_eq!(untagged.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &untagged.body)["errorMessage"],
        "'Tags' must not be empty."
    );
    let mut neither = delay_profile(&[tags[0]], -5);
    neither["enableUsenet"] = json!(false);
    neither["enableTorrent"] = json!(false);
    let invalid = send(&app, "POST", "/api/v5/delayprofile", Some(neither)).await;
    let messages: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "'Torrent Delay' must be greater than or equal to '0'. You entered -5.",
            "Either Usenet or Torrent should be enabled"
        ]
    );

    let mut ids = Vec::new();
    for tag in &tags {
        let created = send(
            &app,
            "POST",
            "/api/v5/delayprofile",
            Some(delay_profile(&[*tag], 60)),
        )
        .await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
        spec.check(
            "post",
            "/api/v5/delayprofile",
            created.status,
            &created.body,
        );
        ids.push(created.body["id"].as_i64().unwrap());
    }
    let orders = |body: &Value| -> Vec<(i64, i64)> {
        let mut pairs: Vec<(i64, i64)> = body
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["id"].as_i64().unwrap(), p["order"].as_i64().unwrap()))
            .collect();
        pairs.sort_by_key(|(_, order)| *order);
        pairs
    };
    let listed = send(&app, "GET", "/api/v5/delayprofile", None).await;
    assert_eq!(
        orders(&listed.body),
        [(ids[0], 1), (ids[1], 2), (ids[2], 3), (1, 2147483647)]
    );
    let taken = send(
        &app,
        "POST",
        "/api/v5/delayprofile",
        Some(delay_profile(&[tags[1]], 0)),
    )
    .await;
    assert_eq!(
        first_validation_failure(spec, &taken.body)["errorMessage"],
        "One or more tags is used in another profile"
    );

    // The last moves to the top; the default stays last.
    let moved = send(
        &app,
        "PUT",
        &format!("/api/v5/delayprofile/reorder/{}", ids[2]),
        None,
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    spec.check(
        "put",
        "/api/v5/delayprofile/reorder/{id}",
        moved.status,
        &moved.body,
    );
    assert_eq!(
        orders(&moved.body),
        [(ids[2], 1), (ids[0], 2), (ids[1], 3), (1, 2147483647)]
    );

    // An update keeps the order; the default takes no tags and can't go.
    let path = format!("/api/v5/delayprofile/{}", ids[0]);
    let mut changed = delay_profile(&[tags[0]], 120);
    changed["order"] = json!(99);
    let updated = send(&app, "PUT", &path, Some(changed)).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/delayprofile/{id}",
        updated.status,
        &updated.body,
    );
    assert_eq!(
        (
            updated.body["torrentDelay"].clone(),
            updated.body["order"].clone()
        ),
        (json!(120), json!(2))
    );
    let tagged_default = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delay_profile(&[tags[0]], 0)),
    )
    .await;
    assert_eq!(
        first_validation_failure(spec, &tagged_default.body)["errorMessage"],
        "Collection Must Be Empty"
    );
    let undeletable = send(&app, "DELETE", "/api/v5/delayprofile/1", None).await;
    assert_eq!(undeletable.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        undeletable.body["message"],
        "Cannot delete global delay profile"
    );

    // Deleting renumbers the rest from 1.
    let deleted = send(&app, "DELETE", &path, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = send(&app, "GET", &path, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let listed = send(&app, "GET", "/api/v5/delayprofile", None).await;
    assert_eq!(
        orders(&listed.body),
        [(ids[2], 1), (ids[1], 2), (1, 2147483647)]
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_delay_profile_can_turn_a_protocol_off(pool: PgPool) {
    let (show, app, _transmission, fake) = automatic_setup(&pool).await;
    let mut usenet_only = delay_profile(&[], 0);
    usenet_only["enableTorrent"] = json!(false);
    usenet_only["preferredProtocol"] = json!("usenet");
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(usenet_only)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "web",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            1,
        )]);
    });
    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    let rejections = &reply.body[0]["decision"]["rejections"];
    assert_eq!(
        rejections[0]["reason"], "protocolDisabled",
        "{}",
        reply.body
    );
    assert_eq!(
        rejections[0]["message"],
        "Torrent is not enabled for this series"
    );
}

/// `magnet_item` published `minutes_ago`.
fn fresh_magnet_item(guid: &str, title: &str, n: u8, minutes_ago: i64) -> String {
    let published = (chrono::Utc::now() - chrono::Duration::minutes(minutes_ago)).to_rfc2822();
    magnet_item(guid, title, n).replace("Sat, 14 Mar 2015 17:10:42 -0400", &published)
}

async fn pending_rows(pool: &PgPool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT title, reason FROM pending_releases ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_delay_holds_new_releases_until_they_are_old_enough(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let mut delayed = delay_profile(&[], 0);
    delayed["torrentDelay"] = json!(60);
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(delayed.clone())).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    let lower = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            fresh_magnet_item("web", title, 1, 5),
            fresh_magnet_item("hdtv", lower, 2, 5),
        ]);
    });
    let message = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "nothing goes yet"
    );
    assert_eq!(
        message.as_deref(),
        Some("RSS Sync Completed. Reports found: 2, Reports grabbed: 0, Reports pending: 2")
    );
    assert_eq!(
        pending_rows(&pool).await,
        [
            (title.to_owned(), "delay".to_owned()),
            (lower.to_owned(), "fallback".to_owned())
        ],
        "the best is held for the delay, the other as a fallback"
    );

    // The next sync judges the held ones again (the feed moved on): still
    // too young, still held once each.
    fake.with(|state| state.feed = torznab_feed(&[]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(pending_rows(&pool).await.len(), 2);
    assert!(transmission.calls("torrent-add").is_empty());

    // A user's search doesn't wait.
    let episode = episode_id(&app, show.series, 1, 3).await;
    fake.with(|state| state.feed = torznab_feed(&[fresh_magnet_item("web", title, 1, 5)]));
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(
        reply.body[0]["decision"]["rejections"],
        json!([]),
        "{}",
        reply.body
    );

    // Once old enough, the best goes and both held ones are dropped.
    sqlx::query("UPDATE pending_releases SET publish_date = publish_date - interval '2 hours',
                 release = jsonb_set(release, '{publishDate}', to_jsonb(publish_date - interval '2 hours'))")
        .execute(&pool)
        .await
        .unwrap();
    fake.with(|state| state.feed = torznab_feed(&[]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    assert!(pending_rows(&pool).await.is_empty());
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn held_releases_go_when_due_without_an_rss_sync(pool: PgPool) {
    // D192: an RSS sync keeps its feed's newest release as the indexer's
    // mark, and `ProcessPendingReleases` judges the held releases alone.
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let mut delayed = delay_profile(&[], 0);
    delayed["torrentDelay"] = json!(60);
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(delayed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            fresh_magnet_item("web", title, 1, 5),
            fresh_magnet_item("older", "Unknown.Show.S01E03.720p.HDTV-GRP", 2, 30),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let marks: Vec<(String,)> = sqlx::query_as("SELECT guid FROM indexer_rss_marks")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        marks,
        [("web".to_owned(),)],
        "the newest release marks the feed"
    );
    assert_eq!(pending_rows(&pool).await.len(), 1, "held for the delay");

    // Old enough: the next run of the pending task grabs it, no feed asked.
    sqlx::query("UPDATE pending_releases SET publish_date = publish_date - interval '2 hours',
                 release = jsonb_set(release, '{publishDate}', to_jsonb(publish_date - interval '2 hours'))")
        .execute(&pool)
        .await
        .unwrap();
    let asked = fake.requests().len();
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 1, grabbed: 1, still pending: 0")
    );
    assert_eq!(fake.requests().len(), asked, "no feed fetched");
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    assert!(pending_rows(&pool).await.is_empty());
}

/// `torznab_item` published `minutes_ago`, its torrent file at the fake
/// indexer's `/download/{guid}.torrent`.
fn fresh_torrent_item(
    fake: &indexer_support::FakeIndexer,
    guid: &str,
    title: &str,
    minutes_ago: i64,
) -> String {
    let published = (chrono::Utc::now() - chrono::Duration::minutes(minutes_ago)).to_rfc2822();
    torznab_item(guid, title, 9)
        .replace("Sat, 14 Mar 2015 17:10:42 -0400", &published)
        .replace(
            "http://example.invalid",
            &format!("{}/download", fake.base_url()),
        )
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_held_release_stays_while_its_indexer_fails_and_goes_once_gone(pool: PgPool) {
    // Upstream's `ProcessDecisionInternal`: only a torrent the indexer
    // answers 404 or 410 for rejects the release
    // (`ReleaseUnavailableException`); any other failure skips it, and a
    // held release stays held.
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let mut delayed = delay_profile(&[], 0);
    delayed["torrentDelay"] = json!(60);
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(delayed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    let item = fresh_torrent_item(&fake, "web", title, 5);
    fake.with(|state| state.feed = torznab_feed(&[item]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let held = [(title.to_owned(), "delay".to_owned())];
    assert_eq!(pending_rows(&pool).await, held, "held for the delay");
    sqlx::query("UPDATE pending_releases SET publish_date = publish_date - interval '2 hours',
                 release = jsonb_set(release, '{publishDate}', to_jsonb(publish_date - interval '2 hours'))")
        .execute(&pool)
        .await
        .unwrap();

    // Due, but the indexer answers 503: tried, neither grabbed nor held
    // anew, and the held row stays for the next pass.
    fake.with(|state| state.download_status = Some(503));
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 1, grabbed: 0, still pending: 0"),
        "the grab was tried and skipped"
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "nothing reached the client"
    );
    assert_eq!(
        pending_rows(&pool).await,
        held,
        "a failed fetch keeps the release held"
    );
    // Upstream's `DownloadReport` records the failed fetch: the indexer
    // backs off, and its held releases wait for it.
    let resting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM indexer_status WHERE disabled_till > now()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(resting, 1, "the indexer backs off after the 503");
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 0, grabbed: 0, still pending: 0"),
        "a backed-off indexer's held release isn't tried"
    );
    sqlx::query("DELETE FROM indexer_status")
        .execute(&pool)
        .await
        .unwrap();

    // The indexer no longer has the torrent (404): the held release goes.
    fake.with(|state| state.download_status = None);
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 1, grabbed: 0, still pending: 0"),
        "the grab was tried again"
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "nothing reached the client"
    );
    assert!(
        pending_rows(&pool).await.is_empty(),
        "a release the indexer no longer has isn't held"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_best_quality_on_the_preferred_protocol_skips_the_delay(pool: PgPool) {
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let mut delayed = delayed_profile_preferring("usenet");
    delayed["bypassIfHighestQuality"] = json!(true);
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(delayed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    // HDTV-720p becomes the profile's best allowed quality.
    let mut profile = send(&app, "GET", "/api/v5/qualityprofile/1", None)
        .await
        .body;
    let items = profile["items"].as_array_mut().unwrap();
    let holds = |item: &Value| {
        item["quality"]["name"] == "HDTV-720p"
            || item["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|inner| inner["quality"]["name"] == "HDTV-720p")
    };
    let at = items.iter().position(holds).unwrap();
    items[at]["allowed"] = json!(true);
    let cutoff = items[at]["quality"]["id"]
        .as_i64()
        .or_else(|| items[at]["id"].as_i64())
        .unwrap();
    for item in items.iter_mut().skip(at + 1) {
        item["allowed"] = json!(false);
    }
    profile["cutoff"] = json!(cutoff);
    let saved = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(profile)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    fake.with(|state| {
        state.feed = torznab_feed(&[fresh_magnet_item(
            "best",
            "Possible.Agents.S01E03.720p.HDTV.x264-GRP",
            1,
            5,
        )]);
    });
    // Usenet is preferred: the torrent waits.
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(transmission.calls("torrent-add").is_empty());
    let mut torrent_first = delayed_profile_preferring("torrent");
    torrent_first["bypassIfHighestQuality"] = json!(true);
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(torrent_first)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "the best goes at once"
    );
    assert!(pending_rows(&pool).await.is_empty());
}

fn delayed_profile_preferring(protocol: &str) -> Value {
    let mut profile = delay_profile(&[], 0);
    profile["torrentDelay"] = json!(60);
    profile["preferredProtocol"] = json!(protocol);
    profile
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_held_releases_estimate_adds_the_rss_interval_as_set(pool: PgPool) {
    let (_show, app, _transmission, fake) = automatic_setup(&pool).await;
    let saved = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delayed_profile_preferring("usenet")),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    fake.with(|state| {
        state.feed = torznab_feed(&[fresh_magnet_item(
            "web",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            1,
            5,
        )]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO scheduled_tasks (name, interval_minutes) VALUES ('RssSync', 120) \
         ON CONFLICT (name) DO UPDATE SET interval_minutes = 120, last_execution = NULL, \
         last_start = NULL",
    )
    .execute(&pool)
    .await
    .unwrap();

    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    assert_eq!(item["status"], "delay", "{}", queue.body);
    let eta: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(item["estimatedCompletionTime"].clone()).unwrap();
    // Published 5 minutes ago with a 60-minute delay, and no sync has run:
    // ready in 55 minutes, then taken at the sync after, 120 minutes on
    // (about 175 minutes; a fixed 15 would give about 70).
    assert!(
        eta > chrono::Utc::now() + chrono::Duration::minutes(150),
        "the estimate ignores the RSS interval: {eta}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn pending_releases_show_in_the_queue_and_can_be_removed(pool: PgPool) {
    let spec = Spec::load();
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let saved = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delayed_profile_preferring("usenet")),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            fresh_magnet_item("web", title, 1, 5),
            fresh_magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 2, 5),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(transmission.calls("torrent-add").is_empty());

    let queue = send(
        &app,
        "GET",
        "/api/v5/queue?includeSubresources=episodes",
        None,
    )
    .await;
    spec.check("get", "/api/v5/queue", queue.status, &queue.body);
    assert_eq!(
        queue.body["totalRecords"], 1,
        "the fallback isn't listed: {}",
        queue.body
    );
    let item = &queue.body["records"][0];
    assert_eq!(item["status"], "delay");
    assert_eq!(item["title"], title);
    assert_eq!(item["protocol"], "torrent");
    assert!(
        item.get("trackedDownloadState").is_none() && item.get("downloadId").is_none(),
        "{item}"
    );
    let eta: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(item["estimatedCompletionTime"].clone()).unwrap();
    assert!(
        eta > chrono::Utc::now() + chrono::Duration::minutes(50),
        "{eta}"
    );
    let status = send(&app, "GET", "/api/v5/queue/status", None).await;
    assert_eq!(status.body["totalCount"], 1);

    // Removing it (blocklisted) drops every held release for S01E03.
    let id = item["id"].as_i64().unwrap();
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=removeFromClient&blocklistMethod=blocklistOnly"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert!(pending_rows(&pool).await.is_empty());
    let blocked = send(&app, "GET", "/api/v5/blocklist", None).await;
    assert_eq!(
        blocked.body["records"][0]["sourceTitle"], title,
        "{}",
        blocked.body
    );
    assert_eq!(
        blocked.body["records"][0]["message"],
        "Pending release manually blocklisted"
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0);
}

/// D51: a release held by the delay is grabbed now from the queue, and
/// the lesser one held for the same episode goes with it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn held_releases_are_grabbed_now_from_the_queue(pool: PgPool) {
    let spec = Spec::load();
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let saved = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delayed_profile_preferring("usenet")),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            fresh_magnet_item("web", title, 1, 5),
            fresh_magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 2, 5),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(transmission.calls("torrent-add").is_empty());
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let id = queue.body["records"][0]["id"].as_i64().unwrap();
    // What a grab read before another (or `ProcessPendingReleases`) took
    // the release.
    let stale = denkeeper_db::downloads::pending_releases(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|pending| pending.title == title)
        .unwrap();

    let unknown = send(&app, "POST", "/api/v5/queue/grab/12345", None).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let bulk_unknown = send(
        &app,
        "POST",
        "/api/v5/queue/grab/bulk",
        Some(json!({"ids": [12345]})),
    )
    .await;
    assert_eq!(bulk_unknown.status, StatusCode::NOT_FOUND);

    let grabbed = send(&app, "POST", &format!("/api/v5/queue/grab/{id}"), None).await;
    assert_eq!(grabbed.status, StatusCode::NO_CONTENT, "{}", grabbed.body);
    spec.check(
        "post",
        "/api/v5/queue/grab/{id}",
        grabbed.status,
        &grabbed.body,
    );
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "sent to the client"
    );
    assert!(
        pending_rows(&pool).await.is_empty(),
        "it and the lesser held release are gone"
    );
    let (event, source): (String, String) = sqlx::query_as(
        "SELECT event_type::text, source_title FROM history ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((event.as_str(), source.as_str()), ("grabbed", title));
    let again = send(&app, "POST", &format!("/api/v5/queue/grab/{id}"), None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND, "no longer held");
    // A grab that found it held before the first took it sends nothing:
    // it checks again once it holds the held releases' lock.
    let late = denkeeper_server::search::pending::grab_now(&pool, &stale).await;
    assert!(
        matches!(
            late,
            Err(denkeeper_server::search::pending::GrabNowError::NotHeld)
        ),
        "{late:?}"
    );
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "no second job in the client"
    );
}

/// D53: the indexer and download client settings, and the maximum size
/// keeping a release from an RSS grab.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn indexer_and_download_client_settings_are_kept_and_used(pool: PgPool) {
    let spec = Spec::load();
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let indexer = send(&app, "GET", "/api/v5/settings/indexer", None).await;
    spec.check(
        "get",
        "/api/v5/settings/indexer",
        indexer.status,
        &indexer.body,
    );
    assert_eq!(
        indexer.body,
        json!({"id": 1, "minimumAge": 0, "retention": 0, "maximumSize": 0, "rssSyncInterval": 15})
    );
    let bad = send(
        &app,
        "PUT",
        "/api/v5/settings/indexer/1",
        Some(json!({"id": 1, "minimumAge": -1, "retention": 0, "maximumSize": 0, "rssSyncInterval": 5})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let messages: Vec<&str> = bad
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "'Minimum Age' must be greater than or equal to '0'.",
            "Must be between 10 and 1440 or 0 to disable"
        ]
    );
    // Up to a day (D191).
    for (interval, status) in [(720, StatusCode::ACCEPTED), (1441, StatusCode::BAD_REQUEST)] {
        let reply = send(
            &app,
            "PUT",
            "/api/v5/settings/indexer/1",
            Some(json!({"id": 1, "minimumAge": 0, "retention": 0, "maximumSize": 0, "rssSyncInterval": interval})),
        )
        .await;
        assert_eq!(reply.status, status, "{interval}: {}", reply.body);
    }
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/indexer/1",
        Some(json!({"id": 1, "minimumAge": 0, "retention": 0, "maximumSize": 512, "rssSyncInterval": 30})),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v5/settings/indexer/{id}",
        saved.status,
        &saved.body,
    );
    let interval: i32 =
        sqlx::query_scalar("SELECT interval_minutes FROM scheduled_tasks WHERE name = 'RssSync'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(interval, 30);

    // The 1 GiB release is over the 512 MB maximum.
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "big",
            "Possible.Agents.S01E03.720p.HDTV.x264-GRP",
            1,
        )]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(transmission.calls("torrent-add").is_empty(), "too big");

    let off = send(
        &app,
        "PUT",
        "/api/v5/settings/indexer/1",
        Some(json!({"id": 1, "minimumAge": 0, "retention": 0, "maximumSize": 0, "rssSyncInterval": 0})),
    )
    .await;
    assert_eq!(off.status, StatusCode::ACCEPTED);
    let scheduled: i64 =
        sqlx::query_scalar("SELECT count(*) FROM scheduled_tasks WHERE name = 'RssSync'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(scheduled, 0, "0 turns the RSS sync off");
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1, "no limit now");

    let clients = send(&app, "GET", "/api/v5/settings/downloadclient/2", None).await;
    spec.check(
        "get",
        "/api/v5/settings/downloadclient/{id}",
        clients.status,
        &clients.body,
    );
    assert_eq!(
        clients.body,
        json!({"id": 2, "downloadClientWorkingFolders": "_UNPACK_|_FAILED_",
               "enableCompletedDownloadHandling": true, "autoRedownloadFailed": true,
               "autoRedownloadFailedFromInteractiveSearch": true})
    );
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/downloadclient/1",
        Some(
            json!({"id": 1, "enableCompletedDownloadHandling": false, "autoRedownloadFailed": false,
                    "autoRedownloadFailedFromInteractiveSearch": false}),
        ),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v5/settings/downloadclient/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(
        saved.body["downloadClientWorkingFolders"], "_UNPACK_|_FAILED_",
        "kept"
    );
    assert_eq!(saved.body["enableCompletedDownloadHandling"], false);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn custom_filters_are_kept_as_sent(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let filters = json!([
        {"key": "monitored", "value": [true], "type": "equal"},
        {"key": "nextAiring", "value": {"time": "days", "value": 7}, "type": "inNext"}
    ]);
    let created = send(
        &app,
        "POST",
        "/api/v5/customfilter",
        Some(json!({"type": "series", "label": "Airing soon", "filters": filters})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v5/customfilter",
        created.status,
        &created.body,
    );
    assert_eq!(created.body["filters"], filters, "kept as sent");
    let id = created.body["id"].as_i64().unwrap();

    let listed = send(&app, "GET", "/api/v5/customfilter", None).await;
    spec.check("get", "/api/v5/customfilter", listed.status, &listed.body);
    assert_eq!(listed.body[0]["label"], "Airing soon");

    let changed = send(
        &app,
        "PUT",
        &format!("/api/v5/customfilter/{id}"),
        Some(json!({"id": id, "type": "series", "label": "Soon", "filters": []})),
    )
    .await;
    assert_eq!(changed.status, StatusCode::ACCEPTED, "{}", changed.body);
    spec.check(
        "put",
        "/api/v5/customfilter/{id}",
        changed.status,
        &changed.body,
    );
    let got = send(&app, "GET", &format!("/api/v5/customfilter/{id}"), None).await;
    spec.check("get", "/api/v5/customfilter/{id}", got.status, &got.body);
    assert_eq!(got.body["label"], "Soon");
    assert_eq!(got.body["filters"], json!([]));

    let missing = send(
        &app,
        "PUT",
        "/api/v5/customfilter/999",
        Some(json!({"type": "series", "label": "x", "filters": []})),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let deleted = send(&app, "DELETE", &format!("/api/v5/customfilter/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/customfilter/{id}",
        deleted.status,
        &deleted.body,
    );
    let gone = send(&app, "GET", &format!("/api/v5/customfilter/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn tags_are_lower_case_reused_and_kept_while_used(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let created = send(&app, "POST", "/api/v5/tag", Some(json!({"label": "Anime"}))).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v5/tag", created.status, &created.body);
    assert_eq!(created.body["label"], "anime");
    let id = created.body["id"].as_i64().unwrap();
    let again = send(&app, "POST", "/api/v5/tag", Some(json!({"label": "ANIME"}))).await;
    assert_eq!(again.body["id"], id, "the same tag");
    let bad = send(
        &app,
        "POST",
        "/api/v5/tag",
        Some(json!({"label": "kids tv"})),
    )
    .await;
    assert_eq!(
        first_validation_failure(spec, &bad.body)["errorMessage"],
        "Allowed characters a-z, 0-9 and -"
    );
    let empty = send(&app, "POST", "/api/v5/tag", Some(json!({"label": ""}))).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);

    let renamed = send(
        &app,
        "PUT",
        &format!("/api/v5/tag/{id}"),
        Some(json!({"id": id, "label": "Cartoons"})),
    )
    .await;
    assert_eq!(renamed.status, StatusCode::ACCEPTED, "{}", renamed.body);
    spec.check("put", "/api/v5/tag/{id}", renamed.status, &renamed.body);
    assert_eq!(renamed.body["label"], "cartoons");
    let listed = send(&app, "GET", "/api/v5/tag", None).await;
    spec.check("get", "/api/v5/tag", listed.status, &listed.body);
    assert_eq!(listed.body, json!([{"id": id, "label": "cartoons"}]));

    // A delay profile uses it: details say so and it can't go.
    let profile = send(
        &app,
        "POST",
        "/api/v5/delayprofile",
        Some(delay_profile(&[i32::try_from(id).unwrap()], 30)),
    )
    .await;
    assert_eq!(profile.status, StatusCode::CREATED, "{}", profile.body);
    let detail = send(&app, "GET", &format!("/api/v5/tag/detail/{id}"), None).await;
    spec.check(
        "get",
        "/api/v5/tag/detail/{id}",
        detail.status,
        &detail.body,
    );
    assert_eq!(detail.body["delayProfileIds"], json!([profile.body["id"]]));
    let all = send(&app, "GET", "/api/v5/tag/detail", None).await;
    spec.check("get", "/api/v5/tag/detail", all.status, &all.body);
    let refused = send(&app, "DELETE", &format!("/api/v5/tag/{id}"), None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(
        refused.body["message"],
        "'cartoons' cannot be deleted since it's still in use"
    );
    let gone = send(
        &app,
        "DELETE",
        &format!("/api/v5/delayprofile/{}", profile.body["id"]),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    let deleted = send(&app, "DELETE", &format!("/api/v5/tag/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let missing = send(&app, "GET", &format!("/api/v5/tag/{id}"), None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn release_profiles_are_validated_and_show_in_tag_details(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let mut tags = Vec::new();
    for label in ["hd", "kids"] {
        let id: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ($1) RETURNING id")
            .bind(label)
            .fetch_one(&pool)
            .await
            .unwrap();
        tags.push(id);
    }
    let listed = send(&app, "GET", "/api/v5/releaseprofile", None).await;
    spec.check("get", "/api/v5/releaseprofile", listed.status, &listed.body);
    assert_eq!(listed.body, json!([]));

    // Upstream's rules, in its order.
    let invalid = send(
        &app,
        "POST",
        "/api/v5/releaseprofile",
        Some(
            json!({"enabled": true, "required": [" "], "indexerIds": [42],
                    "tags": [tags[0]], "excludedTags": [tags[0]]}),
        ),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    first_validation_failure(spec, &invalid.body);
    let messages: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "'Must contain' should not contain whitespaces or an empty string",
            "Indexer does not exist: 42",
            "'Air Date Grace Period' must not be empty.",
            "'hd' cannot be in both 'Tags' and 'Excluded Tags'",
        ]
    );
    let nothing = send(
        &app,
        "POST",
        "/api/v5/releaseprofile",
        Some(json!({"enabled": true, "airDateGracePeriod": 0})),
    )
    .await;
    assert_eq!(
        first_validation_failure(spec, &nothing.body)["errorMessage"],
        "'Must contain' or 'Must not contain' is required"
    );

    let profile = json!({"name": "HD", "enabled": true, "required": ["1080p", "/x26[45]/i"],
                         "ignored": ["CAM"], "airDateRestriction": true,
                         "airDateGracePeriod": 6, "allowSeasonPackWithoutAllEpisodesAired": false,
                         "indexerIds": [], "tags": [tags[0]], "excludedTags": [tags[1]]});
    let created = send(
        &app,
        "POST",
        "/api/v5/releaseprofile",
        Some(profile.clone()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v5/releaseprofile",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    let mut expected = profile.clone();
    expected["id"] = json!(id);
    assert_eq!(created.body, expected);
    let fetched = send(&app, "GET", &format!("/api/v5/releaseprofile/{id}"), None).await;
    spec.check(
        "get",
        "/api/v5/releaseprofile/{id}",
        fetched.status,
        &fetched.body,
    );
    assert_eq!(fetched.body, expected);

    let detail = send(
        &app,
        "GET",
        &format!("/api/v5/tag/detail/{}", tags[1]),
        None,
    )
    .await;
    assert_eq!(detail.body["excludedReleaseProfileIds"], json!([id]));
    let detail = send(
        &app,
        "GET",
        &format!("/api/v5/tag/detail/{}", tags[0]),
        None,
    )
    .await;
    assert_eq!(detail.body["restrictionIds"], json!([id]));
    let refused = send(&app, "DELETE", &format!("/api/v5/tag/{}", tags[1]), None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);

    let mut changed = expected.clone();
    changed["excludedTags"] = json!([]);
    changed["enabled"] = json!(false);
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v5/releaseprofile/{id}"),
        Some(changed.clone()),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/releaseprofile/{id}",
        updated.status,
        &updated.body,
    );
    assert_eq!(updated.body, changed);
    let missing = send(&app, "PUT", "/api/v5/releaseprofile/999", Some(changed)).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/releaseprofile/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = send(&app, "GET", &format!("/api/v5/releaseprofile/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_lists_are_providers_with_series_options(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let (_disk, root) = root_folder(&app).await;
    let schema = send(&app, "GET", "/api/v5/importlist/schema", None).await;
    spec.check(
        "get",
        "/api/v5/importlist/schema",
        schema.status,
        &schema.body,
    );
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["CustomImport", "PlexRssImport", "SonarrImport"]);
    let sonarr = &schema.body[2];
    assert_eq!(sonarr["listType"], "program");
    assert_eq!(sonarr["minRefreshInterval"], "00:05:00");
    assert_eq!(sonarr["language"]["name"], "English");

    let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('lists') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut list = json!({
        "name": "Plex", "implementation": "PlexRssImport", "configContract": "PlexRssImportSettings",
        "enableAutomaticAdd": true, "searchForMissingEpisodes": true, "shouldMonitor": "firstSeason",
        "monitorNewItems": "none", "rootFolderPath": "/nowhere", "qualityProfileId": 0,
        "seriesType": "anime", "seasonFolder": true, "tagExisting": "sync", "tags": [tag],
        "fields": [{"name": "url", "value": "https://rss.plex.tv/feed"}]
    });
    let invalid = send(
        &app,
        "POST",
        "/api/v5/importlist?skipTesting=true",
        Some(list.clone()),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let messages: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert!(
        messages.contains(&"Root folder '/nowhere' does not exist")
            && messages.contains(&"'Quality Profile Id' must be greater than '0'."),
        "{messages:?}"
    );
    list["rootFolderPath"] = json!(root);
    list["qualityProfileId"] = json!(1);
    let created = send(
        &app,
        "POST",
        "/api/v5/importlist?skipTesting=true",
        Some(list),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v5/importlist", created.status, &created.body);
    assert_eq!(created.body["shouldMonitor"], "firstSeason");
    assert_eq!(created.body["seriesType"], "anime");
    assert_eq!(created.body["tagExisting"], "sync");
    assert_eq!(created.body["listType"], "plex");
    let id = created.body["id"].as_i64().unwrap();
    let detail = send(&app, "GET", &format!("/api/v5/tag/detail/{tag}"), None).await;
    assert_eq!(detail.body["importListIds"], json!([id]));
    let listed = send(&app, "GET", "/api/v5/importlist", None).await;
    spec.check("get", "/api/v5/importlist", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 1);

    // Upstream's `ImportListBulkResourceMapper` applies the language and
    // `tagExisting` too, keeping what isn't sent.
    let bulk = send(
        &app,
        "PUT",
        "/api/v5/importlist/bulk",
        Some(json!({"ids": [id], "tagExisting": "add", "language": {"id": 2, "name": "French"}})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v5/importlist/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body[0]["tagExisting"], "add", "{}", bulk.body);
    assert_eq!(
        bulk.body[0]["language"],
        json!({"id": 2, "name": "French"}),
        "{}",
        bulk.body
    );
    assert_eq!(
        bulk.body[0]["seriesType"], "anime",
        "unsent fields are kept"
    );
    let stored = send(&app, "GET", &format!("/api/v5/importlist/{id}"), None).await;
    assert_eq!(stored.body["tagExisting"], "add", "stored: {}", stored.body);
    assert_eq!(stored.body["language"]["id"], 2, "stored: {}", stored.body);
    let bad = send(
        &app,
        "PUT",
        "/api/v5/importlist/bulk",
        Some(json!({"ids": [id], "tagExisting": "sometimes"})),
    )
    .await;
    assert_eq!(
        bad.status,
        StatusCode::BAD_REQUEST,
        "not a TagExistingType: {}",
        bad.body
    );

    let deleted = send(&app, "DELETE", &format!("/api/v5/importlist/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
}

/// Runs the `ImportListSync` command `id` as the worker would.
async fn run_list_sync(pool: &PgPool, fake: &FakeTmdb, id: i64) -> String {
    let command = commands::get(pool, i32::try_from(id).unwrap())
        .await
        .unwrap()
        .unwrap();
    denkeeper_server::import_lists::list_sync::import_list_sync(
        pool,
        Some(&tmdb_client(fake)),
        None,
        &command,
    )
    .await
    .unwrap()
    .unwrap()
}

async fn series_tags(pool: &PgPool, series: i32) -> Vec<i32> {
    sqlx::query_scalar("SELECT tag_id FROM series_tags WHERE series_id = $1 ORDER BY tag_id")
        .bind(series)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// D47: a custom list (served by the fake TMDB's server) with a series in
/// the library, a new one, an excluded one and one TMDB doesn't know; then
/// the list loses the library's series and the clean library tags it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_list_sync_adds_tags_excludes_and_cleans(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let fake = show.fake;
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&fake)));
    let (_disk, root) = root_folder(&app).await;
    let new_show = 900_002;
    fake.serve(
        &format!("/tv/{new_show}"),
        json!({
            "id": new_show, "name": "Listed Agents", "original_name": "Listed Agents",
            "status": "Continuing", "first_air_date": "2010-01-01", "original_language": "en",
            "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": 70002, "imdb_id": "tt0000002"}
        }),
    );
    fake.serve(
        "/find/70002",
        json!({"tv_results": [{"id": new_show, "name": "Listed Agents"}]}),
    );
    fake.serve("/find/79999", json!({"tv_results": []}));
    let excluded = send(
        &app,
        "POST",
        "/api/v5/importlistexclusion",
        Some(json!({"title": "Excluded Agents", "tmdbId": 900_003})),
    )
    .await;
    assert_eq!(excluded.status, StatusCode::CREATED, "{}", excluded.body);
    let all_items = json!([
        {"title": "Possible Agents", "tvdbId": 70001},
        {"title": "Listed Agents", "tvdbId": 70002},
        {"title": "Excluded Agents", "tmdbId": 900_003},
        {"title": "Unknown Agents", "tvdbId": 79999}
    ]);
    fake.serve("/mylist", all_items);
    let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('listed') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let gone: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('gone') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut list = json!({
        "name": "Mine", "implementation": "CustomImport", "configContract": "CustomSettings",
        "enableAutomaticAdd": true, "searchForMissingEpisodes": false, "shouldMonitor": "all",
        "monitorNewItems": "all", "rootFolderPath": root, "qualityProfileId": 1,
        "seriesType": "standard", "seasonFolder": true, "tagExisting": "sync", "tags": [tag],
        "fields": [{"name": "baseUrl", "value": format!("{}/mylist", fake.base_url)}]
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/importlist?skipTesting=true",
        Some(list.clone()),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let list_id = created.body["id"].as_i64().unwrap();
    list["id"] = json!(list_id);
    let on_add: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'ImportListSync' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        on_add,
        json!({"definitionId": list_id}),
        "a new list syncs now"
    );

    // The settings: disabled by default; keepAndTag needs a tag.
    let settings = send(&app, "GET", "/api/v5/settings/importlist", None).await;
    spec.check(
        "get",
        "/api/v5/settings/importlist",
        settings.status,
        &settings.body,
    );
    assert_eq!(
        settings.body,
        json!({"id": 1, "listSyncLevel": "disabled", "listSyncTag": 0})
    );
    let by_id = send(&app, "GET", "/api/v5/settings/importlist/3", None).await;
    spec.check(
        "get",
        "/api/v5/settings/importlist/{id}",
        by_id.status,
        &by_id.body,
    );
    assert_eq!(by_id.body["id"], 3, "upstream answers with the id asked");
    let no_tag = send(
        &app,
        "PUT",
        "/api/v5/settings/importlist/1",
        Some(json!({"id": 1, "listSyncLevel": "keepAndTag", "listSyncTag": 0})),
    )
    .await;
    assert_eq!(no_tag.status, StatusCode::BAD_REQUEST);
    assert_eq!(no_tag.body[0]["propertyName"], "ListSyncTag");
    assert_eq!(no_tag.body[0]["errorMessage"], "Tag must be specified");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/importlist/1",
        Some(json!({"id": 1, "listSyncLevel": "KEEPANDTAG", "listSyncTag": gone})),
    )
    .await;
    spec.check(
        "put",
        "/api/v5/settings/importlist/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(saved.body["listSyncLevel"], "keepAndTag");
    assert_eq!(saved.body["listSyncTag"], gone);

    // First sync: one series added with the list's options, the library's
    // series tagged, the excluded and unknown ones left.
    let queued = send(
        &app,
        "POST",
        "/api/v5/command",
        Some(json!({"name": "ImportListSync"})),
    )
    .await;
    assert_eq!(queued.status, StatusCode::CREATED, "{}", queued.body);
    let message = run_list_sync(&pool, &fake, queued.body["id"].as_i64().unwrap()).await;
    assert_eq!(
        message,
        "Import List Sync Completed. Items found: 4, Series added: 1"
    );
    let added: (i32, String, bool) =
        sqlx::query_as("SELECT id, path, monitored FROM series WHERE title = 'Listed Agents'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        added.1.starts_with(&root),
        "added under the list's root folder: {}",
        added.1
    );
    assert!(added.2, "monitored as the list says");
    assert_eq!(series_tags(&pool, added.0).await, [tag]);
    assert_eq!(series_tags(&pool, show.series).await, [tag]);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM series")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 2, "the excluded and unknown items were not added");
    let refresh: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name = 'RefreshSeries' AND body->'seriesIds' = $1",
    )
    .bind(json!([added.0]))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(refresh, 1, "the added series is refreshed");

    // Within the custom list's six hours, a scheduled sync doesn't fetch it.
    let again = send(
        &app,
        "POST",
        "/api/v5/command",
        Some(json!({"name": "ImportListSync"})),
    )
    .await;
    let message = run_list_sync(&pool, &fake, again.body["id"].as_i64().unwrap()).await;
    assert_eq!(
        message,
        "Import List Sync Completed. Items found: 0, Series added: 0"
    );

    // The list drops the library's series; changing the list queues a sync
    // of it alone, now.
    fake.serve(
        "/mylist",
        json!([
            {"title": "Listed Agents", "tvdbId": 70002},
            {"title": "Unknown Agents", "tvdbId": 79999}
        ]),
    );
    list["name"] = json!("Mine, renamed");
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v5/importlist/{list_id}?skipTesting=true"),
        Some(list.clone()),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    // The change's sync is the one queued when the list was added, still
    // waiting: an identical queued command is reused.
    let queued_id: i32 = sqlx::query_scalar(
        "SELECT id FROM commands WHERE name = 'ImportListSync' AND body = $1 AND status = 'queued'",
    )
    .bind(json!({"definitionId": list_id}))
    .fetch_one(&pool)
    .await
    .unwrap();
    let message = run_list_sync(&pool, &fake, queued_id.into()).await;
    assert_eq!(
        message,
        "Import List Sync Completed. Items found: 2, Series added: 0"
    );
    let unknown_asked = fake
        .seen()
        .iter()
        .filter(|seen| seen.path == "/find/79999")
        .count();
    assert_eq!(unknown_asked, 1, "TMDB's miss is kept with the items");
    assert_eq!(
        series_tags(&pool, show.series).await,
        [gone],
        "the sync tag left and the clean library tagged it"
    );
    assert_eq!(series_tags(&pool, added.0).await, [tag]);
    let pending: bool = sqlx::query_scalar(
        "SELECT has_removed_item_since_last_clean FROM import_list_status WHERE import_list_id = $1",
    )
    .bind(list_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(!pending, "the clean marks the lists cleaned");

    // A failing list backs off and keeps its items.
    fake.fail_next(&[StatusCode::INTERNAL_SERVER_ERROR]);
    let message = run_list_sync(&pool, &fake, queued_id.into()).await;
    assert_eq!(
        message,
        "Import List Sync Completed. Items found: 0, Series added: 0"
    );
    let (level, kept): (i32, i64) = sqlx::query_as(
        "SELECT escalation_level, (SELECT count(*) FROM import_list_items WHERE import_list_id = $1)
         FROM import_list_status WHERE import_list_id = $1",
    )
    .bind(list_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((level, kept), (1, 2));
}

/// D47: two lists holding the same series each give their tags, to a
/// series added by the sync and to one already in the library; TMDB is
/// asked once for an item both lists hold.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_lists_holding_the_same_series_each_tag_it(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let fake = show.fake;
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&fake)));
    let (_disk, root) = root_folder(&app).await;
    let new_show = 900_002;
    fake.serve(
        &format!("/tv/{new_show}"),
        json!({
            "id": new_show, "name": "Listed Agents", "original_name": "Listed Agents",
            "status": "Continuing", "first_air_date": "2010-01-01", "original_language": "en",
            "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": 70002}
        }),
    );
    fake.serve(
        "/find/70002",
        json!({"tv_results": [{"id": new_show, "name": "Listed Agents"}]}),
    );
    let both = json!([
        {"title": "Possible Agents", "tvdbId": 70001},
        {"title": "Listed Agents", "tvdbId": 70002}
    ]);
    fake.serve("/one", both.clone());
    fake.serve("/two", both);
    let mut tags = Vec::new();
    for (label, path) in [("one", "/one"), ("two", "/two")] {
        let tag: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ($1) RETURNING id")
            .bind(label)
            .fetch_one(&pool)
            .await
            .unwrap();
        tags.push(tag);
        let created = send(
            &app,
            "POST",
            "/api/v5/importlist?skipTesting=true",
            Some(json!({
                "name": label, "implementation": "CustomImport", "configContract": "CustomSettings",
                "enableAutomaticAdd": true, "shouldMonitor": "all", "monitorNewItems": "all",
                "rootFolderPath": root, "qualityProfileId": 1, "seriesType": "standard",
                "seasonFolder": true, "tagExisting": "add", "tags": [tag],
                "fields": [{"name": "baseUrl", "value": format!("{}{path}", fake.base_url)}]
            })),
        )
        .await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    }
    let queued = send(
        &app,
        "POST",
        "/api/v5/command",
        Some(json!({"name": "ImportListSync"})),
    )
    .await;
    let message = run_list_sync(&pool, &fake, queued.body["id"].as_i64().unwrap()).await;
    assert_eq!(
        message,
        "Import List Sync Completed. Items found: 4, Series added: 1"
    );
    let added: i32 = sqlx::query_scalar("SELECT id FROM series WHERE title = 'Listed Agents'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(series_tags(&pool, added).await, tags);
    assert_eq!(series_tags(&pool, show.series).await, tags);
    let asked = fake
        .seen()
        .iter()
        .filter(|seen| seen.path == "/find/70002")
        .count();
    assert_eq!(asked, 1, "one TMDB lookup for the item both lists hold");
}

/// D49: `moveFiles=true` keeps the path, records the new one as pending and
/// queues `MoveSeries`, which moves the folder and sets the path;
/// `deleteFiles=true` deletes the folder after the series.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_folders_move_and_are_deleted_on_request(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let (_disk, root) = root_folder(&app).await;
    let old = format!("{root}/Possible Agents");
    let new = format!("{root}/Moved/Possible Agents");
    std::fs::create_dir_all(format!("{old}/Season 1")).unwrap();
    std::fs::write(format!("{old}/Season 1/s01e01.mkv"), b"video").unwrap();
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(&old)
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let path = format!("/api/v5/series/{}", show.series);
    let mut series = send(&app, "GET", &path, None).await.body;
    series["path"] = json!(new);
    let moved = send(
        &app,
        "PUT",
        &format!("{path}?moveFiles=true"),
        Some(series.clone()),
    )
    .await;
    assert_eq!(moved.status, StatusCode::ACCEPTED, "{}", moved.body);
    spec.check("put", "/api/v5/series/{id}", moved.status, &moved.body);
    assert_eq!(
        moved.body["path"],
        json!(old),
        "the path changes once moved"
    );
    assert_eq!(moved.body["pendingPath"], json!(new));
    let (command, body): (i32, Value) =
        sqlx::query_as("SELECT id, body FROM commands WHERE name = 'MoveSeries'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        body,
        json!({"seriesId": show.series, "sourcePath": old, "destinationPath": new})
    );

    // A second path change while the move is pending changes nothing.
    series["path"] = json!(format!("{root}/Elsewhere"));
    let waiting = send(&app, "PUT", &path, Some(series.clone())).await;
    assert_eq!(waiting.body["path"], json!(old));

    let command = commands::get(&pool, command).await.unwrap().unwrap();
    let message = denkeeper_server::import::series_folder::move_series(&pool, &command)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(message, format!("Moved to {new}"));
    assert!(
        !std::path::Path::new(&old).exists(),
        "the old folder is gone"
    );
    assert_eq!(
        std::fs::read(format!("{new}/Season 1/s01e01.mkv")).unwrap(),
        b"video"
    );
    let after = send(&app, "GET", &path, None).await.body;
    assert_eq!(after["path"], json!(new));
    assert!(after.get("pendingPath").is_none(), "{after}");

    // A move whose folder is gone fails back to the old path.
    sqlx::query("UPDATE series SET pending_path = $1 WHERE id = $2")
        .bind(format!("{root}/Third"))
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    std::fs::write(format!("{root}/Third"), b"a file, not a folder").unwrap();
    let mut failing = command.clone();
    failing.body = json!({"seriesId": show.series, "sourcePath": new, "destinationPath": format!("{root}/Third/x")});
    let failed = denkeeper_server::import::series_folder::move_series(&pool, &failing).await;
    assert!(failed.is_err(), "the move can't make its folder");
    let after = send(&app, "GET", &path, None).await.body;
    assert_eq!(after["path"], json!(new), "back to where the files are");
    assert!(after.get("pendingPath").is_none(), "{after}");

    // Deleting with deleteFiles removes the folder after the series.
    let deleted = send(&app, "DELETE", &format!("{path}?deleteFiles=true"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let mut gone = false;
    for _ in 0..50 {
        if !std::path::Path::new(&new).exists() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone, "the series folder is deleted");
    assert!(
        std::path::Path::new(&root).is_dir(),
        "its root folder stays"
    );
}

/// D50: `/api/v5/episodefile` lists, edits and deletes files.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn episode_files_are_listed_edited_and_deleted(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let (_disk, root) = root_folder(&app).await;
    let series_path = format!("{root}/Possible Agents");
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(&series_path)
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();

    let neither = send(&app, "GET", "/api/v5/episodefile", None).await;
    assert_eq!(neither.status, StatusCode::BAD_REQUEST);
    let by_series = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(by_series.status, StatusCode::OK, "{}", by_series.body);
    spec.check(
        "get",
        "/api/v5/episodefile",
        by_series.status,
        &by_series.body,
    );
    let file = &by_series.body[0];
    assert_eq!(file["id"], show.file);
    assert_eq!(file["seasonNumber"], 1);
    assert_eq!(file["relativePath"], "Season 1/s01e01.mkv");
    assert_eq!(file["path"], format!("{series_path}/Season 1/s01e01.mkv"));
    assert_eq!(file["releaseGroup"], "GRP");
    let by_ids = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?episodeFileIds={}", show.file),
        None,
    )
    .await;
    assert_eq!(by_ids.body, by_series.body);
    let unknown_series = send(&app, "GET", "/api/v5/episodefile?seriesId=999", None).await;
    assert_eq!(unknown_series.status, StatusCode::NOT_FOUND);
    let path = format!("/api/v5/episodefile/{}", show.file);
    let one = send(&app, "GET", &path, None).await;
    spec.check("get", "/api/v5/episodefile/{id}", one.status, &one.body);
    assert_eq!(&one.body, file);
    assert_eq!(
        send(&app, "GET", "/api/v5/episodefile/999", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // A single PUT sets quality, group and a scene name that is one.
    let quality = json!({"quality": {"id": 4, "name": "HDTV-720p", "source": "television", "resolution": 720},
                         "revision": {"version": 1, "real": 0, "isRepack": false}});
    let mut edit = one.body.clone();
    edit["quality"] = quality.clone();
    edit["releaseGroup"] = json!("NEW");
    edit["sceneName"] = json!("not a scene name");
    let saved = send(&app, "PUT", &path, Some(edit.clone())).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v5/episodefile/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["quality"], quality);
    assert_eq!(saved.body["releaseGroup"], "NEW");
    assert!(saved.body.get("sceneName").is_none(), "{}", saved.body);
    edit["sceneName"] = json!("Possible.Agents.S01E01.720p.HDTV.x264-NEW");
    let scene = send(&app, "PUT", &path, Some(edit)).await;
    assert_eq!(
        scene.body["sceneName"],
        "Possible.Agents.S01E01.720p.HDTV.x264-NEW"
    );

    // Bulk: languages (never Original), flags, release type.
    let bulk = send(
        &app,
        "PUT",
        "/api/v5/episodefile/bulk",
        Some(json!([{
            "id": show.file,
            "languages": [{"id": 1, "name": "English"}, {"id": -2, "name": "Original"}],
            "indexerFlags": 8,
            "releaseType": "SingleEpisode"
        }, {"id": 999}])),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v5/episodefile/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body.as_array().unwrap().len(), 1);
    assert_eq!(
        bulk.body[0]["languages"],
        json!([{"id": 1, "name": "English"}])
    );
    assert_eq!(bulk.body[0]["indexerFlags"], 8);
    assert_eq!(bulk.body[0]["releaseType"], "singleEpisode");

    // Delete: refused while the root folder is empty (an unmounted disk).
    let refused = send(&app, "DELETE", &path, None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    std::fs::create_dir_all(format!("{series_path}/Season 1")).unwrap();
    std::fs::write(format!("{series_path}/Season 1/s01e01.mkv"), b"video").unwrap();
    let deleted = send(&app, "DELETE", &path, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    assert!(
        !std::path::Path::new(&format!("{series_path}/Season 1/s01e01.mkv")).exists(),
        "the file is gone from disk"
    );
    assert_eq!(
        send(&app, "GET", &path, None).await.status,
        StatusCode::NOT_FOUND
    );
    let episode = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    assert_eq!(episode.body["hasFile"], false);
    let (event, reason): (String, Value) = sqlx::query_as(
        "SELECT event_type::text, data->'reason' FROM history WHERE episode_id = $1",
    )
    .bind(show.first)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (event.as_str(), reason),
        ("episodeFileDeleted", json!("Manual"))
    );
    let none_left = send(
        &app,
        "DELETE",
        "/api/v5/episodefile/bulk",
        Some(json!({"episodeFileIds": [show.file, 999]})),
    )
    .await;
    assert_eq!(none_left.status, StatusCode::NO_CONTENT);
}

/// A file's quality and languages are checked before they are stored: an
/// unknown quality id, a bare `Quality` or an unknown language is refused
/// and the file keeps what it had (a stored quality that maps to none
/// would read as no file to the judges); a valid quality is stored whole.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn episode_file_edits_refuse_unknown_qualities_and_languages(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let path = format!("/api/v5/episodefile/{}", show.file);
    let before = send(&app, "GET", &path, None).await;
    assert_eq!(before.status, StatusCode::OK, "{}", before.body);

    for quality in [
        json!({"quality": {"id": 9999}}),
        json!({"id": 4, "name": "HDTV-720p", "source": "television", "resolution": 720}),
    ] {
        let mut edit = before.body.clone();
        edit["quality"] = quality.clone();
        let refused = send(&app, "PUT", &path, Some(edit)).await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{quality}: {}",
            refused.body
        );
        assert_eq!(
            refused.body[0]["propertyName"], "Quality",
            "{}",
            refused.body
        );
    }
    let bulk_quality = send(
        &app,
        "PUT",
        "/api/v5/episodefile/bulk",
        Some(json!([{"id": show.file, "quality": {"quality": {"id": 9999}}}])),
    )
    .await;
    assert_eq!(
        bulk_quality.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bulk_quality.body
    );
    let bulk_language = send(
        &app,
        "PUT",
        "/api/v5/episodefile/bulk",
        Some(json!([{"id": show.file, "languages": [{"id": 9999, "name": "Klingon"}]}])),
    )
    .await;
    assert_eq!(
        bulk_language.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bulk_language.body
    );
    assert_eq!(
        bulk_language.body[0]["propertyName"], "Languages",
        "{}",
        bulk_language.body
    );
    let unchanged = send(&app, "GET", &path, None).await;
    assert_eq!(
        unchanged.body, before.body,
        "the refused edits stored nothing"
    );

    // A valid quality sent with only its id is stored as the whole model.
    let mut edit = before.body.clone();
    edit["quality"] = json!({"quality": {"id": 4}, "revision": {"version": 2}});
    let saved = send(&app, "PUT", &path, Some(edit)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v5/episodefile/{id}", saved.status, &saved.body);
    let whole = json!({
        "quality": {"id": 4, "name": "HDTV-720p", "source": "television", "resolution": 720},
        "revision": {"version": 2, "real": 0, "isRepack": false}
    });
    assert_eq!(saved.body["quality"], whole, "{}", saved.body);
    let stored: Value = sqlx::query_scalar("SELECT quality FROM episode_files WHERE id = $1")
        .bind(show.file)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, whole, "the stored quality is the whole model");
}

/// D52: `/api/v5/series/editor` edits and deletes series in bulk.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_are_edited_and_deleted_in_bulk(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let (_old_disk, old_root) = root_folder(&app).await;
    let (_new_disk, new_root) = root_folder(&app).await;
    let mut connection = pool.acquire().await.unwrap();
    let other = library::insert_series(
        &mut connection,
        &NewSeries {
            title: "Other Agents".to_owned(),
            sort_title: "other agents".to_owned(),
            clean_title: "otheragents".to_owned(),
            title_slug: "other-agents".to_owned(),
            path: format!("{old_root}/Other Agents"),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: SeriesType::Standard,
            quality_profile_id: 1,
            monitored: true,
            season_folder: true,
        },
    )
    .await
    .unwrap();
    library::set_series_external_id(&mut connection, other, ExternalProvider::Tmdb, "900002")
        .await
        .unwrap();
    drop(connection);
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(format!("{old_root}/Possible Agents"))
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let tags: Vec<i32> =
        sqlx::query_scalar("INSERT INTO tags (label) VALUES ('a'), ('b') RETURNING id")
            .fetch_all(&pool)
            .await
            .unwrap();
    let ids = json!([show.series, other]);
    let edit = |body: Value| {
        let app = app.clone();
        async move { send(&app, "PUT", "/api/v5/series/editor", Some(body)).await }
    };

    let invalid = edit(json!({"seriesIds": ids, "rootFolderPath": "/nowhere", "qualityProfileId": 999, "tags": [999]})).await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let codes: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorCode"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        [
            "RootFolderExistsValidator",
            "QualityProfileExistsValidator",
            "TagExistsValidator"
        ]
    );

    let changed = edit(
        json!({"seriesIds": ids, "monitored": false, "seriesType": "anime",
                               "tags": [tags[0], tags[1]], "applyTags": "add"}),
    )
    .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
    spec.check(
        "put",
        "/api/v5/series/editor",
        changed.status,
        &changed.body,
    );
    for series in changed.body.as_array().unwrap() {
        assert_eq!(series["monitored"], false);
        assert_eq!(series["seriesType"], "anime");
        assert_eq!(series["tags"], json!(tags));
        assert_eq!(series["seasonFolder"], true, "untouched");
    }
    let removed =
        edit(json!({"seriesIds": [other], "tags": [tags[0]], "applyTags": "remove"})).await;
    assert_eq!(removed.body[0]["tags"], json!([tags[1]]));
    let replaced =
        edit(json!({"seriesIds": [other], "tags": [tags[0]], "applyTags": "replace"})).await;
    assert_eq!(replaced.body[0]["tags"], json!([tags[0]]));

    // A new root folder: the path only, the folder name kept.
    let rooted = edit(json!({"seriesIds": [other], "rootFolderPath": new_root})).await;
    assert_eq!(rooted.body[0]["path"], format!("{new_root}/Other Agents"));
    // With moveFiles: a move is queued per series, the path waits.
    let moving =
        edit(json!({"seriesIds": [show.series], "rootFolderPath": new_root, "moveFiles": true}))
            .await;
    assert_eq!(moving.status, StatusCode::OK, "{}", moving.body);
    assert_eq!(
        moving.body[0]["path"],
        format!("{old_root}/Possible Agents")
    );
    assert_eq!(
        moving.body[0]["pendingPath"],
        format!("{new_root}/Possible Agents")
    );
    let moves: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'MoveSeries'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        moves,
        [
            json!({"seriesId": show.series, "sourcePath": format!("{old_root}/Possible Agents"),
                "destinationPath": format!("{new_root}/Possible Agents")})
        ]
    );

    let deleted = send(
        &app,
        "DELETE",
        "/api/v5/series/editor",
        Some(json!({"seriesIds": [other, 999], "addImportListExclusion": true})),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let left: Vec<i64> = send(&app, "GET", "/api/v5/series", None)
        .await
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|series| series["id"].as_i64().unwrap())
        .collect();
    assert_eq!(left, [i64::from(show.series)]);
    let excluded: Vec<String> = sqlx::query_scalar("SELECT title FROM import_list_exclusions")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(excluded, ["Other Agents"]);
}

/// D54: media management settings; deleted files and folders go to the
/// recycle bin, and a deleted file's episodes are unmonitored on request.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn media_management_settings_recycle_and_unmonitor(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let (_disk, root) = root_folder(&app).await;
    let bin_disk = tempfile::tempdir().unwrap();
    let bin = bin_disk.path().to_str().unwrap().to_owned();
    let series_path = format!("{root}/Possible Agents");
    std::fs::create_dir_all(format!("{series_path}/Season 1")).unwrap();
    std::fs::write(format!("{series_path}/Season 1/s01e01.mkv"), b"video").unwrap();
    std::fs::write(format!("{series_path}/poster.jpg"), b"image").unwrap();
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(&series_path)
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();

    let defaults = send(&app, "GET", "/api/v5/settings/mediamanagement", None).await;
    spec.check(
        "get",
        "/api/v5/settings/mediamanagement",
        defaults.status,
        &defaults.body,
    );
    assert_eq!(defaults.body["recycleBin"], "");
    assert_eq!(defaults.body["recycleBinCleanupDays"], 7);
    assert_eq!(
        defaults.body["downloadPropersAndRepacks"],
        "preferAndUpgrade"
    );
    assert_eq!(defaults.body["copyUsingHardlinks"], true);
    assert_eq!(defaults.body["minimumFreeSpaceWhenImporting"], 100);

    let mut bad = defaults.body.clone();
    bad["chmodFolder"] = json!("644");
    bad["recycleBin"] = json!("/nowhere/bin");
    bad["minimumFreeSpaceWhenImporting"] = json!(50);
    bad["userRejectedExtensions"] = json!("zip, .mkv, exe");
    bad["seasonPackUpgradeThreshold"] = json!(150);
    let refused = send(&app, "PUT", "/api/v5/settings/mediamanagement/1", Some(bad)).await;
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
            "Must contain a valid Unix permissions octal",
            "Path '/nowhere/bin' does not exist",
            "'Minimum Free Space When Importing' must be greater than or equal to '100'.",
            "Rejected extensions may not include valid archive extensions: .zip",
            "Rejected extensions may not include valid media file extensions: .mkv",
            "'Season Pack Upgrade Threshold' must be between 0 and 100. You entered 150.",
        ]
    );
    let mut root_as_bin = defaults.body.clone();
    root_as_bin["recycleBin"] = json!(root);
    let refused = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(root_as_bin),
    )
    .await;
    assert_eq!(refused.body[0]["errorCode"], "RootFolderValidator");

    // D181: every library's folders count, not only the shows'.
    let movies_disk = tempfile::tempdir().unwrap();
    let movies_parent = movies_disk.path().to_str().unwrap().to_owned();
    let movie_root = format!("{movies_parent}/movies");
    std::fs::create_dir_all(&movie_root).unwrap();
    let added = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movie_root})),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    for (candidate, code) in [
        (&movie_root, "RootFolderValidator"),
        (&movies_parent, "RootFolderAncestorValidator"),
    ] {
        let mut movies_bin = defaults.body.clone();
        movies_bin["recycleBin"] = json!(candidate);
        let refused = send(
            &app,
            "PUT",
            "/api/v5/settings/mediamanagement/1",
            Some(movies_bin),
        )
        .await;
        assert_eq!(refused.body[0]["errorCode"], code, "{candidate}");
    }

    let mut chosen = defaults.body.clone();
    chosen["recycleBin"] = json!(bin);
    chosen["autoUnmonitorPreviouslyDownloadedEpisodes"] = json!(true);
    chosen["downloadPropersAndRepacks"] = json!("DONOTPREFER");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(chosen),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v5/settings/mediamanagement/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["downloadPropersAndRepacks"], "doNotPrefer");
    let again = send(&app, "GET", "/api/v5/settings/mediamanagement/4", None).await;
    assert_eq!(again.body["id"], 4);
    assert_eq!(again.body["recycleBin"], bin);

    // A deleted file goes to the recycle bin; its episode is unmonitored.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/episodefile/{}", show.file),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    assert_eq!(
        std::fs::read(format!("{bin}/Possible Agents/Season 1/s01e01.mkv")).unwrap(),
        b"video"
    );
    let episode = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    assert_eq!(episode.body["monitored"], false);

    // The series' folder follows it there; the notice says so.
    let _receiver = hear_everything(&app).await;
    let gone = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}?deleteFiles=true", show.series),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    let notices = queued_notices(&pool).await;
    let delete = notices
        .iter()
        .find(|(event, _)| event == "SeriesDelete")
        .unwrap();
    assert_eq!(
        delete.1["deletedFiles"], true,
        "Sonarr's DeletedFiles: {}",
        delete.1
    );
    let mut moved = false;
    for _ in 0..50 {
        if std::path::Path::new(&format!("{bin}/Possible Agents/poster.jpg")).is_file() {
            moved = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(moved, "the folder is in the recycle bin");
    assert!(!std::path::Path::new(&series_path).exists());

    // No root folder in the bin, of any library (upstream's
    // `RecycleBinValidator`).
    std::fs::create_dir_all(format!("{bin}/inside")).unwrap();
    for route in ["/api/v5/rootfolder", "/api/v3/rootfolder"] {
        let refused = send(
            &app,
            "POST",
            route,
            Some(json!({"path": format!("{bin}/inside")})),
        )
        .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{route}");
        assert_eq!(refused.body[0]["errorCode"], "RecycleBinValidator");
    }
    // A bin that came to hold a library folder anyway is never cleaned.
    std::fs::write(format!("{bin}/inside/old.mkv"), b"video").unwrap();
    sqlx::query("UPDATE root_folders SET path = $1 WHERE library = 'movies'")
        .bind(format!("{bin}/inside"))
        .execute(&pool)
        .await
        .unwrap();
    let refused = denkeeper_server::import::recycle_bin::clean_up_recycle_bin(&pool).await;
    assert!(refused.is_err(), "the cleanup refuses");
    assert!(std::path::Path::new(&format!("{bin}/inside/old.mkv")).is_file());
}

/// D55: the UI settings, kept with upstream's defaults and rules.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn ui_settings_are_validated_and_kept(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let defaults = send(&app, "GET", "/api/v5/settings/ui", None).await;
    spec.check(
        "get",
        "/api/v5/settings/ui",
        defaults.status,
        &defaults.body,
    );
    assert_eq!(defaults.body["shortDateFormat"], "MMM D YYYY");
    assert_eq!(defaults.body["headerColor"], "fullColor");
    assert_eq!(defaults.body["uiLanguage"], 1);
    let mut bad = defaults.body.clone();
    bad["uiLanguage"] = json!(0);
    bad["headerColor"] = json!("rainbow");
    let refused = send(&app, "PUT", "/api/v5/settings/ui/1", Some(bad)).await;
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
            "The UI Language value cannot be less than 1",
            "Header Color must be 'gradient' or 'fullColor'"
        ],
        "0 is Unknown, a language, as upstream's"
    );
    let mut unknown = defaults.body.clone();
    unknown["uiLanguage"] = json!(9999);
    let refused = send(&app, "PUT", "/api/v5/settings/ui/1", Some(unknown)).await;
    assert_eq!(refused.body[0]["errorMessage"], "Invalid UI Language value");
    let mut chosen = defaults.body.clone();
    chosen["firstDayOfWeek"] = json!(1);
    chosen["timeFormat"] = json!("HH:mm");
    chosen["theme"] = json!("dark");
    let saved = send(&app, "PUT", "/api/v5/settings/ui/1", Some(chosen)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v5/settings/ui/{id}", saved.status, &saved.body);
    let again = send(&app, "GET", "/api/v5/settings/ui/2", None).await;
    spec.check("get", "/api/v5/settings/ui/{id}", again.status, &again.body);
    assert_eq!(
        (
            again.body["id"].clone(),
            again.body["firstDayOfWeek"].clone(),
            again.body["timeFormat"].clone(),
            again.body["theme"].clone()
        ),
        (json!(2), json!(1), json!("HH:mm"), json!("dark"))
    );
}

/// D56: the general settings (option B): sign-in and the account change
/// at once, the stored-only fields are kept, the API key can't change and
/// config file fields need a config file.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn general_settings_follow_option_b(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    // The settings row the server creates at start with the API key (D11).
    denkeeper_db::host_settings::api_key(&pool).await.unwrap();
    denkeeper_db::auth::create_user(&pool, "owner", "old-hash")
        .await
        .unwrap();
    let current = send(&app, "GET", "/api/v5/settings/general", None).await;
    spec.check(
        "get",
        "/api/v5/settings/general",
        current.status,
        &current.body,
    );
    assert_eq!(current.body["port"], 0, "no TCP listener recorded");
    assert_eq!(current.body["urlBase"], "");
    assert_eq!(current.body["authenticationMethod"], "forms");
    assert_eq!(current.body["username"], "owner");
    assert_eq!(current.body["password"], "");
    assert_eq!(current.body["apiKey"], KEY);
    assert_eq!(current.body["instanceName"], "Sonarr");

    let mut bad = current.body.clone();
    bad["apiKey"] = json!("another-key");
    bad["authenticationMethod"] = json!("none");
    bad["password"] = json!("new secret");
    bad["passwordConfirmation"] = json!("typo");
    bad["allowedHosts"] = json!("denkeeper.lan, http://denkeeper.lan:8989");
    bad["logLevel"] = json!("loud");
    let refused = send(&app, "PUT", "/api/v5/settings/general/1", Some(bad)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let properties: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(
        properties,
        [
            "ApiKey",
            "AuthenticationMethod",
            "PasswordConfirmation",
            "AllowedHosts",
            "LogLevel"
        ]
    );

    let mut moved = current.body.clone();
    moved["urlBase"] = json!("/tv");
    let no_file = send(&app, "PUT", "/api/v5/settings/general/1", Some(moved)).await;
    assert_eq!(no_file.status, StatusCode::BAD_REQUEST);
    assert!(
        no_file.body["message"]
            .as_str()
            .unwrap()
            .contains("--config"),
        "{}",
        no_file.body
    );

    // Allowed hosts are `server.allowed_hosts` (D180): `GET` shows what
    // runs, not a value a client saved before, and a change needs the file.
    denkeeper_db::client_settings::save_general_settings(
        &pool,
        &json!({"allowedHosts": "stale.lan"}),
    )
    .await
    .unwrap();
    let shown = send(&app, "GET", "/api/v5/settings/general", None).await;
    assert_eq!(shown.body["allowedHosts"], "", "none running");
    let mut listed = current.body.clone();
    listed["allowedHosts"] = json!("Denkeeper.LAN; tv.lan");
    let no_file = send(&app, "PUT", "/api/v5/settings/general/1", Some(listed)).await;
    assert_eq!(no_file.status, StatusCode::BAD_REQUEST, "{}", no_file.body);
    assert!(
        no_file.body["message"]
            .as_str()
            .unwrap()
            .contains("--config"),
        "{}",
        no_file.body
    );

    // Config file fields left out keep what the file holds: the
    // resource's defaults (port 8989, no URL base) are no change, so no
    // config file is needed.
    let partial = json!({"instanceName": "Sonarr"});
    let kept = send(&app, "PUT", "/api/v5/settings/general/1", Some(partial)).await;
    assert_eq!(kept.status, StatusCode::ACCEPTED, "{}", kept.body);
    assert_eq!(kept.body["port"], 0, "still no TCP listener: {}", kept.body);

    let mut chosen = current.body.clone();
    chosen["authenticationRequired"] = json!("disabledForLocalAddresses");
    chosen["instanceName"] = json!("Home");
    chosen["proxyEnabled"] = json!(true);
    chosen["proxyHostname"] = json!("proxy.local");
    // The proxy is process-wide (D97): bypassed for every host, so the
    // tests running beside this one go direct.
    chosen["proxyBypassFilter"] = json!("*");
    chosen["password"] = json!("new secret");
    chosen["passwordConfirmation"] = json!("new secret");
    chosen["updateAutomatically"] = json!(true);
    let saved = send(&app, "PUT", "/api/v5/settings/general/1", Some(chosen)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v5/settings/general/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(
        saved.body["authenticationRequired"],
        "disabledForLocalAddresses"
    );
    assert_eq!(saved.body["password"], "", "never sent back");
    let proxy = denkeeper_http::current().expect("the proxy applies at once");
    assert_eq!(
        (proxy.host.as_str(), proxy.bypass_filter.as_str()),
        ("proxy.local", "*")
    );
    let again = send(&app, "GET", "/api/v5/settings/general/3", None).await;
    spec.check(
        "get",
        "/api/v5/settings/general/{id}",
        again.status,
        &again.body,
    );
    assert_eq!(
        (
            again.body["id"].clone(),
            again.body["instanceName"].clone(),
            again.body["proxyHostname"].clone()
        ),
        (json!(3), json!("Home"), json!("proxy.local"))
    );
    let hash: String =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE username = 'owner'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        hash.starts_with("$argon2id$"),
        "the password changed: {hash}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn naming_settings_are_validated_and_give_examples(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let naming = send(&app, "GET", "/api/v5/settings/naming", None).await;
    spec.check(
        "get",
        "/api/v5/settings/naming",
        naming.status,
        &naming.body,
    );
    assert_eq!(naming.body["renameEpisodes"], false);
    assert_eq!(naming.body["multiEpisodeStyle"], 5);
    assert_eq!(naming.body["seasonFolderFormat"], "Season {season}");

    let examples = send(&app, "GET", "/api/v5/settings/naming/examples", None).await;
    spec.check(
        "get",
        "/api/v5/settings/naming/examples",
        examples.status,
        &examples.body,
    );
    assert_eq!(
        examples.body["singleEpisodeExample"], "The.Series.Title's!.S01E01.1080p.WEBDL.x264-EVOLVE",
        "renaming off keeps the scene name"
    );
    let asked = send(
        &app,
        "GET",
        "/api/v5/settings/naming/examples?id=1&renameEpisodes=true&multiEpisodeStyle=2&standardEpisodeFormat=%7BSeries.Title%7D.S%7Bseason%3A00%7DE%7Bepisode%3A00%7D&seriesFolderFormat=%7BSeries%20TitleYear%7D&seasonFolderFormat=S%7Bseason%3A00%7D&specialsFolderFormat=",
        None,
    )
    .await;
    assert_eq!(
        asked.body["singleEpisodeExample"],
        "The.Series.Title's!.S01E01"
    );
    assert_eq!(
        asked.body["multiEpisodeExample"],
        "The.Series.Title's!.S01E01E02E03"
    );
    assert_eq!(
        asked.body["dailyEpisodeExample"],
        Value::Null,
        "no daily format given"
    );
    assert_eq!(
        asked.body["seriesFolderExample"],
        "The Series Title's! (2010)"
    );
    assert_eq!(asked.body["seasonFolderExample"], "S01");
    assert_eq!(asked.body["specialsFolderExample"], Value::Null);

    let mut changed = naming.body.clone();
    changed["renameEpisodes"] = json!(true);
    changed["multiEpisodeStyle"] = json!(9);
    changed["standardEpisodeFormat"] = json!("{Series Title}");
    changed["seasonFolderFormat"] = json!("Season");
    let invalid = send(
        &app,
        "PUT",
        "/api/v5/settings/naming/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    first_validation_failure(spec, &invalid.body);
    let messages: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "'Multi Episode Style' must be between 0 and 5. You entered 9.",
            "Must contain season and episode numbers OR Original Title",
            "Must contain season number",
        ]
    );
    // Every token there, but the names don't parse back.
    changed["multiEpisodeStyle"] = json!(5);
    changed["seasonFolderFormat"] = json!("Season {season}");
    changed["standardEpisodeFormat"] = json!("{season}{episode}");
    let unparsable = send(
        &app,
        "PUT",
        "/api/v5/settings/naming/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(
        unparsable.status,
        StatusCode::BAD_REQUEST,
        "{}",
        unparsable.body
    );
    assert_eq!(unparsable.body[0]["propertyName"], "StandardEpisodeFormat");
    assert_eq!(
        unparsable.body[0]["errorMessage"],
        "Produces invalid file names"
    );

    changed["standardEpisodeFormat"] =
        json!("{Series Title} - S{season:00}E{episode:00} - {Episode Title}");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/naming/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v5/settings/naming/{id}",
        saved.status,
        &saved.body,
    );
    let again = send(&app, "GET", "/api/v5/settings/naming/1", None).await;
    spec.check(
        "get",
        "/api/v5/settings/naming/{id}",
        again.status,
        &again.body,
    );
    assert_eq!(again.body, changed);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn remote_path_mappings_are_validated_and_kept_as_directories(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let folder = tempfile::tempdir().unwrap();
    let local = folder.path().to_str().unwrap().to_owned();

    let invalid = send(
        &app,
        "POST",
        "/api/v5/remotepathmapping",
        Some(json!({"host": "", "remotePath": " /downloads ", "localPath": "/no/such/folder"})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    first_validation_failure(spec, &invalid.body);
    let messages: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "'Host' must not be empty.",
            "Remote Path ' /downloads ' must not start with a space",
            "Remote Path ' /downloads ' must not end with a space",
            "Path '/no/such/folder' does not exist",
        ]
    );
    let root = send(
        &app,
        "POST",
        "/api/v5/remotepathmapping",
        Some(json!({"host": "seedbox", "remotePath": "/downloads", "localPath": "/"})),
    )
    .await;
    assert_eq!(root.status, StatusCode::BAD_REQUEST);

    let created = send(
        &app,
        "POST",
        "/api/v5/remotepathmapping",
        Some(json!({"host": "seedbox", "remotePath": "/downloads", "localPath": local})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v5/remotepathmapping",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.body,
        json!({"id": id, "host": "seedbox", "remotePath": "/downloads/",
               "localPath": format!("{local}/")})
    );
    let again = send(
        &app,
        "POST",
        "/api/v5/remotepathmapping",
        Some(json!({"host": "seedbox", "remotePath": "/downloads/", "localPath": local})),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.body["message"], "RemotePath already configured.");

    let updated = send(
        &app,
        "PUT",
        &format!("/api/v5/remotepathmapping/{id}"),
        Some(json!({"id": id, "host": "nas", "remotePath": r"D:\Downloads", "localPath": local})),
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/remotepathmapping/{id}",
        updated.status,
        &updated.body,
    );
    assert_eq!(updated.body["remotePath"], r"D:\Downloads\");
    let listed = send(&app, "GET", "/api/v5/remotepathmapping", None).await;
    spec.check(
        "get",
        "/api/v5/remotepathmapping",
        listed.status,
        &listed.body,
    );
    assert_eq!(listed.body.as_array().unwrap().len(), 1);
    let missing = send(
        &app,
        "PUT",
        "/api/v5/remotepathmapping/999",
        Some(json!({"host": "x", "remotePath": "/y", "localPath": local})),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/remotepathmapping/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = send(
        &app,
        "GET",
        &format!("/api/v5/remotepathmapping/{id}"),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

/// A minimal SABnzbd: the version, empty queue and history, and `addfile`
/// keeping each upload's file name.
async fn fake_sabnzbd() -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
    let uploads = Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = uploads.clone();
    let router = Router::new().route(
        "/api",
        axum::routing::any(
            move |axum::extract::RawQuery(query): axum::extract::RawQuery,
                  body: axum::body::Bytes| {
                let kept = kept.clone();
                async move {
                    let query = query.unwrap_or_default();
                    let answer = if query.contains("mode=addfile") {
                        let text = String::from_utf8_lossy(&body).to_string();
                        let name = text
                            .split("filename=\"")
                            .nth(1)
                            .and_then(|rest| rest.split('"').next())
                            .unwrap_or_default()
                            .to_owned();
                        kept.lock().unwrap().push(name);
                        json!({"status": true, "nzo_ids": ["SABnzbd_nzo_1"]})
                    } else if query.contains("mode=version") {
                        json!({"version": "4.3.2"})
                    } else if query.contains("mode=queue") {
                        json!({"queue": {"paused": false, "slots": []}})
                    } else {
                        json!({"history": {"slots": []}})
                    };
                    answer.to_string()
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (port, uploads)
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_usenet_release_goes_to_sabnzbd_as_an_nzb(pool: PgPool) {
    let show = library_with_show(&pool).await;
    sqlx::query("UPDATE episodes SET monitored = true WHERE series_id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone());
    let (port, uploads) = fake_sabnzbd().await;
    let client = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(json!({
            "name": "SABnzbd", "implementation": "Sabnzbd", "configContract": "SabnzbdSettings",
            "enable": true, "protocol": "usenet", "priority": 1, "tags": [],
            "removeCompletedDownloads": true, "removeFailedDownloads": true,
            "fields": [
                {"name": "host", "value": "127.0.0.1"}, {"name": "port", "value": port},
                {"name": "apiKey", "value": "key"}, {"name": "tvCategory", "value": "tv"}
            ]
        })),
    )
    .await;
    assert_eq!(client.status, StatusCode::CREATED, "{}", client.body);
    let fake = indexer_support::FakeIndexer::start().await;
    let mut newznab = torznab_indexer(&fake.base_url());
    newznab["name"] = json!("Usenet indexer");
    newznab["implementation"] = json!("Newznab");
    newznab["configContract"] = json!("NewznabSettings");
    let indexer = send(
        &app,
        "POST",
        "/api/v5/indexer?skipTesting=true",
        Some(newznab),
    )
    .await;
    assert_eq!(indexer.status, StatusCode::CREATED, "{}", indexer.body);
    let nzb_url = format!("{}/download/show.nzb", fake.base_url());
    fake.with(|state| {
        state.files.push((
            "show.nzb".to_owned(),
            br#"<?xml version="1.0"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file subject="a"/></nzb>"#.to_vec(),
        ));
        state.feed = format!(
            r#"<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>
<item><title>Possible.Agents.S01E03.1080p.WEB-DL-GRP</title><guid>nzb-1</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{nzb_url}" length="1073741824" type="application/x-nzb"/>
<newznab:attr name="size" value="1073741824"/></item></channel></rss>"#
        );
    });
    let message = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("RSS Sync Completed. Reports found: 1, Reports grabbed: 1")
    );
    assert_eq!(
        *uploads.lock().unwrap(),
        ["Possible.Agents.S01E03.1080p.WEB-DL-GRP.nzb"]
    );
    let (download_id, protocol): (String, String) =
        sqlx::query_as("SELECT download_id, protocol FROM tracked_downloads")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (download_id.as_str(), protocol.as_str()),
        ("SABnzbd_nzo_1", "usenet")
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn import_list_exclusions_are_paged_validated_and_added_on_delete(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool.clone());
    let path = "/api/v5/importlistexclusion";
    let empty = send(&app, "POST", path, Some(json!({"title": ""}))).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    let messages: Vec<&str> = empty
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        ["'Tvdb Id' must not be empty.", "'Title' must not be empty."]
    );

    let by_tvdb = send(
        &app,
        "POST",
        path,
        Some(json!({"tvdbId": 81189, "title": "Breaking Bad"})),
    )
    .await;
    assert_eq!(by_tvdb.status, StatusCode::CREATED, "{}", by_tvdb.body);
    spec.check("post", path, by_tvdb.status, &by_tvdb.body);
    let by_tmdb = send(
        &app,
        "POST",
        path,
        Some(json!({"tmdbId": 1399, "title": "Game of Thrones"})),
    )
    .await;
    assert_eq!(by_tmdb.status, StatusCode::CREATED);
    assert_eq!(by_tmdb.body["tvdbId"], 0);
    let again = send(
        &app,
        "POST",
        path,
        Some(json!({"tvdbId": 81189, "title": "Again"})),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        again.body[0]["errorMessage"],
        "This exclusion has already been added."
    );

    // Newest first unless asked.
    let page = send(&app, "GET", path, None).await;
    spec.check("get", path, page.status, &page.body);
    assert_eq!(page.body["totalRecords"], 2);
    assert_eq!(page.body["records"][0]["title"], "Game of Thrones");
    let by_title = send(
        &app,
        "GET",
        &format!("{path}?sortKey=title&sortDirection=ascending&pageSize=1"),
        None,
    )
    .await;
    assert_eq!(by_title.body["records"][0]["title"], "Breaking Bad");
    assert_eq!(by_title.body["records"].as_array().unwrap().len(), 1);

    let id = by_tvdb.body["id"].as_i64().unwrap();
    let one = format!("{path}/{id}");
    let updated = send(
        &app,
        "PUT",
        &one,
        Some(json!({"tvdbId": 81189, "tmdbId": 1396, "title": "Breaking Bad (2008)"})),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED);
    spec.check(
        "put",
        "/api/v5/importlistexclusion/{id}",
        updated.status,
        &updated.body,
    );
    let fetched = send(&app, "GET", &one, None).await;
    spec.check(
        "get",
        "/api/v5/importlistexclusion/{id}",
        fetched.status,
        &fetched.body,
    );
    assert_eq!(fetched.body["tmdbId"], 1396);
    assert_eq!(
        send(&app, "GET", &format!("{path}/999"), None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&app, "DELETE", &one, None).await.status,
        StatusCode::NO_CONTENT
    );
    let bulk = send(
        &app,
        "DELETE",
        &format!("{path}/bulk"),
        Some(json!({"ids": [by_tmdb.body["id"]]})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::NO_CONTENT);
    assert_eq!(send(&app, "GET", path, None).await.body["totalRecords"], 0);

    // Deleting a series can exclude it, by its ids and title.
    let library = library_with_show(&pool).await;
    let deleted = send(
        &app,
        "DELETE",
        &format!(
            "/api/v5/series/{}?addImportListExclusion=true",
            library.series
        ),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let page = send(&app, "GET", path, None).await;
    assert_eq!(page.body["records"][0]["tmdbId"], SHOW);
    assert_eq!(page.body["records"][0]["title"], "Possible Agents");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn disk_space_lists_the_disks(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let disks = send(&app, "GET", "/api/v5/diskspace", None).await;
    spec.check("get", "/api/v5/diskspace", disks.status, &disks.body);
    assert_eq!(disks.status, StatusCode::OK);
    for disk in disks.body.as_array().unwrap() {
        assert!(disk["path"].as_str().unwrap().starts_with('/'), "{disk}");
        assert!(disk["totalSpace"].as_i64().unwrap() >= disk["freeSpace"].as_i64().unwrap());
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn file_system_lists_folders_as_upstream(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let disk = tempfile::tempdir().unwrap();
    let base = disk.path().to_str().unwrap().to_owned();
    std::fs::create_dir_all(format!("{base}/Shows/Show A/Season 1")).unwrap();
    std::fs::create_dir(format!("{base}/b-folder")).unwrap();
    std::fs::create_dir(format!("{base}/@eaDir")).unwrap();
    std::fs::write(
        format!("{base}/Shows/Show A/Season 1/Show.A.S01E01.mkv"),
        b"x",
    )
    .unwrap();
    std::fs::write(format!("{base}/Shows/Show A/notes.txt"), b"notes").unwrap();
    std::fs::write(format!("{base}/readme"), b"hi").unwrap();

    // Without the trailing slash the query is cut back to its parent.
    let cut = send(
        &app,
        "GET",
        &format!("/api/v5/filesystem?path={base}/Shows"),
        None,
    )
    .await;
    spec.check("get", "/api/v5/filesystem", cut.status, &cut.body);
    let names: Vec<&str> = cut.body["directories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|folder| folder["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["b-folder", "Shows"]);
    assert_eq!(cut.body["directories"][1]["path"], format!("{base}/Shows/"));
    assert_eq!(cut.body["directories"][1]["type"], "folder");
    assert_eq!(cut.body["files"], json!([]));
    let parent = std::path::Path::new(&base)
        .parent()
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        cut.body["parent"],
        format!("{}/", parent.trim_end_matches('/'))
    );

    let with_files = send(
        &app,
        "GET",
        &format!("/api/v5/filesystem?path={base}/Shows/Show%20A&includeFiles=true&allowFoldersWithoutTrailingSlashes=true"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/filesystem",
        with_files.status,
        &with_files.body,
    );
    assert_eq!(with_files.body["parent"], format!("{base}/Shows/"));
    assert_eq!(with_files.body["directories"][0]["name"], "Season 1");
    let file = &with_files.body["files"][0];
    assert_eq!(file["name"], "notes.txt");
    assert_eq!(file["extension"], ".txt");
    assert_eq!(file["size"], 5);
    assert_eq!(file["type"], "file");

    let missing = send(
        &app,
        "GET",
        &format!("/api/v5/filesystem?path={base}/gone/"),
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::OK);
    assert_eq!(missing.body["parent"], format!("{base}/"));
    assert_eq!(missing.body["directories"], json!([]));
    let top = send(&app, "GET", "/api/v5/filesystem", None).await;
    assert_eq!(top.body["parent"], Value::Null);
    assert!(!top.body["directories"].as_array().unwrap().is_empty());

    let file_type = send(
        &app,
        "GET",
        &format!("/api/v5/filesystem/type?path={base}/readme"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/filesystem/type",
        file_type.status,
        &file_type.body,
    );
    assert_eq!(file_type.body, json!({"type": "file"}));
    let nothing = send(
        &app,
        "GET",
        &format!("/api/v5/filesystem/type?path={base}/nothing"),
        None,
    )
    .await;
    assert_eq!(nothing.body, json!({"type": "folder"}));

    let media = send(
        &app,
        "GET",
        &format!("/api/v5/filesystem/mediafiles?path={base}/Shows"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/filesystem/mediafiles",
        media.status,
        &media.body,
    );
    assert_eq!(
        media.body,
        json!([{
            "path": format!("{base}/Shows/Show A/Season 1/Show.A.S01E01.mkv"),
            "relativePath": "Show A/Season 1/Show.A.S01E01.mkv",
            "name": "Show.A.S01E01.mkv"
        }])
    );
    let none = send(
        &app,
        "GET",
        &format!("/api/v5/filesystem/mediafiles?path={base}/readme"),
        None,
    )
    .await;
    assert_eq!(none.body, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn languages_are_listed_as_upstream(pool: PgPool) {
    let spec = Spec::load();
    let app = app(pool);
    let all = send(&app, "GET", "/api/v5/language", None).await;
    spec.check("get", "/api/v5/language", all.status, &all.body);
    let languages = all.body.as_array().unwrap();
    assert_eq!(languages.len(), 55);
    assert_eq!(
        languages[0],
        json!({"id": -2, "name": "Original", "nameLower": "original"})
    );
    assert_eq!(languages[1]["name"], "Unknown");
    assert_eq!(languages[2]["name"], "Arabic");
    let one = send(&app, "GET", "/api/v5/language/1", None).await;
    spec.check("get", "/api/v5/language/{id}", one.status, &one.body);
    assert_eq!(
        one.body,
        json!({"id": 1, "name": "English", "nameLower": "english"})
    );
    let missing = send(&app, "GET", "/api/v5/language/999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn shutdown_and_restart_stop_the_server(pool: PgPool) {
    let spec = Spec::load();
    let stopping = Lifecycle::default();
    let app = app_with(pool.clone(), None, stopping.clone());
    assert!(!stopping.stopping());
    let shut = send(&app, "POST", "/api/v5/system/shutdown", None).await;
    spec.check("post", "/api/v5/system/shutdown", shut.status, &shut.body);
    assert_eq!(shut.body, json!({"shuttingDown": true}));
    assert!(stopping.stopping());
    assert!(!stopping.restarting());

    let restarting = Lifecycle::default();
    let app = app_with(pool, None, restarting.clone());
    let restart = send(&app, "POST", "/api/v5/system/restart", None).await;
    spec.check(
        "post",
        "/api/v5/system/restart",
        restart.status,
        &restart.body,
    );
    assert_eq!(restart.body, json!({"restarting": true}));
    assert!(restarting.stopping());
    assert!(restarting.restarting());
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn backups_are_listed_and_deleted(pool: PgPool) {
    let spec = Spec::load();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    denkeeper_db::client_settings::save_general_settings(
        &pool,
        &json!({"backupFolder": root, "backupInterval": 7, "backupRetention": 28}),
    )
    .await
    .unwrap();
    let app = app(pool);
    let empty = send(&app, "GET", "/api/v5/system/backup", None).await;
    spec.check("get", "/api/v5/system/backup", empty.status, &empty.body);
    assert_eq!(empty.body, json!([]));

    std::fs::create_dir_all(format!("{root}/manual")).unwrap();
    std::fs::create_dir_all(format!("{root}/scheduled")).unwrap();
    let manual = "sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip";
    let scheduled = "sonarr_backup_v5.0.0.0_2026.12.07_02.30.00.zip";
    std::fs::write(format!("{root}/manual/{manual}"), b"zip!").unwrap();
    std::fs::write(format!("{root}/scheduled/{scheduled}"), b"zip").unwrap();
    std::fs::write(format!("{root}/manual/notes.txt"), b"not a backup").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
    std::fs::File::options()
        .write(true)
        .open(format!("{root}/scheduled/{scheduled}"))
        .unwrap()
        .set_modified(old)
        .unwrap();

    let listed = send(&app, "GET", "/api/v5/system/backup", None).await;
    spec.check("get", "/api/v5/system/backup", listed.status, &listed.body);
    let backups = listed.body.as_array().unwrap();
    assert_eq!(backups.len(), 2, "{}", listed.body);
    assert_eq!(backups[0]["name"], manual);
    assert_eq!(backups[0]["type"], "manual");
    assert_eq!(backups[0]["size"], 4);
    assert_eq!(backups[0]["path"], format!("/backup/manual/{manual}"));
    assert_eq!(backups[1]["type"], "scheduled");

    let id = backups[0]["id"].as_i64().unwrap();
    let deleted = send(&app, "DELETE", &format!("/api/v5/system/backup/{id}"), None).await;
    spec.check(
        "delete",
        "/api/v5/system/backup/{id}",
        deleted.status,
        &deleted.body,
    );
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(!std::path::Path::new(&format!("{root}/manual/{manual}")).exists());
    let again = send(&app, "DELETE", &format!("/api/v5/system/backup/{id}"), None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn backup_settings_follow_upstreams_rules(pool: PgPool) {
    denkeeper_db::host_settings::api_key(&pool).await.unwrap();
    let app = app(pool.clone());
    let mut settings = send(&app, "GET", "/api/v5/settings/general", None)
        .await
        .body;
    settings["backupFolder"] = json!("/srv/../etc");
    settings["backupInterval"] = json!(0);
    settings["backupRetention"] = json!(91);
    let refused = send(
        &app,
        "PUT",
        "/api/v5/settings/general/1",
        Some(settings.clone()),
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
    assert_eq!(
        properties,
        ["BackupFolder", "BackupInterval", "BackupRetention"]
    );

    settings["backupFolder"] = json!("/srv/backups");
    settings["backupInterval"] = json!(3);
    settings["backupRetention"] = json!(30);
    let saved = send(&app, "PUT", "/api/v5/settings/general/1", Some(settings)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let tasks = commands::scheduled_tasks(&pool).await.unwrap();
    let backup = tasks.iter().find(|task| task.name == "Backup").unwrap();
    assert_eq!(backup.interval_minutes, 3 * 1440);
}

/// The test database's URL, from `DATABASE_URL` with the pool's database.
fn test_database_url(pool: &PgPool) -> String {
    let base = std::env::var("DATABASE_URL").unwrap();
    let mut url = url::Url::parse(&base).unwrap();
    url.set_path(pool.connect_options().get_database().unwrap());
    url.to_string()
}

/// With PostgreSQL's programs at hand: a backup's dump, restored, brings
/// back the library as it was, through the API's staging and the start's
/// restore (D61).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn restoring_a_backup_reloads_the_database(pool: PgPool) {
    use denkeeper_server::backup::{self, BackupKind, DumpSetup, Sources};
    use denkeeper_server::backup_restore::{self, RestoreSetup};
    // The server's own programs: `pg_dump` on PATH may be an older major
    // version, which can't dump a newer server. `PG_BIN` names their folder.
    let bin = std::env::var("PG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/19/bin".to_owned());
    let program = |name: &str| format!("{bin}/{name}");
    if std::process::Command::new(program("pg_dump"))
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("no pg_dump in {bin} (set PG_BIN); skipped");
        return;
    }
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let url = test_database_url(&pool);
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("Backups");
    let sources = Sources {
        config: None,
        dump: Some(DumpSetup {
            pg_dump_command: program("pg_dump"),
            database_url: Some(Secret::new(url.clone())),
        }),
    };
    let created = tokio::task::spawn_blocking({
        let root = root.clone();
        move || backup::create(&root, BackupKind::Manual, 7, chrono::Local::now(), &sources)
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(created.dump_failure, None);

    // Changed after the backup: the series is deleted.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let count = || async {
        let fresh = PgPool::connect(&url).await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM series")
            .fetch_one(&fresh)
            .await
            .unwrap();
        fresh.close().await;
        count
    };
    assert_eq!(count().await, 0);

    let setup = RestoreSetup {
        pg_restore_command: program("pg_restore"),
        psql_command: program("psql"),
        database_url: Some(Secret::new(url.clone())),
        ..RestoreSetup::default()
    };
    let staging = folder.path().join("staging");
    let staged = tokio::task::spawn_blocking({
        let (staging, setup) = (staging.clone(), setup.clone());
        move || backup_restore::stage(&created.path, &staging, None, &setup)
    })
    .await
    .unwrap()
    .unwrap();
    assert!(staged.database && !staged.config);
    let applied = tokio::task::spawn_blocking(move || backup_restore::apply_from(&staging, &setup))
        .await
        .unwrap();
    assert_eq!(applied, Ok(true));
    assert_eq!(count().await, 1, "the series is back");
    let fresh = PgPool::connect(&url).await.unwrap();
    denkeeper_db::MIGRATOR.run(&fresh).await.unwrap();
    fresh.close().await;
}

/// With psql at hand: a `pg_restore` that fails part way through its
/// script leaves the database as it was. The drops and the part it wrote
/// ran in a transaction that is never committed (D61).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failing_pg_restore_leaves_the_database_as_it_was(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    use denkeeper_server::backup::DUMP_NAME;
    use denkeeper_server::backup_restore::{self, RestoreSetup};
    let bin = std::env::var("PG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/19/bin".to_owned());
    let psql = format!("{bin}/psql");
    if std::process::Command::new(&psql)
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("no psql in {bin} (set PG_BIN); skipped");
        return;
    }
    sqlx::query("CREATE TABLE restore_canary (note text NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO restore_canary VALUES ('kept')")
        .execute(&pool)
        .await
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    // Writes complete statements, which psql would run, then fails as a
    // dump cut short does.
    let pg_restore = folder.path().join("pg_restore");
    std::fs::write(
        &pg_restore,
        "#!/bin/sh\n\
         [ \"$1\" = --version ] && { echo 'pg_restore (PostgreSQL) 19.0'; exit 0; }\n\
         echo 'CREATE TABLE half_restored (id integer);'\n\
         echo 'INSERT INTO half_restored VALUES (1);'\n\
         echo 'pg_restore: error: could not read from input file: end of file' >&2\n\
         exit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&pg_restore, std::fs::Permissions::from_mode(0o700)).unwrap();
    let staging = folder.path().join("staging");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join(DUMP_NAME), b"PGDMP").unwrap();
    let url = test_database_url(&pool);
    let setup = RestoreSetup {
        pg_restore_command: pg_restore.display().to_string(),
        psql_command: psql,
        database_url: Some(Secret::new(url.clone())),
        ..RestoreSetup::default()
    };
    let applied = tokio::task::spawn_blocking({
        let staging = staging.clone();
        move || backup_restore::apply_from(&staging, &setup)
    })
    .await
    .unwrap();
    let failure = applied.unwrap_err();
    assert!(
        failure.contains("could not read from input file"),
        "pg_restore's failure is named: {failure}"
    );
    assert!(
        staging.join(format!("{DUMP_NAME}.failed")).exists(),
        "the dump is set aside"
    );

    let fresh = PgPool::connect(&url).await.unwrap();
    let notes: Vec<String> = sqlx::query_scalar("SELECT note FROM restore_canary")
        .fetch_all(&fresh)
        .await
        .unwrap();
    assert_eq!(notes, ["kept"], "the table and its row are still there");
    let half: bool = sqlx::query_scalar("SELECT to_regclass('public.half_restored') IS NOT NULL")
        .fetch_one(&fresh)
        .await
        .unwrap();
    assert!(!half, "nothing of the partial script was committed");
    let series: bool = sqlx::query_scalar("SELECT to_regclass('public.series') IS NOT NULL")
        .fetch_one(&fresh)
        .await
        .unwrap();
    assert!(series, "the migrated schema is still there");
    fresh.close().await;
}

/// With psql at hand: another session's lock makes the restore's drops
/// give up after the lock timeout instead of keeping the start waiting,
/// and the database stays as it was (D61).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_restore_blocked_by_a_lock_gives_up_and_changes_nothing(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    use denkeeper_server::backup::DUMP_NAME;
    use denkeeper_server::backup_restore::{self, RestoreSetup};
    let bin = std::env::var("PG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/19/bin".to_owned());
    let psql = format!("{bin}/psql");
    if std::process::Command::new(&psql)
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("no psql in {bin} (set PG_BIN); skipped");
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let pg_restore = folder.path().join("pg_restore");
    std::fs::write(
        &pg_restore,
        "#!/bin/sh\n\
         [ \"$1\" = --version ] && { echo 'pg_restore (PostgreSQL) 19.0'; exit 0; }\n\
         echo 'CREATE TABLE never_restored (id integer);'\n",
    )
    .unwrap();
    std::fs::set_permissions(&pg_restore, std::fs::Permissions::from_mode(0o700)).unwrap();
    let staging = folder.path().join("staging");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join(DUMP_NAME), b"PGDMP").unwrap();
    let url = test_database_url(&pool);
    let setup = RestoreSetup {
        pg_restore_command: pg_restore.display().to_string(),
        psql_command: psql,
        database_url: Some(Secret::new(url.clone())),
        // Short, so the test doesn't wait out the 30 seconds a start does.
        lock_timeout: Duration::from_secs(1),
    };
    // Another session holds a lock the drops need.
    let mut holder = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE series IN ACCESS SHARE MODE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let applied = tokio::time::timeout(
        Duration::from_secs(120),
        tokio::task::spawn_blocking(move || backup_restore::apply_from(&staging, &setup)),
    )
    .await
    .expect("the restore gives up instead of waiting for the lock")
    .unwrap();
    holder.rollback().await.unwrap();
    let failure = applied.unwrap_err();
    assert!(
        failure.contains("lock timeout"),
        "the lock timeout is named: {failure}"
    );

    let fresh = PgPool::connect(&url).await.unwrap();
    let series: bool = sqlx::query_scalar("SELECT to_regclass('public.series') IS NOT NULL")
        .fetch_one(&fresh)
        .await
        .unwrap();
    assert!(series, "the schema is still there");
    let restored: bool =
        sqlx::query_scalar("SELECT to_regclass('public.never_restored') IS NOT NULL")
            .fetch_one(&fresh)
            .await
            .unwrap();
    assert!(!restored, "nothing of the dump was committed");
    fresh.close().await;
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn restore_requests_follow_upstream(pool: PgPool) {
    // Uploads land in the staging folder: a temporary one, as without a
    // config file it would be the working directory (the crate's).
    denkeeper_server::backup_restore::use_staging_folder(tempfile::tempdir().unwrap().keep());
    let staging = denkeeper_server::backup_restore::staging_folder();
    assert!(
        staging.starts_with(std::env::temp_dir()),
        "staged in a temporary folder: {staging:?}"
    );
    let spec = Spec::load();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    denkeeper_db::client_settings::save_general_settings(&pool, &json!({"backupFolder": root}))
        .await
        .unwrap();
    let app = app(pool);
    let missing = send(&app, "POST", "/api/v5/system/backup/restore/12345", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // A listed file that isn't a backup's zip is refused with upstream's body.
    std::fs::create_dir_all(format!("{root}/manual")).unwrap();
    std::fs::write(
        format!("{root}/manual/sonarr_backup_v5.0.0.0_2026.12.14_11.00.00.zip"),
        b"not a zip",
    )
    .unwrap();
    let listed = send(&app, "GET", "/api/v5/system/backup", None).await;
    let id = listed.body[0]["id"].as_i64().unwrap();
    let refused = send(
        &app,
        "POST",
        &format!("/api/v5/system/backup/restore/{id}"),
        None,
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body["error"]
            .as_str()
            .unwrap()
            .starts_with("Not a Denkeeper backup"),
        "{}",
        refused.body
    );

    // Only a config file, and the server runs without one: nothing in it
    // can be restored, which is refused rather than answered as done.
    let config_only = "sonarr_backup_v5.0.0.0_2026.12.15_11.00.00.zip";
    {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(
            std::fs::File::create(format!("{root}/manual/{config_only}")).unwrap(),
        );
        zip.start_file("denkeeper.toml", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"[server]\n").unwrap();
        zip.finish().unwrap();
    }
    let listed = send(&app, "GET", "/api/v5/system/backup", None).await;
    let id = listed
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|backup| backup["name"] == config_only)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let nothing = send(
        &app,
        "POST",
        &format!("/api/v5/system/backup/restore/{id}"),
        None,
    )
    .await;
    assert_eq!(nothing.status, StatusCode::BAD_REQUEST, "{}", nothing.body);
    assert!(
        nothing.body["error"]
            .as_str()
            .unwrap()
            .starts_with("Unable to restore database file from backup"),
        "{}",
        nothing.body
    );

    // Uploads: only a .zip, as the first file of a multipart form.
    let boundary = "XyZ";
    let form = |name: &str, bytes: &str| {
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n{bytes}\r\n--{boundary}--\r\n"
        )
    };
    let upload = |body: String| {
        let app = app.clone();
        async move {
            let request = axum::http::Request::post("/api/v5/system/backup/restore/upload")
                .header("X-Api-Key", KEY)
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(axum::body::Body::from(body))
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            (status, serde_json::from_slice::<Value>(&bytes).unwrap())
        }
    };
    let (status, body) = upload(form("backup.db", "x")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    spec.check(
        "post",
        "/api/v5/system/backup/restore/upload",
        status,
        &body,
    );
    assert_eq!(
        body,
        json!({"error": "Invalid extension, must be one of: .zip"})
    );
    let (status, body) = upload(form("backup.zip", "not a zip")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .starts_with("Not a Denkeeper backup")
    );
    assert!(
        staging.is_dir(),
        "the upload went to the staging folder: {staging:?}"
    );
    assert_eq!(
        std::fs::read_dir(&staging).unwrap().count(),
        0,
        "the refused upload is removed"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_lists_and_reprocesses_files(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    // S01E03: the orderings agree on it.
    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    std::fs::create_dir_all(format!("{root}/{release}")).unwrap();
    std::fs::write(format!("{root}/{release}/{release}.mkv"), b"video").unwrap();
    std::fs::write(
        format!("{root}/Unknown.Show.S01E01.720p.HDTV.x264-X.mkv"),
        b"video",
    )
    .unwrap();
    std::fs::write(format!("{root}/notes.txt"), b"not a video").unwrap();

    let listed = send(
        &app,
        "GET",
        &format!("/api/v5/manualimport?folder={root}"),
        None,
    )
    .await;
    spec.check("get", "/api/v5/manualimport", listed.status, &listed.body);
    let items = listed.body.as_array().unwrap();
    assert_eq!(items.len(), 2, "{}", listed.body);
    let known = items
        .iter()
        .find(|item| item["relativePath"] == format!("{release}/{release}.mkv"))
        .unwrap();
    assert_eq!(known["series"]["id"], show.series);
    assert_eq!(known["folderName"], release);
    assert_eq!(known["name"], release);
    assert_eq!(known["seasonNumber"], 1, "{known}");
    assert_eq!(known["episodes"][0]["episodeNumber"], 3);
    assert_eq!(known["quality"]["quality"]["name"], "HDTV-720p");
    assert_eq!(known["releaseGroup"], "GRP");
    assert_eq!(known["rejections"], json!([]), "{known}");
    assert!(known["qualityWeight"].as_i64().unwrap() > 0);
    let unknown = items
        .iter()
        .find(|item| item["relativePath"] == "Unknown.Show.S01E01.720p.HDTV.x264-X.mkv")
        .unwrap();
    assert!(unknown.get("series").is_none() || unknown["series"].is_null());
    assert_eq!(
        unknown["rejections"],
        json!([{"reason": "unknownSeries", "message": "Unknown Series", "type": "permanent"}])
    );
    assert_eq!(unknown["quality"]["quality"]["name"], "HDTV-720p");

    // A series' own listing: its file.
    let series_files = send(
        &app,
        "GET",
        &format!("/api/v5/manualimport?seriesId={}", show.series),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/manualimport",
        series_files.status,
        &series_files.body,
    );
    assert_eq!(series_files.body[0]["episodeFileId"], show.file);
    assert_eq!(series_files.body[0]["episodes"][0]["id"], show.first);
    assert_eq!(
        series_files.body[0]["path"],
        "/tv/Possible Agents/Season 1/s01e01.mkv"
    );

    // Reprocessing: the unknown file, now for the series and S01E01.
    let unknown_path = format!("{root}/Unknown.Show.S01E01.720p.HDTV.x264-X.mkv");
    let chosen = send(
        &app,
        "POST",
        "/api/v5/manualimport",
        Some(json!([{
            "path": unknown_path,
            "seriesId": show.series,
            "episodeIds": [show.first],
            "quality": {"quality": {"id": 0}, "revision": {"version": 1, "real": 0}},
            "languages": [{"id": 0}],
        }])),
    )
    .await;
    spec.check("post", "/api/v5/manualimport", chosen.status, &chosen.body);
    let item = &chosen.body[0];
    assert_eq!(item["series"]["id"], show.series);
    assert_eq!(item["episodes"][0]["id"], show.first);
    assert_eq!(
        item["quality"]["quality"]["name"], "HDTV-720p",
        "parsed when unknown"
    );
    assert_eq!(item["releaseGroup"], "X");
    // Only a season: rejected until episodes are picked.
    let season_only = send(
        &app,
        "POST",
        "/api/v5/manualimport",
        Some(json!([{"path": unknown_path, "seriesId": show.series, "seasonNumber": 1}])),
    )
    .await;
    assert_eq!(season_only.body[0]["seasonNumber"], 1);
    assert_eq!(season_only.body[0]["rejections"][0]["reason"], "noEpisodes");
    let none = send(&app, "POST", "/api/v5/manualimport", Some(json!([]))).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let gone = send(
        &app,
        "POST",
        "/api/v5/manualimport",
        Some(json!([{"path": unknown_path, "seriesId": 9999}])),
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_lists_a_downloads_files(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let release = "Possible.Agents.S01E02.720p.HDTV.x264-GRP";
    // A file whose numbering the orderings disagree on: the import blocks.
    std::fs::create_dir_all(format!("{root}/{release}")).unwrap();
    std::fs::write(format!("{root}/{release}/episode.two.mkv"), b"video").unwrap();
    let fake = transmission_support::FakeTransmission::start().await;
    fake.with(|fake| {
        let mut item = torrent("aaa", release, "tv-sonarr", 0);
        item["downloadDir"] = json!(root);
        fake.torrents = vec![item];
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(fake.port, "")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();

    let listed = send(
        &app,
        "GET",
        "/api/v5/manualimport?downloadIds=AAA&downloadIds=AAA&downloadIds=NOPE",
        None,
    )
    .await;
    spec.check("get", "/api/v5/manualimport", listed.status, &listed.body);
    let items = listed.body.as_array().unwrap();
    assert_eq!(items.len(), 1, "{}", listed.body);
    let item = &items[0];
    assert_eq!(item["downloadId"], "AAA");
    assert_eq!(item["relativePath"], "episode.two.mkv");
    assert_eq!(item["folderName"], release);
    assert_eq!(item["series"]["id"], show.series, "from the folder's name");
    assert_eq!(
        item["quality"]["quality"]["name"], "HDTV-720p",
        "from the download"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_places_what_was_picked(pool: PgPool) {
    use denkeeper_server::import::manual_import::run_manual_import;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    let episode_id = |season: i64, number: i64| {
        episodes
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|episode| episode["seasonNumber"] == season && episode["episodeNumber"] == number)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    std::fs::create_dir_all(format!("{root}/downloads")).unwrap();
    let copied = format!("{root}/downloads/oddly.named.file.mkv");
    let moved = format!("{root}/downloads/another.one.mkv");
    std::fs::write(&copied, b"video two").unwrap();
    std::fs::write(&moved, b"video three").unwrap();

    // Copy: the chosen episode, quality and group; the source stays.
    let message = run_manual_import(
        &pool,
        &command(
            "ManualImport",
            json!({"importMode": "copy", "files": [{
                "path": copied,
                "seriesId": show.series,
                "episodeIds": [episode_id(2, 1)],
                "quality": {"quality": {"id": 6}, "revision": {"version": 1, "real": 0}},
                "languages": [{"id": 1}],
                "releaseGroup": "PICKED",
            }]}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(message, "Manually imported 1 files");
    assert!(
        std::path::Path::new(&copied).exists(),
        "a copy keeps the source"
    );
    // Auto with no download: a move.
    run_manual_import(
        &pool,
        &command(
            "ManualImport",
            json!({"files": [{"path": moved, "seriesId": show.series, "episodeIds": [episode_id(2, 2)]}]}),
        ),
    )
    .await
    .unwrap();
    assert!(!std::path::Path::new(&moved).exists(), "moved");

    let files = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    let files = files.body.as_array().unwrap();
    assert_eq!(files.len(), 3, "{files:?}");
    let picked = files
        .iter()
        .find(|file| file["releaseGroup"] == "PICKED")
        .unwrap();
    assert_eq!(picked["quality"]["quality"]["id"], 6);
    assert_eq!(picked["languages"][0]["id"], 1);
    assert!(
        picked["relativePath"]
            .as_str()
            .unwrap()
            .starts_with("Season 2/"),
        "{picked}"
    );
    let on_disk = format!(
        "{library_folder}/{}",
        picked["relativePath"].as_str().unwrap()
    );
    assert_eq!(std::fs::read(&on_disk).unwrap(), b"video two");
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/episode?episodeId={}&eventType=downloadFolderImported",
            episode_id(2, 1)
        ),
        None,
    )
    .await;
    assert_eq!(history.body[0]["sourceTitle"], "oddly.named.file");
    assert!(history.body[0]["downloadId"].is_null(), "{}", history.body);

    // Nothing chosen, or a file that isn't there: the command fails.
    let failed = run_manual_import(
        &pool,
        &command(
            "ManualImport",
            json!({"files": [
                {"path": format!("{root}/gone.mkv"), "seriesId": show.series, "episodeIds": [episode_id(1, 3)]},
                {"path": copied, "seriesId": show.series, "episodeIds": []},
            ]}),
        ),
    )
    .await
    .unwrap_err();
    assert!(failed.message.contains("File not found"), "{failed:?}");
    assert!(failed.message.contains("No episodes chosen"), "{failed:?}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_stores_the_chosen_release_type(pool: PgPool) {
    use denkeeper_server::import::manual_import::run_manual_import;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    let episode_id = |season: i64, number: i64| {
        episodes
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|episode| episode["seasonNumber"] == season && episode["episodeNumber"] == number)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    std::fs::create_dir_all(format!("{root}/downloads")).unwrap();
    let chosen = format!("{root}/downloads/Possible.Agents.S02E01.720p.HDTV.x264-GRP.mkv");
    let parsed = format!("{root}/downloads/Possible.Agents.S02E02.720p.HDTV.x264-GRP.mkv");
    std::fs::write(&chosen, b"video one").unwrap();
    std::fs::write(&parsed, b"another video").unwrap();

    // Upstream's `ManualImportFile.ReleaseType`: the chosen one is stored;
    // `unknown` keeps the parsed one.
    run_manual_import(
        &pool,
        &command(
            "ManualImport",
            json!({"files": [
                {
                    "path": chosen,
                    "seriesId": show.series,
                    "episodeIds": [episode_id(2, 1)],
                    "releaseType": "seasonPack",
                },
                {
                    "path": parsed,
                    "seriesId": show.series,
                    "episodeIds": [episode_id(2, 2)],
                    "releaseType": "unknown",
                },
            ]}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    let files = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    let release_type_of = |size: usize| {
        files
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["size"] == size)
            .unwrap_or_else(|| panic!("no file of {size} bytes: {}", files.body))["releaseType"]
            .clone()
    };
    assert_eq!(
        release_type_of(b"video one".len()),
        "seasonPack",
        "the chosen release type is stored"
    );
    assert_eq!(
        release_type_of(b"another video".len()),
        "singleEpisode",
        "unknown keeps the parsed release type"
    );
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/episode?episodeId={}&eventType=downloadFolderImported",
            episode_id(2, 1)
        ),
        None,
    )
    .await;
    assert_eq!(
        history.body[0]["data"]["releaseType"], "seasonPack",
        "{}",
        history.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_records_a_file_in_the_series_folder_in_place(pool: PgPool) {
    use denkeeper_server::import::manual_import::run_manual_import;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let _receiver = hear_everything(&app).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    let second_season_first = episodes
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|episode| episode["seasonNumber"] == 2 && episode["episodeNumber"] == 1)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    // The recorded S01E01 file, and one in the folder nothing records.
    let recorded = format!("{library_folder}/Season 1/s01e01.mkv");
    let unrecorded = format!("{library_folder}/Season 2/mine.mkv");
    write_file(std::path::Path::new(&recorded), 32);
    write_file(std::path::Path::new(&unrecorded), 64);

    // Upstream's `newDownload = !existingFile`: recorded where they are.
    run_manual_import(
        &pool,
        &command(
            "ManualImport",
            json!({"files": [
                {
                    "path": recorded,
                    "seriesId": show.series,
                    "episodeIds": [show.first],
                    "quality": {"quality": {"id": 6}, "revision": {"version": 1, "real": 0}},
                },
                {
                    "path": unrecorded,
                    "seriesId": show.series,
                    "episodeIds": [second_season_first],
                },
            ]}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    let files = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    let mut paths: Vec<&str> = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["relativePath"].as_str().unwrap())
        .collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        ["Season 1/s01e01.mkv", "Season 2/mine.mkv"],
        "recorded at their paths, not renamed: {}",
        files.body
    );
    let first = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["relativePath"] == "Season 1/s01e01.mkv")
        .unwrap();
    assert_ne!(first["id"], show.file, "the old row is replaced: {first}");
    assert_eq!(
        first["quality"]["quality"]["id"], 6,
        "the chosen quality: {first}"
    );
    assert!(
        std::path::Path::new(&recorded).exists() && std::path::Path::new(&unrecorded).exists(),
        "the files stay where they are"
    );
    // No import history (upstream's `HistoryService` skips what isn't a
    // new download) and none for the `ManualOverride` delete.
    for episode in [i64::from(show.first), second_season_first] {
        let history = send(
            &app,
            "GET",
            &format!("/api/v5/history/episode?episodeId={episode}"),
            None,
        )
        .await;
        let events: Vec<&Value> = history
            .body
            .as_array()
            .unwrap()
            .iter()
            .map(|event| &event["eventType"])
            .collect();
        assert!(
            events
                .iter()
                .all(|event| *event != "downloadFolderImported" && *event != "episodeFileDeleted"),
            "episode {episode}: {}",
            history.body
        );
    }
    // No Download notice; the replaced row's delete, as `ManualOverride`.
    let notices = queued_notices(&pool).await;
    assert!(
        notices.iter().all(|(event, _)| event != "Download"),
        "{notices:?}"
    );
    let deletes: Vec<(&str, &Value, &Value)> = notices
        .iter()
        .filter(|(event, _)| event.starts_with("EpisodeFileDelete"))
        .map(|(event, notice)| {
            (
                event.as_str(),
                &notice["deleteReason"],
                &notice["file"]["relativePath"],
            )
        })
        .collect();
    assert_eq!(
        deletes,
        [(
            "EpisodeFileDelete",
            &json!("ManualOverride"),
            &json!("Season 1/s01e01.mkv")
        )],
        "{notices:?}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_finishes_a_blocked_download(pool: PgPool) {
    use denkeeper_server::import::manual_import::run_manual_import;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let release = "Possible.Agents.S01E02.720p.HDTV.x264-GRP";
    std::fs::create_dir_all(format!("{root}/downloads/{release}")).unwrap();
    let file = format!("{root}/downloads/{release}/episode.two.mkv");
    std::fs::write(&file, b"video").unwrap();
    let fake = transmission_support::FakeTransmission::start().await;
    fake.with(|fake| {
        let mut item = torrent("aaa", release, "tv-sonarr", 0);
        item["downloadDir"] = json!(format!("{root}/downloads"));
        fake.torrents = vec![item];
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(fake.port, "")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let record = &queue.body["records"][0];
    assert_eq!(record["trackedDownloadState"], "importBlocked", "{record}");
    let episode = record["episodeIds"][0].as_i64().unwrap();

    run_manual_import(
        &pool,
        &command(
            "ManualImport",
            json!({"files": [{
                "path": file,
                "folderName": release,
                "seriesId": show.series,
                "episodeIds": [episode],
                "downloadId": "AAA",
            }]}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    // A torrent: copied (or hardlinked), so it keeps seeding.
    assert!(std::path::Path::new(&file).exists());
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let state: Vec<&Value> = queue.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| &record["trackedDownloadState"])
        .collect();
    assert!(
        state.iter().all(|state| *state == "imported"),
        "{}",
        queue.body
    );
    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/episode?episodeId={episode}&eventType=downloadFolderImported"),
        None,
    )
    .await;
    assert_eq!(history.body[0]["downloadId"], "AAA");
    assert_eq!(history.body[0]["sourceTitle"], release);
    assert_eq!(
        history.body[0]["data"]["downloadClientName"],
        "Transmission"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_on_disk_are_imported_all_or_none(pool: PgPool) {
    let spec = Spec::load();
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let app = app_with_tmdb(pool.clone(), Some(tmdb_client(&fake)));
    let (_disk, root) = root_folder(&app).await;
    let folder = format!("{root}/Possible Agents (2002)");
    std::fs::create_dir_all(&folder).unwrap();
    let series = |path: &str, tmdb: i64| {
        json!({
            "title": "Possible Agents", "tmdbId": tmdb, "path": path,
            "qualityProfileId": 1, "seasonType": "official", "monitored": true,
            "seasonFolder": true, "addOptions": {"monitor": "all"}
        })
    };
    let roots = send(&app, "GET", "/api/v5/rootfolder", None).await;
    assert_eq!(
        roots.body[0]["unmappedFolders"][0]["name"],
        "Possible Agents (2002)"
    );

    // The same series twice: refused, and nothing is added.
    let twice = send(
        &app,
        "POST",
        "/api/v5/series/import",
        Some(json!([
            series(&folder, SHOW),
            series(&format!("{root}/Other"), SHOW)
        ])),
    )
    .await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST, "{}", twice.body);
    assert_eq!(twice.body[0]["errorCode"], "SeriesExistsValidator");
    let none = send(&app, "GET", "/api/v5/series", None).await;
    assert_eq!(none.body, json!([]));
    // One TMDB doesn't know: refused too.
    let unknown = send(
        &app,
        "POST",
        "/api/v5/series/import",
        Some(json!([
            series(&folder, SHOW),
            series(&format!("{root}/Other"), 424_242)
        ])),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "{}", unknown.body);
    assert_eq!(
        send(&app, "GET", "/api/v5/series", None).await.body,
        json!([])
    );

    let imported = send(
        &app,
        "POST",
        "/api/v5/series/import",
        Some(json!([series(&folder, SHOW)])),
    )
    .await;
    assert_eq!(imported.status, StatusCode::OK, "{}", imported.body);
    spec.check(
        "post",
        "/api/v5/series/import",
        imported.status,
        &imported.body,
    );
    assert_eq!(
        imported.body[0]["path"], folder,
        "the folder on disk is kept"
    );
    assert_eq!(imported.body[0]["tmdbId"], SHOW);
    let roots = send(&app, "GET", "/api/v5/rootfolder", None).await;
    assert_eq!(roots.body[0]["unmappedFolders"], json!([]));
    let again = send(
        &app,
        "POST",
        "/api/v5/series/import",
        Some(json!([series(&folder, SHOW)])),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_covers_are_kept_and_served(pool: PgPool) {
    // A series id no other test's covers use: the covers folder is shared,
    // and series 1's covers showed up in other tests' reads.
    sqlx::query("SELECT setval(pg_get_serial_sequence('series', 'id'), 70000)")
        .execute(&pool)
        .await
        .unwrap();
    let covers = tempfile::tempdir().unwrap().keep();
    denkeeper_server::media_cover::use_root(covers.clone());
    let root = denkeeper_server::media_cover::root_folder();
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    for (size, body) in [("original", "full"), ("w342", "mid"), ("w185", "small")] {
        show.fake
            .serve(&format!("/t/p/{size}/poster.jpg"), json!(body));
    }
    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    let images = series.body["images"].clone();
    assert!(images[0].get("url").is_none(), "nothing kept yet: {images}");
    let tmdb = tmdb_client(&show.fake);
    let written =
        denkeeper_server::media_cover::ensure_covers(&tmdb, &root, show.series, &images).await;
    assert_eq!(written, 3, "the poster at three sizes; no fanart");

    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    let url = series.body["images"][0]["url"].as_str().unwrap().to_owned();
    assert!(
        url.starts_with(&format!(
            "/MediaCover/{}/poster.jpg?lastWrite=",
            show.series
        )),
        "{url}"
    );
    let listed = send(&app, "GET", "/api/v5/series", None).await;
    assert_eq!(listed.body[0]["images"][0]["url"], url.as_str());
    let small = send(
        &app,
        "GET",
        &format!("/api/v5/mediacover/{}/poster-250.jpg", show.series),
        None,
    )
    .await;
    assert_eq!(small.status, StatusCode::OK);
    assert_eq!(small.body, json!("small"));
    let missing = send(
        &app,
        "GET",
        &format!("/api/v5/mediacover/{}/fanart-360.jpg", show.series),
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let odd = send(
        &app,
        "GET",
        &format!("/api/v5/mediacover/{}/sources.json", show.series),
        None,
    )
    .await;
    assert_eq!(odd.status, StatusCode::NOT_FOUND);
    // Unchanged on TMDB: nothing fetched again.
    assert_eq!(
        denkeeper_server::media_cover::ensure_covers(&tmdb, &root, show.series, &images).await,
        0
    );

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(
        !root.join(show.series.to_string()).exists(),
        "covers removed"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_downloads_folder_scan_imports_what_it_can(pool: PgPool) {
    use denkeeper_server::import::manual_import::run_downloaded_episodes_scan;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    std::fs::create_dir_all(format!("{root}/downloads/{release}")).unwrap();
    let file = format!("{root}/downloads/{release}/{release}.mkv");
    std::fs::write(&file, b"video").unwrap();
    std::fs::write(
        format!("{root}/downloads/Unknown.Show.S01E01.mkv"),
        b"video",
    )
    .unwrap();

    let message = run_downloaded_episodes_scan(
        &pool,
        &command(
            "DownloadedEpisodesScan",
            json!({"path": format!("{root}/downloads")}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        message.starts_with("Manually imported 1 files"),
        "{message}"
    );
    assert!(
        message.contains("Unknown.Show.S01E01.mkv: Unknown Series"),
        "{message}"
    );
    assert!(
        !std::path::Path::new(&file).exists(),
        "moved: no download holds it"
    );
    let files = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(files.body.as_array().unwrap().len(), 2, "{}", files.body);

    // Again: nothing left to import, and the reason is given.
    let nothing = run_downloaded_episodes_scan(
        &pool,
        &command(
            "DownloadedEpisodesScan",
            json!({"path": format!("{root}/downloads")}),
        ),
    )
    .await
    .unwrap_err();
    assert!(
        nothing.message.starts_with("Nothing imported"),
        "{nothing:?}"
    );
    let missing = run_downloaded_episodes_scan(
        &pool,
        &command(
            "DownloadedEpisodesScan",
            json!({"path": format!("{root}/gone")}),
        ),
    )
    .await
    .unwrap_err();
    assert!(missing.message.contains("doesn't exist"), "{missing:?}");
    let no_path =
        run_downloaded_episodes_scan(&pool, &command("DownloadedEpisodesScan", json!({})))
            .await
            .unwrap_err();
    assert_eq!(no_path.message, "A path must be provided");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn extra_files_come_with_their_episode_and_go_with_it(pool: PgPool) {
    use denkeeper_server::import::manual_import::run_manual_import;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(format!("{library_folder}/Season 1")).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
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
    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    let source = format!("{root}/downloads/{release}");
    std::fs::create_dir_all(format!("{source}/Subs")).unwrap();
    std::fs::write(format!("{source}/{release}.mkv"), b"video").unwrap();
    std::fs::write(format!("{source}/Subs/{release}.en.srt"), b"subtitle").unwrap();
    std::fs::write(format!("{source}/{release}.nfo"), b"info").unwrap();
    std::fs::write(format!("{source}/readme.txt"), b"not wanted").unwrap();
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    let episode = episodes
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|episode| episode["seasonNumber"] == 1 && episode["episodeNumber"] == 3)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    run_manual_import(
        &pool,
        &command(
            "ManualImport",
            json!({"importMode": "move", "files": [{
                "path": format!("{source}/{release}.mkv"),
                "folderName": release,
                "seriesId": show.series,
                "episodeIds": [episode],
            }]}),
        ),
    )
    .await
    .unwrap();
    let extras: Vec<(String, String, Option<i32>)> = sqlx::query_as(
        "SELECT kind, relative_path, language_id FROM extra_files ORDER BY kind, relative_path",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(extras.len(), 2, "{extras:?}");
    let (kind, subtitle, language) = &extras[1];
    assert_eq!(kind, "subtitle");
    assert_eq!(*language, Some(1), "English");
    assert!(
        subtitle.starts_with("Season 1/") && subtitle.ends_with(".en.srt"),
        "{subtitle}"
    );
    assert_eq!(
        std::fs::read(format!("{library_folder}/{subtitle}")).unwrap(),
        b"subtitle"
    );
    assert!(extras[0].1.ends_with(".nfo"), "{extras:?}");
    assert!(
        !std::path::Path::new(&format!("{source}/Subs/{release}.en.srt")).exists(),
        "moved with the episode"
    );
    assert!(
        std::path::Path::new(&format!("{source}/readme.txt")).exists(),
        "not wanted"
    );

    // The episode file deleted: its extras go too.
    let file_id: i32 =
        sqlx::query_scalar("SELECT episode_file_id FROM extra_files WHERE kind = 'subtitle'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/episodefile/{file_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    assert!(!std::path::Path::new(&format!("{library_folder}/{subtitle}")).exists());
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM extra_files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn kodi_metadata_is_written_kept_and_follows_renames(pool: PgPool) {
    use denkeeper_server::import::manual_import::run_manual_import;
    use denkeeper_server::metadata_files::{move_after_rename, write_series};
    // A series id no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('series', 'id'), 71000)")
        .execute(&pool)
        .await
        .unwrap();
    let covers = tempfile::tempdir().unwrap().keep();
    denkeeper_server::media_cover::use_root(covers);
    let show = library_with_show(&pool).await;
    let cover_folder = denkeeper_server::media_cover::root_folder().join(show.series.to_string());
    std::fs::create_dir_all(&cover_folder).unwrap();
    std::fs::write(cover_folder.join("poster.jpg"), b"poster").unwrap();
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(format!("{library_folder}/Season 1")).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["importExtraFiles"] = json!(true);
    settings["extraFileExtensions"] = json!("nfo");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let mut kodi = send(&app, "GET", "/api/v5/metadata", None).await.body[0].clone();
    kodi["enable"] = json!(true);
    let id = kodi["id"].as_i64().unwrap();
    let saved = send(&app, "PUT", &format!("/api/v5/metadata/{id}"), Some(kodi)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    let source = format!("{root}/downloads/{release}");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(format!("{source}/{release}.mkv"), b"video").unwrap();
    std::fs::write(format!("{source}/{release}.nfo"), b"release info").unwrap();
    let episode: i32 = sqlx::query_scalar(
        "SELECT id FROM episodes WHERE series_id = $1
         AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .fetch_one(&pool)
    .await
    .unwrap();
    run_manual_import(
        &pool,
        &command(
            "ManualImport",
            json!({"importMode": "move", "files": [{
                "path": format!("{source}/{release}.mkv"),
                "folderName": release,
                "seriesId": show.series,
                "episodeIds": [episode],
            }]}),
        ),
    )
    .await
    .unwrap();

    let rows = || async {
        sqlx::query_as::<_, (String, String, Option<String>)>(
            "SELECT kind, relative_path, metadata_type FROM extra_files ORDER BY relative_path",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let found = rows().await;
    let nfo = found
        .iter()
        .find(|(_, _, kind)| kind.as_deref() == Some("EpisodeMetadata"))
        .map(|(_, path, _)| path.clone())
        .unwrap_or_else(|| panic!("{found:?}"));
    assert!(
        nfo.starts_with("Season 1/") && nfo.ends_with(".nfo"),
        "{nfo}"
    );
    // The release's own .nfo is kept aside, as upstream.
    assert!(
        found
            .iter()
            .any(|(kind, path, _)| kind == "other" && *path == format!("{nfo}-orig")),
        "{found:?}"
    );
    assert_eq!(
        std::fs::read(format!("{library_folder}/{nfo}-orig")).unwrap(),
        b"release info"
    );
    let written = std::fs::read_to_string(format!("{library_folder}/{nfo}")).unwrap();
    assert!(written.contains("<episode>3</episode>"), "{written}");
    assert!(
        written.contains(&format!("<uniqueid type=\"sonarr\">{episode}</uniqueid>")),
        "{written}"
    );
    assert!(written.contains("<watched>false</watched>"), "{written}");
    let tvshow = std::fs::read_to_string(format!("{library_folder}/tvshow.nfo")).unwrap();
    assert!(
        tvshow.contains("<title>Possible Agents</title>"),
        "{tvshow}"
    );
    assert!(
        tvshow.contains(&format!("<uniqueid type=\"tmdb\">{SHOW}</uniqueid>")),
        "{tvshow}"
    );
    assert_eq!(
        std::fs::read(format!("{library_folder}/poster.jpg")).unwrap(),
        b"poster"
    );

    // Watched in the player, then the episode changes: the NFO is written
    // again and stays watched.
    std::fs::write(
        format!("{library_folder}/{nfo}"),
        written.replace("<watched>false</watched>", "<watched>true</watched>"),
    )
    .unwrap();
    // A refresh brought a still, a rating, a season poster and the cast
    // (D73): written in, the images fetched from TMDB (D74).
    let image = |name: &str| json!([{"coverType": name, "remoteUrl": format!("https://image.tmdb.org/t/p/original/{name}.jpg")}]);
    sqlx::query(
        "UPDATE episodes SET title = 'Renamed Title', images = $2,
                ratings = '{\"votes\": 3, \"value\": 7.7}' WHERE id = $1",
    )
    .bind(episode)
    .bind(image("screenshot"))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE ordering_seasons SET images = $1 WHERE season_number = 1")
        .bind(image("poster"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE series SET actors = $1")
        .bind(json!([{"name": "Lead Actor", "character": "Hero", "images": image("headshot")}]))
        .execute(&pool)
        .await
        .unwrap();
    show.fake
        .serve("/t/p/original/screenshot.jpg", json!("still"));
    show.fake
        .serve("/t/p/original/poster.jpg", json!("season poster"));
    let tmdb = tmdb_client(&show.fake);
    write_series(&pool, show.series, Some(&tmdb)).await.unwrap();
    let rewritten = std::fs::read_to_string(format!("{library_folder}/{nfo}")).unwrap();
    assert!(
        rewritten.contains("<title>Renamed Title</title>"),
        "{rewritten}"
    );
    assert!(rewritten.contains("<watched>true</watched>"), "{rewritten}");
    assert!(rewritten.contains("<rating>7.7</rating>"), "{rewritten}");
    assert!(
        !rewritten.contains("<thumb"),
        "a still, and no thumb URLs asked for: {rewritten}"
    );
    let tvshow = std::fs::read_to_string(format!("{library_folder}/tvshow.nfo")).unwrap();
    assert!(
        tvshow.contains("<name>Lead Actor</name>") && tvshow.contains("<role>Hero</role>"),
        "{tvshow}"
    );
    let thumb = nfo.replace(".nfo", "-thumb.jpg");
    assert_eq!(
        std::fs::read(format!("{library_folder}/{thumb}")).unwrap(),
        b"\"still\""
    );
    assert_eq!(
        std::fs::read(format!("{library_folder}/season01-poster.jpg")).unwrap(),
        b"\"season poster\""
    );

    // A rename takes the NFO along.
    let file_id: i32 = sqlx::query_scalar(
        "SELECT episode_file_id FROM extra_files WHERE metadata_type = 'EpisodeImage'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    move_after_rename(
        &pool,
        std::path::Path::new(&library_folder),
        file_id,
        "Season 1/Possible Agents - S01E03.mkv",
    )
    .await
    .unwrap();
    for moved in [
        "Possible Agents - S01E03.nfo",
        "Possible Agents - S01E03-thumb.jpg",
    ] {
        assert!(
            std::path::Path::new(&format!("{library_folder}/Season 1/{moved}")).exists(),
            "{moved}"
        );
    }
    assert!(
        rows()
            .await
            .iter()
            .any(|(_, path, _)| path == "Season 1/Possible Agents - S01E03.nfo")
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn calendar_feed_is_icalendar_behind_the_api_key(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let today = chrono::Utc::now().date_naive();
    let at = chrono::Utc::now() + chrono::TimeDelta::hours(1);
    // S01E01 (with a file) aired yesterday; S01E02 airs in an hour; S01E03
    // has a date only; a special airs tomorrow.
    for (season, number, date, time) in [
        (1, 1, today - chrono::TimeDelta::days(1), None),
        (1, 2, at.date_naive(), Some(at)),
        (1, 3, today + chrono::TimeDelta::days(2), None),
        (0, 1, today + chrono::TimeDelta::days(1), None),
    ] {
        sqlx::query(
            "UPDATE episodes SET air_date = $3, air_date_utc = $4, monitored = true
             WHERE series_id = $5 AND display_season_number = $1 AND display_episode_number = $2",
        )
        .bind(season)
        .bind(number)
        .bind(date)
        .bind(time)
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE series SET monitored = true, network = 'Net, Inc'")
        .execute(&pool)
        .await
        .unwrap();
    let feed = |query: &str| {
        let app = app.clone();
        let uri = format!("/feed/v5/calendar/Sonarr.ics?apikey={KEY}{query}");
        async move {
            let response = app
                .oneshot(Request::get(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let kind = response.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .to_owned();
            let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            (status, kind, String::from_utf8(bytes.to_vec()).unwrap())
        }
    };
    let (status, kind, text) = feed("").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(kind.starts_with("text/calendar"), "{kind}");
    let unfolded = text.replace("\r\n ", "");
    assert!(
        unfolded.contains("X-WR-CALNAME:Sonarr TV Schedule\r\n"),
        "{text}"
    );
    assert_eq!(unfolded.matches("BEGIN:VEVENT").count(), 4, "{text}");
    assert!(
        unfolded.contains("SUMMARY:Possible Agents - 1x02 - "),
        "{text}"
    );
    assert!(
        unfolded.contains(&format!("DTSTART:{}\r\n", at.format("%Y%m%dT%H%M%SZ"))),
        "a time: {text}"
    );
    assert!(
        unfolded.contains(&format!(
            "DTSTART;VALUE=DATE:{}\r\n",
            (today + chrono::TimeDelta::days(2)).format("%Y%m%d")
        )),
        "a date only: an all-day event: {text}"
    );
    assert!(unfolded.contains("CATEGORIES:Net\\, Inc\r\n"), "{text}");
    assert!(
        unfolded.contains("STATUS:CONFIRMED"),
        "S01E01 has a file: {text}"
    );

    let (_, _, premieres) = feed("&premieresOnly=true&includeSpecials=false").await;
    assert_eq!(premieres.matches("BEGIN:VEVENT").count(), 1, "{premieres}");
    let (_, _, tagged) = feed("&tags=nosuchtag").await;
    assert_eq!(tagged.matches("BEGIN:VEVENT").count(), 0, "{tagged}");
    // D182: days past chrono's dates are refused, not a panic.
    for days in ["&pastDays=999999999", "&futureDays=999999999"] {
        let (status, _, _) = feed(days).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{days}");
    }

    let refused = app
        .clone()
        .oneshot(
            Request::get("/feed/v5/calendar/sonarr.ics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn pushed_releases_are_judged_grabbed_or_held(pool: PgPool) {
    let spec = Spec::load();
    let (show, app, transmission, _fake) = automatic_setup(&pool).await;
    let push = |title: &str, hash: u32| {
        json!({
            "title": title,
            "magnetUrl": format!("magnet:?xt=urn:btih:{hash:040x}&dn=x"),
            "protocol": "torrent",
            "publishDate": "2026-12-15T09:00:00Z",
            "seeders": 20,
            "leechers": 3,
            "indexer": "Jackett tracker",
        })
    };

    let empty = send(&app, "POST", "/api/v5/release/push", Some(json!({}))).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST, "{}", empty.body);
    let properties: Vec<&str> = empty
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(
        properties,
        [
            "Title",
            "DownloadUrl",
            "MagnetUrl",
            "Protocol",
            "PublishDate"
        ]
    );
    let garbage = send(
        &app,
        "POST",
        "/api/v5/release/push",
        Some(push("not a release", 1)),
    )
    .await;
    assert_eq!(garbage.status, StatusCode::BAD_REQUEST, "{}", garbage.body);
    assert_eq!(garbage.body[0]["errorMessage"], "Unable to parse");
    let mut wrong_indexer = push("Possible.Agents.S01E03.720p.HDTV.x264-GRP", 1);
    wrong_indexer["indexerId"] = json!(999);
    let refused = send(&app, "POST", "/api/v5/release/push", Some(wrong_indexer)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);

    // Approved: grabbed through the client, recorded as a push.
    let grabbed = send(
        &app,
        "POST",
        "/api/v5/release/push",
        Some(push("Possible.Agents.S01E03.1080p.WEB-DL-GRP", 2)),
    )
    .await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    spec.check(
        "post",
        "/api/v5/release/push",
        grabbed.status,
        &grabbed.body,
    );
    assert_eq!(
        grabbed.body["decision"]["approved"], true,
        "{}",
        grabbed.body
    );
    assert_eq!(grabbed.body["release"]["indexer"], "Jackett tracker");
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(
        history.body[0]["data"]["releaseSource"], "ReleasePush",
        "{}",
        history.body
    );

    // Rejected: the same episode again is already queued.
    let again = send(
        &app,
        "POST",
        "/api/v5/release/push",
        Some(push("Possible.Agents.S01E03.720p.HDTV.x264-GRP", 3)),
    )
    .await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    assert_eq!(again.body["decision"]["approved"], false, "{}", again.body);
    assert_eq!(transmission.calls("torrent-add").len(), 1);

    // Delayed, from an indexer Sonarr doesn't have: held all the same.
    let delayed = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delay_profile(&[], 120)),
    )
    .await;
    assert_eq!(delayed.status, StatusCode::ACCEPTED, "{}", delayed.body);
    let mut elsewhere = push("Possible.Agents.S01E02.720p.HDTV.x264-GRP", 4);
    elsewhere["indexer"] = json!("autobrr feed");
    elsewhere["publishDate"] = json!(chrono::Utc::now().to_rfc3339());
    let held = send(&app, "POST", "/api/v5/release/push", Some(elsewhere)).await;
    assert_eq!(held.status, StatusCode::OK, "{}", held.body);
    assert_eq!(held.body["release"]["indexer"], "autobrr feed");
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "delayed, not grabbed"
    );
    let pending: Vec<(Option<i32>, String)> =
        sqlx::query_as("SELECT indexer_id, reason FROM pending_releases")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(pending, [(None, "delay".to_owned())]);
    // Judged again with the next sync, under its own name.
    let available = denkeeper_db::indexers::indexers(&pool, denkeeper_profiles::Library::Series)
        .await
        .unwrap();
    let sources = denkeeper_server::search::pending::pending_sources(&pool, &available)
        .await
        .unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].0.name, "autobrr feed");

    // Sonarr's `PendingSpecification`: another push for the held
    // episode, old enough for the delay, waits behind it.
    let behind = send(
        &app,
        "POST",
        "/api/v5/release/push",
        Some(push("Possible.Agents.S01E02.1080p.WEB-DL-GRP", 5)),
    )
    .await;
    assert_eq!(behind.status, StatusCode::OK, "{}", behind.body);
    let rejection = &behind.body["decision"]["rejections"][0];
    assert_eq!(rejection["reason"], "minimumAgeDelayPushed", "{rejection}");
    assert_eq!(
        rejection["message"],
        "Release containing at least one matching episode is already pending, delaying pushed release",
        "upstream's message"
    );
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "held, not grabbed"
    );
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM pending_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(held, 2, "held beside the first");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_pushed_torrent_needs_its_indexers_minimum_seeders(pool: PgPool) {
    let (_show, app, transmission, _fake) = automatic_setup(&pool).await;
    let lonely = json!({
        "title": "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
        "magnetUrl": format!("magnet:?xt=urn:btih:{:040x}&dn=x", 2),
        "protocol": "torrent",
        "publishDate": "2026-12-15T09:00:00Z",
        "seeders": 0,
        "leechers": 3,
        "indexer": "Jackett tracker",
    });
    let judged = send(&app, "POST", "/api/v5/release/push", Some(lonely)).await;
    assert_eq!(judged.status, StatusCode::OK, "{}", judged.body);
    assert_eq!(
        judged.body["decision"]["rejections"][0]["message"],
        "Not enough seeders: 0. Minimum seeders: 1",
        "the Torznab indexer's default minimum: {}",
        judged.body
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "not grabbed: {:?}",
        transmission.calls("torrent-add")
    );
}

/// Upstream's `RssSync/DeletedEpisodeFileSpecification`: with deleted
/// episodes unmonitored, a release for an episode whose file is recorded
/// but gone from disk waits for the disk scan.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_pushed_release_waits_while_its_episodes_file_is_missing(pool: PgPool) {
    let (show, app, transmission, _fake) = automatic_setup(&pool).await;
    let disk = tempfile::tempdir().unwrap();
    let folder = disk.path().join("Possible Agents");
    std::fs::create_dir_all(folder.join("Season 1")).unwrap();
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(folder.to_str().unwrap())
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"autoUnmonitorPreviouslyDownloadedEpisodes": true}),
    )
    .await
    .unwrap();
    let push = |hash: u32| {
        json!({
            "title": "Possible.Agents.S01E01.1080p.WEB-DL-GRP",
            "magnetUrl": format!("magnet:?xt=urn:btih:{hash:040x}&dn=x"),
            "protocol": "torrent",
            "publishDate": "2026-12-15T09:00:00Z",
            "seeders": 20,
            "leechers": 3,
            "indexer": "Jackett tracker",
        })
    };

    let waiting = send(&app, "POST", "/api/v5/release/push", Some(push(1))).await;
    assert_eq!(waiting.status, StatusCode::OK, "{}", waiting.body);
    let decision = &waiting.body["decision"];
    assert_eq!(decision["temporarilyRejected"], true, "{}", waiting.body);
    assert_eq!(
        decision["rejections"][0]["reason"], "episodeNotMonitored",
        "{}",
        waiting.body
    );
    assert_eq!(
        decision["rejections"][0]["message"],
        "Episode is not monitored"
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "not grabbed: {:?}",
        transmission.calls("torrent-add")
    );

    std::fs::write(folder.join("Season 1/s01e01.mkv"), b"video").unwrap();
    // The waiting push is held, and a push behind a held release waits too
    // (upstream's `PendingSpecification`): drop it to see the file count.
    sqlx::query("DELETE FROM pending_releases")
        .execute(&pool)
        .await
        .unwrap();
    let grabbed = send(&app, "POST", "/api/v5/release/push", Some(push(2))).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(
        grabbed.body["decision"]["approved"], true,
        "the file is back: {}",
        grabbed.body
    );
    assert_eq!(transmission.calls("torrent-add").len(), 1);
}

/// Sonarr's `BlockedIndexerSpecification`: a release pushed from an
/// indexer that is backing off waits, held.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_push_from_a_backed_off_indexer_waits(pool: PgPool) {
    let (_show, app, transmission, _fake) = automatic_setup(&pool).await;
    sqlx::query(
        "INSERT INTO indexer_status (indexer_id, escalation_level, disabled_till)
         SELECT id, 1, '2099-01-01T12:00:00Z' FROM indexers
         ON CONFLICT (indexer_id) DO UPDATE SET escalation_level = 1,
                                                disabled_till = EXCLUDED.disabled_till",
    )
    .execute(&pool)
    .await
    .unwrap();
    let pushed = json!({
        "title": "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
        "magnetUrl": format!("magnet:?xt=urn:btih:{:040x}&dn=x", 2),
        "protocol": "torrent",
        "publishDate": "2026-12-15T09:00:00Z",
        "seeders": 20,
        "leechers": 3,
        "indexer": "Jackett tracker",
    });
    let judged = send(&app, "POST", "/api/v5/release/push", Some(pushed)).await;
    assert_eq!(judged.status, StatusCode::OK, "{}", judged.body);
    assert_eq!(
        judged.body["decision"]["rejections"],
        json!([{
            "message": "Indexer Jackett tracker is blocked till 1/1/2099 12:00:00 PM due to failures, cannot grab release.",
            "reason": "indexerDisabled",
            "type": "temporary"
        }]),
        "{}",
        judged.body
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "not grabbed: {:?}",
        transmission.calls("torrent-add")
    );
    let held: Vec<String> = sqlx::query_scalar("SELECT reason FROM pending_releases")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(held, ["delay"], "held until the indexer is back");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn xem_names_are_the_series_alternate_titles(pool: PgPool) {
    let spec = Spec::load();
    let show = library_with_show(&pool).await;
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::replace_scene_titles(
        &mut connection,
        show.series,
        &[
            denkeeper_db::library::SceneTitle {
                title: "Possible Agents".to_owned(),
                scene_season_number: None,
            },
            denkeeper_db::library::SceneTitle {
                title: "Possible Agents Part Two".to_owned(),
                scene_season_number: Some(2),
            },
        ],
    )
    .await
    .unwrap();
    drop(connection);
    let app = app(pool.clone());
    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/series/{id}", series.status, &series.body);
    assert_eq!(
        series.body["alternateTitles"],
        json!([
            {"title": "Possible Agents", "sceneSeasonNumber": null},
            {"title": "Possible Agents Part Two", "sceneSeasonNumber": 2}
        ])
    );
    // Matching knows the season's name: a release under it is this series.
    let parsed = send(
        &app,
        "GET",
        "/api/v5/parse?title=Possible.Agents.Part.Two.S02E01.720p.HDTV.x264-GRP",
        None,
    )
    .await;
    assert_eq!(parsed.body["series"]["id"], show.series, "{}", parsed.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_torrent_blackhole_takes_magnets_as_files_and_tracks_nothing(pool: PgPool) {
    let show = library_with_show(&pool).await;
    sqlx::query("UPDATE episodes SET monitored = true WHERE series_id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone());
    let fake = indexer_support::FakeIndexer::start().await;
    let indexer = send(
        &app,
        "POST",
        "/api/v5/indexer?skipTesting=true",
        Some(torznab_indexer(&fake.base_url())),
    )
    .await;
    assert_eq!(indexer.status, StatusCode::CREATED, "{}", indexer.body);
    let folders = tempfile::tempdir().unwrap();
    let drop_folder = folders.path().join("drop");
    let watch_folder = folders.path().join("watch");
    std::fs::create_dir_all(&drop_folder).unwrap();
    std::fs::create_dir_all(&watch_folder).unwrap();
    let body = json!({
        "name": "Blackhole",
        "implementation": "TorrentBlackhole",
        "configContract": "TorrentBlackholeSettings",
        "enable": true,
        "priority": 1,
        "removeCompletedDownloads": false,
        "removeFailedDownloads": true,
        "tags": [],
        "fields": [
            {"name": "torrentFolder", "value": drop_folder},
            {"name": "watchFolder", "value": watch_folder},
            {"name": "saveMagnetFiles", "value": true}
        ]
    });
    let client = send(&app, "POST", "/api/v5/downloadclient", Some(body)).await;
    assert_eq!(client.status, StatusCode::CREATED, "{}", client.body);

    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "web",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            2,
        )]);
    });
    let message = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("RSS Sync Completed. Reports found: 1, Reports grabbed: 1")
    );
    let saved = drop_folder.join("Possible.Agents.S01E03.1080p.WEB-DL-GRP.magnet");
    assert!(
        std::fs::read_to_string(&saved)
            .unwrap()
            .starts_with("magnet:?xt=urn:btih:"),
        "the magnet is saved as a file"
    );
    let tracked: i64 = sqlx::query_scalar("SELECT count(*) FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(tracked, 0, "no download id: nothing tracked yet");
    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(history.body[0]["eventType"], "grabbed", "{}", history.body);
    assert!(history.body[0]["downloadId"].is_null(), "{}", history.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_disk_scan_takes_in_the_extras_already_there(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let series = folder.path().join("Possible Agents");
    sqlx::query("UPDATE series SET path = $1")
        .bind(series.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let video = "Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD";
    write_file(&series.join(format!("{video}.mkv")), 1024);
    std::fs::write(series.join(format!("{video}.en.forced.srt")), "1\n").unwrap();
    std::fs::write(series.join(format!("{video}.sfv")), "x").unwrap();
    std::fs::write(
        series.join(format!("{video}.nfo")),
        "<episodedetails><title>Three</title></episodedetails>",
    )
    .unwrap();
    std::fs::write(series.join(format!("{video}-thumb.jpg")), "jpg").unwrap();
    std::fs::write(series.join("tvshow.nfo"), "<tvshow></tvshow>").unwrap();
    std::fs::write(series.join("season01-poster.jpg"), "jpg").unwrap();
    std::fs::write(series.join("readme.md"), "about").unwrap();
    std::fs::write(
        series.join("Season 1/Possible.Agents.S01E05.sfv"),
        "no file",
    )
    .unwrap();

    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the video");
    // path | kind | metadata type | has an episode file | language | tags
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT concat_ws(' | ', relative_path, kind, coalesce(metadata_type, '-'),
                (episode_file_id IS NOT NULL)::text, coalesce(language_id::text, '-'),
                array_to_string(language_tags, ','))
         FROM extra_files ORDER BY relative_path",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            format!("{video}-thumb.jpg | metadata | EpisodeImage | true | - | "),
            format!("{video}.en.forced.srt | subtitle | - | true | 1 | forced"),
            format!("{video}.nfo | metadata | EpisodeMetadata | true | - | "),
            format!("{video}.sfv | other | - | true | - | "),
            "season01-poster.jpg | metadata | SeasonImage | false | - | ".to_owned(),
            "tvshow.nfo | metadata | SeriesMetadata | false | - | ".to_owned(),
        ],
        "readme.md and the S01E05 file (no episode file) are left out"
    );

    std::fs::remove_file(series.join(format!("{video}.sfv"))).unwrap();
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM extra_files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 5, "the gone file's row is forgotten, nothing doubled");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn extras_of_a_vanished_episode_file_go_to_the_recycle_bin(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let series = folder.path().join("Possible Agents");
    let bin = folder.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(series.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["recycleBin"] = json!(bin.to_str().unwrap());
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let video = "Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD";
    write_file(&series.join(format!("{video}.mkv")), 1024);
    std::fs::write(series.join(format!("{video}.en.srt")), "1\n").unwrap();
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    let count = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM extra_files")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert_eq!(count().await, 1, "the subtitle is known");

    std::fs::remove_file(series.join(format!("{video}.mkv"))).unwrap();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.removed, 1);
    assert!(
        !series.join(format!("{video}.en.srt")).exists(),
        "the subtitle leaves the series folder"
    );
    assert!(
        bin.join("Possible Agents/Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.en.srt")
            .exists(),
        "into the recycle bin"
    );
    assert_eq!(count().await, 0);
}

/// A library made of links whose disk is offline: upstream's `GetFiles`
/// lists a broken link without reading it, so the scan keeps the file's
/// record, writes no `episodeFileDeleted` history and leaves its episode
/// monitored; a broken link without a record isn't taken in.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_disk_scan_keeps_a_file_behind_a_broken_link(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    sqlx::query("UPDATE episodes SET monitored = true WHERE series_id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"autoUnmonitorPreviouslyDownloadedEpisodes": true}),
    )
    .await
    .unwrap();
    let other_disk = tempfile::tempdir().unwrap();
    let target = other_disk
        .path()
        .join("Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv");
    write_file(&target, 1024);
    let season = folders.series.join("Season 1");
    std::fs::create_dir_all(&season).unwrap();
    std::os::unix::fs::symlink(
        &target,
        season.join("Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv"),
    )
    .unwrap();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the linked file is the episode's");

    // The other disk goes offline.
    std::fs::remove_file(&target).unwrap();
    let second_season = folders.series.join("Season 2");
    std::fs::create_dir_all(&second_season).unwrap();
    std::os::unix::fs::symlink(
        "/missing/s02e01.mkv",
        second_season.join("Possible.Agents.S02E01.720p.HDTV.x264-OLD.mkv"),
    )
    .unwrap();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(
        (scanned.added, scanned.removed),
        (0, 0),
        "nothing taken in, nothing forgotten"
    );
    let files: Vec<String> = sqlx::query_scalar(
        "SELECT relative_path FROM episode_files WHERE series_id = $1 ORDER BY relative_path",
    )
    .bind(show.series)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        files,
        ["Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv"],
        "the record behind the broken link is kept"
    );
    let deleted: i64 =
        sqlx::query_scalar("SELECT count(*) FROM history WHERE event_type = 'episodeFileDeleted'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(deleted, 0, "no deletion in the history");
    let monitored: bool = sqlx::query_scalar(
        "SELECT monitored FROM episodes WHERE series_id = $1
         AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(monitored, "the episode stays monitored");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_scanned_folder_goes_once_only_samples_are_left(pool: PgPool) {
    use denkeeper_server::import::manual_import::run_downloaded_episodes_scan;
    library_with_show(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let scan = |path: String, mode: &str| {
        let pool = pool.clone();
        let mode = mode.to_owned();
        async move {
            run_downloaded_episodes_scan(
                &pool,
                &command(
                    "DownloadedEpisodesScan",
                    json!({"path": path, "importMode": mode}),
                ),
            )
            .await
            .unwrap()
        }
    };

    let copied = "Possible.Agents.S02E01.720p.HDTV.x264-GRP";
    let copied_folder = format!("{root}/downloads/{copied}");
    std::fs::create_dir_all(&copied_folder).unwrap();
    std::fs::write(format!("{copied_folder}/{copied}.mkv"), b"video").unwrap();
    scan(copied_folder.clone(), "copy").await;
    assert!(
        std::path::Path::new(&copied_folder).is_dir(),
        "a copy leaves the folder"
    );

    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    let source = format!("{root}/downloads/{release}");
    std::fs::create_dir_all(format!("{source}/Sample")).unwrap();
    std::fs::write(format!("{source}/{release}.mkv"), b"video").unwrap();
    std::fs::write(format!("{source}/Sample/{release}.sample.mkv"), b"x").unwrap();
    std::fs::write(format!("{source}/{release}.nfo"), b"info").unwrap();
    scan(source.clone(), "auto").await;
    assert!(
        !std::path::Path::new(&source).exists(),
        "moved, with only a sample and an nfo left: the folder goes"
    );
    assert!(std::path::Path::new(&format!("{root}/downloads")).is_dir());
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn season_and_episode_images_come_when_asked_for(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let spec = Spec::load();
    let poster =
        json!([{"coverType": "poster", "remoteUrl": "https://image.tmdb.org/t/p/original/s1.jpg"}]);
    let still = json!([{"coverType": "screenshot", "remoteUrl": "https://image.tmdb.org/t/p/original/e1.jpg"}]);
    sqlx::query(
        "UPDATE ordering_seasons SET images = $1 WHERE season_number = 1
           AND ordering_id IN (SELECT id FROM orderings WHERE series_id = $2)",
    )
    .bind(&poster)
    .bind(show.series)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE episodes SET images = $1 WHERE id = $2")
        .bind(&still)
        .bind(show.first)
        .execute(&pool)
        .await
        .unwrap();

    let season_one = |body: &serde_json::Value| {
        body["seasons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|season| season["seasonNumber"] == 1)
            .unwrap()
            .clone()
    };
    let plain = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert!(
        season_one(&plain.body).get("images").is_none(),
        "only when asked"
    );
    let path = format!(
        "/api/v5/series/{}?includeSubresources=seasonImages",
        show.series
    );
    let with = send(&app, "GET", &path, None).await;
    spec.check("get", "/api/v5/series/{id}", with.status, &with.body);
    assert_eq!(season_one(&with.body)["images"], poster);
    let listed = send(
        &app,
        "GET",
        "/api/v5/series?includeSubresources=SeasonImages",
        None,
    )
    .await;
    spec.check("get", "/api/v5/series", listed.status, &listed.body);
    assert_eq!(season_one(&listed.body[0])["images"], poster);

    let first = |body: &serde_json::Value| {
        body.as_array()
            .unwrap()
            .iter()
            .find(|episode| episode["id"] == show.first)
            .unwrap()
            .clone()
    };
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    assert!(
        first(&episodes.body).get("images").is_none(),
        "only when asked"
    );
    let path = format!(
        "/api/v5/episode?seriesId={}&includeSubresources=images",
        show.series
    );
    let episodes = send(&app, "GET", &path, None).await;
    spec.check("get", "/api/v5/episode", episodes.status, &episodes.body);
    assert_eq!(first(&episodes.body)["images"], still);
    let one = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    spec.check("get", "/api/v5/episode/{id}", one.status, &one.body);
    assert_eq!(one.body["images"], still, "always on a single episode");

    // Upstream's `SetEpisodesMonitored` reads `includeSubresources=images`.
    let monitor = json!({"episodeIds": [show.first], "monitored": true});
    let plain = send(
        &app,
        "PUT",
        "/api/v5/episode/monitor",
        Some(monitor.clone()),
    )
    .await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.body);
    assert!(
        plain.body[0].get("images").is_none(),
        "only when asked: {}",
        plain.body
    );
    let with = send(
        &app,
        "PUT",
        "/api/v5/episode/monitor?includeSubresources=images",
        Some(monitor),
    )
    .await;
    assert_eq!(with.status, StatusCode::OK, "{}", with.body);
    spec.check("put", "/api/v5/episode/monitor", with.status, &with.body);
    assert_eq!(with.body[0]["images"], still, "{}", with.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn roksbox_wdtv_and_plex_files_are_written(pool: PgPool) {
    use denkeeper_server::metadata_files::{move_after_rename, write_series};
    // A series id no other test's covers use: the covers folder is shared.
    sqlx::query("SELECT setval(pg_get_serial_sequence('series', 'id'), 72000)")
        .execute(&pool)
        .await
        .unwrap();
    let covers = tempfile::tempdir().unwrap().keep();
    denkeeper_server::media_cover::use_root(covers);
    let show = library_with_show(&pool).await;
    let cover_folder = denkeeper_server::media_cover::root_folder().join(show.series.to_string());
    std::fs::create_dir_all(&cover_folder).unwrap();
    std::fs::write(cover_folder.join("poster.jpg"), b"poster").unwrap();
    let folder = tempfile::tempdir().unwrap();
    let series_folder = folder.path().join("Possible Agents");
    std::fs::create_dir_all(series_folder.join("Season 1")).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(series_folder.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let image = |name: &str| json!([{"coverType": name, "remoteUrl": format!("https://image.tmdb.org/t/p/original/{name}.jpg")}]);
    sqlx::query("UPDATE episodes SET images = $2 WHERE id = $1")
        .bind(show.first)
        .bind(image("screenshot"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE ordering_seasons SET images = $1 WHERE season_number = 1")
        .bind(image("poster"))
        .execute(&pool)
        .await
        .unwrap();
    show.fake
        .serve("/t/p/original/screenshot.jpg", json!("still"));
    show.fake
        .serve("/t/p/original/poster.jpg", json!("season poster"));
    let tmdb = tmdb_client(&show.fake);
    let enable = |implementation: &'static str, on: bool| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                "UPDATE metadata_consumers SET enable = $2
                 WHERE implementation = $1 AND library = 'series'",
            )
            .bind(implementation)
            .bind(on)
            .execute(&pool)
            .await
            .unwrap();
        }
    };
    enable("RoksboxMetadata", true).await;
    enable("PlexMetadata", true).await;
    sqlx::query(
        "UPDATE metadata_consumers SET settings = settings || '{\"episodeMappings\": true}'
         WHERE implementation = 'PlexMetadata'",
    )
    .execute(&pool)
    .await
    .unwrap();

    write_series(&pool, show.series, Some(&tmdb)).await.unwrap();
    let read = |relative: &str| {
        std::fs::read_to_string(series_folder.join(relative)).unwrap_or_else(|error| {
            let listing: Vec<_> = walk(&series_folder);
            panic!("{relative}: {error}; folder holds {listing:?}")
        })
    };
    assert_eq!(read("Possible Agents.jpg"), "poster");
    assert_eq!(read("Season 1/Season 1.jpg"), "\"season poster\"");
    assert_eq!(read("Season 1/s01e01.jpg"), "\"still\"");
    let xml = read("Season 1/s01e01.xml");
    assert!(
        xml.starts_with("<video>\n  <title>Possible Agents - 1x1 - Episode 1101</title>"),
        "{xml}"
    );
    let plexmatch = read(".plexmatch");
    assert!(
        plexmatch.starts_with("Title: Possible Agents\nYear: 2002\n"),
        "{plexmatch}"
    );
    assert!(
        plexmatch.contains("Episode: S01E01: Season 1/s01e01.mkv\n"),
        "{plexmatch}"
    );

    move_after_rename(
        &pool,
        &series_folder,
        show.file,
        "Season 1/Possible Agents - S01E01.mkv",
    )
    .await
    .unwrap();
    for moved in [
        "Possible Agents - S01E01.xml",
        "Possible Agents - S01E01.jpg",
    ] {
        assert!(
            series_folder.join("Season 1").join(moved).exists(),
            "{moved}"
        );
    }

    // WDTV instead: its own names, and the episode XML becomes its own.
    enable("RoksboxMetadata", false).await;
    enable("WdtvMetadata", true).await;
    sqlx::query("UPDATE episode_files SET relative_path = 'Season 1/Possible Agents - S01E01.mkv'")
        .execute(&pool)
        .await
        .unwrap();
    write_series(&pool, show.series, Some(&tmdb)).await.unwrap();
    assert_eq!(read("folder.jpg"), "poster");
    assert_eq!(read("Season 1/folder.jpg"), "\"season poster\"");
    assert_eq!(
        read("Season 1/Possible Agents - S01E01.metathumb"),
        "\"still\""
    );
    let xml = read("Season 1/Possible Agents - S01E01.xml");
    assert!(xml.starts_with("<details>\n  <id>"), "{xml}");
}

/// Every file under `root`, relative, for failure messages.
fn walk(root: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                folders.push(entry.path());
            } else {
                found.push(
                    entry
                        .path()
                        .strip_prefix(root)
                        .unwrap()
                        .display()
                        .to_string(),
                );
            }
        }
    }
    found.sort();
    found
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn media_management_shapes_files_and_folders(pool: PgPool) {
    use chrono::TimeZone;
    use denkeeper_server::import::manual_import::run_manual_import;
    use std::os::unix::fs::PermissionsExt;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("tv");
    let series = root.join("Possible Agents");
    std::fs::create_dir_all(root.join("Another Show")).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(series.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["createEmptySeriesFolders"] = json!(true);
    settings["setPermissionsLinux"] = json!(true);
    settings["chmodFolder"] = json!("750");
    settings["fileDate"] = json!("localAirDate");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    // A scan makes the missing series folder, with the permissions.
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert!(series.is_dir(), "Create Empty Series Folders");
    assert_eq!(
        std::fs::metadata(&series).unwrap().permissions().mode() & 0o777,
        0o750
    );

    // An import: the file dated from the air time, without execute bits.
    let aired = chrono::Utc.with_ymd_and_hms(2003, 1, 25, 20, 0, 0).unwrap();
    let episode: i32 = sqlx::query_scalar(
        "UPDATE episodes SET air_date_utc = $2 WHERE series_id = $1
           AND display_season_number = 1 AND display_episode_number = 3 RETURNING id",
    )
    .bind(show.series)
    .bind(aired)
    .fetch_one(&pool)
    .await
    .unwrap();
    let source = folder
        .path()
        .join("downloads/Possible.Agents.S01E03.720p.HDTV.x264-GRP.mkv");
    write_file(&source, 64);
    run_manual_import(
        &pool,
        &command(
            "ManualImport",
            json!({"importMode": "move", "files": [{
                "path": source.to_str().unwrap(), "seriesId": show.series, "episodeIds": [episode],
            }]}),
        ),
    )
    .await
    .unwrap();
    let relative: String = sqlx::query_scalar(
        "SELECT relative_path FROM episode_files WHERE relative_path LIKE '%S01E03%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let imported = series.join(&relative);
    let metadata = std::fs::metadata(&imported).unwrap();
    assert_eq!(
        metadata.permissions().mode() & 0o777,
        0o640,
        "the folder mask without x"
    );
    assert_eq!(
        chrono::DateTime::<chrono::Utc>::from(metadata.modified().unwrap()).timestamp(),
        aired.timestamp()
    );
    let season = imported.parent().unwrap().to_path_buf();
    assert_eq!(
        std::fs::metadata(&season).unwrap().permissions().mode() & 0o777,
        0o750
    );

    // Empty folders go after a scan, and after a delete the emptied season.
    settings["deleteEmptyFolders"] = json!(true);
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    std::fs::create_dir_all(series.join("Season 9/Empty")).unwrap();
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert!(!series.join("Season 9").exists());
    let file_id: i64 =
        sqlx::query_scalar("SELECT id::bigint FROM episode_files WHERE relative_path = $1")
            .bind(&relative)
            .fetch_one(&pool)
            .await
            .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/episodefile/{file_id}"),
        None,
    )
    .await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    assert!(
        !season.exists(),
        "the season folder emptied by the delete goes"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_tba_episode_title_holds_the_import_while_the_name_needs_it(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    sqlx::query("UPDATE series SET path = $1")
        .bind(format!("{root}/tv/Possible Agents"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE episodes SET title = 'TBA', air_date_utc = now() - interval '1 hour'
         WHERE series_id = $1 AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .execute(&pool)
    .await
    .unwrap();
    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    std::fs::create_dir_all(format!("{root}/downloads/{release}")).unwrap();
    std::fs::write(
        format!("{root}/downloads/{release}/{release}.mkv"),
        b"video",
    )
    .unwrap();
    let rejections = || async {
        send(
            &app,
            "GET",
            &format!("/api/v5/manualimport?folder={root}/downloads"),
            None,
        )
        .await
        .body[0]["rejections"]
            .clone()
    };
    assert_eq!(
        rejections().await,
        json!([]),
        "the name doesn't use the title yet"
    );

    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] =
        json!("{Series Title} - S{season:00}E{episode:00} - {Episode Title}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let held = rejections().await;
    assert_eq!(held[0]["reason"], "titleTba", "{held}");
    assert_eq!(
        held[0]["message"],
        "Episode has a TBA title and recently aired"
    );
    assert_eq!(held[0]["type"], "temporary");

    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["episodeTitleRequired"] = json!("bulkSeasonReleases");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(
        rejections().await,
        json!([]),
        "one episode airing alone isn't a bulk release"
    );

    // An untitled episode that aired long ago by its date alone (TMDB gives
    // no time, D25) isn't held.
    settings["episodeTitleRequired"] = json!("always");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    sqlx::query(
        "UPDATE episodes SET title = NULL, air_date_utc = NULL, air_date = '2001-01-01'
         WHERE series_id = $1 AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(rejections().await, json!([]), "aired in 2001 by its date");
}

/// An interactive search's grab of a torrent file holding `setup.exe`,
/// the indexer's "Reject Torrent Files with Blocked Extensions" ticked or
/// not.
async fn grab_an_executable(
    pool: &PgPool,
    check_files: bool,
) -> (Reply, transmission_support::FakeTransmission) {
    let (show, app, transmission, fake) = automatic_setup(pool).await;
    sqlx::query(
        "UPDATE indexers SET settings = settings || jsonb_build_object(
             'rejectTorrentFilesWithBlockedExtensionsWhileGrabbing', $1::boolean)",
    )
    .bind(check_files)
    .execute(pool)
    .await
    .unwrap();
    let torrent: &[u8] = b"d8:announce5:dummy4:infod5:filesld6:lengthi1e4:pathl5:a.mkveed6:lengthi1e4:pathl9:setup.exeeee4:name4:Show12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
    let item = format!(
        r#"<item><title>Possible.Agents.S01E03.720p.HDTV.x264-GRP</title><guid>file</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{}/download/a.torrent" length="1000" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="9"/></item>"#,
        fake.base_url()
    );
    fake.with(|state| {
        state.feed = torznab_feed(&[item]);
        state.files = vec![("a.torrent".to_owned(), torrent.to_vec())];
    });
    let indexer: i64 = sqlx::query_scalar("SELECT id::bigint FROM indexers")
        .fetch_one(pool)
        .await
        .unwrap();
    let episode = episode_id(&app, show.series, 1, 3).await;
    let search = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    let body = json!({"guid": "file", "indexerId": indexer, "searchInfo": {"episodeId": episode}});
    let reply = send(&app, "POST", "/api/v5/release", Some(body)).await;
    (reply, transmission)
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_torrent_holding_an_executable_is_blocklisted_at_grab(pool: PgPool) {
    let (refused, transmission) = grab_an_executable(&pool, true).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert!(
        refused.body["message"].as_str().is_some_and(
            |message| message.ends_with("Caution:\nFound executables with extensions: .exe")
        ),
        "{}",
        refused.body
    );
    assert!(transmission.calls("torrent-add").is_empty());
    let (source, message): (String, String) =
        sqlx::query_as("SELECT source, message FROM blocklist")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(source, "TorrentFileValidation");
    assert_eq!(message, "Caution:\nFound executables with extensions: .exe");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_executable_in_a_torrent_is_sent_unless_the_indexer_checks_files(pool: PgPool) {
    let (grabbed, transmission) = grab_an_executable(&pool, false).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(transmission.calls("torrent-add").len(), 1, "sent");
    let blocked: i64 = sqlx::query_scalar("SELECT count(*) FROM blocklist")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(blocked, 0, "nothing blocklisted");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_blocklisted_hash_unknown_until_the_grab_is_refused_when_the_indexer_says(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let item = format!(
        r#"<item><title>Possible.Agents.S01E03.720p.HDTV.x264-GRP</title><guid>file</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{}/download/a.torrent" length="1073741824" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="9"/></item>"#,
        fake.base_url()
    );
    fake.with(|state| {
        state.feed = torznab_feed(&[item]);
        state.files = vec![("a.torrent".to_owned(), TORRENT.to_vec())];
    });
    // Blocklisted by hash under another title: only the fetched torrent
    // tells it is the same.
    let hash = denkeeper_download::info_hash_from_torrent(TORRENT).unwrap();
    sqlx::query(
        "INSERT INTO blocklist (series_id, episode_ids, source_title, quality, protocol,
                                torrent_info_hash)
         VALUES ($1, '{}', 'Another.Name.For.It-GRP', '{}', 'torrent', $2)",
    )
    .bind(show.series)
    .bind(hash.to_lowercase())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE indexers
         SET settings = settings || '{\"rejectBlocklistedTorrentHashesWhileGrabbing\": true}'",
    )
    .execute(&pool)
    .await
    .unwrap();
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "the blocklisted torrent isn't sent: {:?}",
        transmission.calls("torrent-add")
    );

    // An interactive search's release goes, as upstream.
    let indexer: i64 = sqlx::query_scalar("SELECT id::bigint FROM indexers")
        .fetch_one(&pool)
        .await
        .unwrap();
    let episode = episode_id(&app, show.series, 1, 3).await;
    let search = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    let body = json!({"guid": "file", "indexerId": indexer, "searchInfo": {"episodeId": episode}});
    let grabbed = send(&app, "POST", "/api/v5/release", Some(body)).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(transmission.calls("torrent-add").len(), 1, "sent");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn rejected_files_fail_or_block_a_download_with_nothing_to_import(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None).await;
    let mut settings = settings.body;
    settings["userRejectedExtensions"] = json!("txt");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let executable = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    let notes = "Possible.Agents.S02E01.720p.HDTV.x264-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("exe", executable, 7),
            magnet_item("txt", notes, 8),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 2);
    write_file(&folders.downloads.join(executable).join("setup.exe"), 10);
    write_file(&folders.downloads.join(notes).join("notes.txt"), 10);
    transmission.with(|state| {
        state.torrents = vec![
            finished_torrent(&format!("{:040x}", 7), executable, &folders.downloads),
            finished_torrent(&format!("{:040x}", 8), notes, &folders.downloads),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let states: Vec<(String, String, Value)> = sqlx::query_as(
        "SELECT title, state, status_messages FROM tracked_downloads ORDER BY title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let message = |messages: &Value| messages[0]["messages"][0].as_str().unwrap_or("").to_owned();
    // Torznab fails executables and dangerous files by default, not the
    // user's extensions.
    assert_eq!(states[1].0, notes);
    assert_eq!(states[1].1, "importBlocked");
    assert_eq!(
        message(&states[1].2),
        "Caution: Found file with user defined rejected extension: .txt"
    );
    assert_eq!(states[0].0, executable);
    assert!(
        ["failedPending", "failed"].contains(&states[0].1.as_str()),
        "{states:?}"
    );
    assert_eq!(
        message(&states[0].2),
        "Caution: Found executable file with extension: .exe"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_import_script_places_the_file_and_can_refuse(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("import.sh");
    let seen = scripts.path().join("seen.txt");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$1\" in *S02E01*) echo refused; exit 3;; \
             *S02E02*) exit 0;; esac\n\
             env | grep ^Sonarr_ | sort > '{seen}'\n\
             placed=\"$(dirname \"$2\")/scripted.mkv\"\n\
             mkdir -p \"$(dirname \"$2\")\" && cp \"$1\" \"$placed\"\n\
             echo \"[MediaFile] $placed\"\necho '[MoveStatus] RenameRequested'\n",
            seen = seen.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None).await;
    let mut settings = settings.body;
    settings["useScriptImport"] = json!(true);
    settings["scriptImportPath"] = json!(script.to_string_lossy());
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    sqlx::query(
        r#"UPDATE general_config SET settings = '{"applicationUrl": "https://tv.example"}'"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let scripted = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    let refused = "Possible.Agents.S02E01.720p.HDTV.x264-GRP";
    let unplaced = "Possible.Agents.S02E02.720p.HDTV.x264-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("one", scripted, 7),
            magnet_item("two", refused, 8),
            magnet_item("three", unplaced, 9),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 3);
    for name in [scripted, refused, unplaced] {
        write_file(
            &folders.downloads.join(name).join(format!("{name}.mkv")),
            2048,
        );
    }
    transmission.with(|state| {
        state.torrents = vec![
            finished_torrent(&format!("{:040x}", 7), scripted, &folders.downloads),
            finished_torrent(&format!("{:040x}", 8), refused, &folders.downloads),
            finished_torrent(&format!("{:040x}", 9), unplaced, &folders.downloads),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();

    // The script's file was renamed to the naming settings' path.
    assert!(episode_has_file(&app, show.series, 1, 3).await);
    let season = folders.series.join("Season 1");
    let names: Vec<String> = std::fs::read_dir(&season)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(
        names[0] != "scripted.mkv" && names[0].ends_with(".mkv"),
        "{names:?}"
    );
    let seen = std::fs::read_to_string(&seen).unwrap();
    for line in [
        "Sonarr_Series_Title=Possible Agents",
        "Sonarr_TransferMode=HardLinkOrCopy",
        "Sonarr_EpisodeFile_SeasonNumber=1",
        "Sonarr_EpisodeFile_EpisodeNumbers=3",
        "Sonarr_Download_Client_Type=Transmission",
        "Sonarr_ApplicationUrl=https://tv.example",
    ] {
        assert!(seen.lines().any(|seen| seen == line), "{line} in {seen}");
    }

    // A script that fails blocks the import.
    assert!(!episode_has_file(&app, show.series, 2, 1).await);
    let (state, messages): (String, Value) =
        sqlx::query_as("SELECT state, status_messages FROM tracked_downloads WHERE title = $1")
            .bind(refused)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "importBlocked");
    assert!(
        messages
            .to_string()
            .contains("Script exited with non-zero exit code: 3"),
        "{messages}"
    );

    // A script that says it placed the file (MoveComplete by default) but
    // left none at the destination: nothing is recorded, as for movies.
    assert!(
        !episode_has_file(&app, show.series, 2, 2).await,
        "a script that placed no file records none"
    );
    let (state, messages): (String, Value) =
        sqlx::query_as("SELECT state, status_messages FROM tracked_downloads WHERE title = $1")
            .bind(unplaced)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "importBlocked", "{messages}");
    assert!(
        messages
            .to_string()
            .contains("Script output media file doesn't exist: "),
        "{messages}"
    );
}

/// D186 (20e): a series' extra versions keep their files apart: a scan
/// leaves a file named for a version out of the main version's, and
/// forgets a version's file gone from disk, its history linked; an
/// episode a version's file holds isn't deleted by a refresh.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_versions_keep_their_files_apart(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let version = denkeeper_db::library::add_series_version(&pool, show.series, "2160p", 1, true)
        .await
        .unwrap();
    assert!(matches!(
        denkeeper_db::library::add_series_version(&pool, show.series, "2160P", 1, true).await,
        Err(denkeeper_db::library::SaveSeriesVersionError::NameTaken)
    ));
    assert!(matches!(
        denkeeper_db::library::add_series_version(&pool, show.series, " bad", 1, true).await,
        Err(denkeeper_db::library::SaveSeriesVersionError::BadName)
    ));
    let versioned = folders
        .series
        .join("Season 1/Possible Agents - S01E03 - 2160p.mkv");
    write_file(&versioned, 2048);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(
        (scanned.added, scanned.unmatched),
        (1, 0),
        "the version's, not the main's (20e4)"
    );

    let episode: i32 = sqlx::query_scalar(
        "SELECT id FROM episodes WHERE series_id = $1
         AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let kept = denkeeper_db::library::delete_episodes_without_files(&mut connection, &[episode])
        .await
        .unwrap();
    assert!(kept.is_empty(), "held by the version's file");
    drop(connection);
    let files = denkeeper_db::library::episode_version_files(&pool, show.series, None)
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].episode_ids, [episode]);
    assert!(
        !episode_has_file(&app, show.series, 1, 3).await,
        "the main version still misses it"
    );

    std::fs::remove_file(&versioned).unwrap();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.removed, 1);
    assert!(
        denkeeper_db::library::episode_version_files(&pool, show.series, None)
            .await
            .unwrap()
            .is_empty()
    );
    let linked: Vec<(String, String)> = sqlx::query_as(
        "SELECT h.event_type::text, h.data ->> 'reason' FROM history h
         JOIN history_series_versions v ON v.history_id = h.id WHERE v.version_id = $1",
    )
    .bind(version)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        linked,
        [(
            "episodeFileDeleted".to_owned(),
            "MissingFromDisk".to_owned()
        )]
    );

    // 20e2: the version's own search and grab; its download and history
    // are the version's, left out of the main judge.
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-VER";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("ver", name, 9)]));
    let row = denkeeper_db::library::series_version(&pool, show.series, version)
        .await
        .unwrap()
        .unwrap();
    let decisions = denkeeper_server::search::release_search::interactive_search_for(
        &pool,
        denkeeper_server::search::release_search::SearchTarget::Episode(episode),
        Some(row.clone()),
    )
    .await
    .unwrap();
    let approved = decisions
        .iter()
        .find(|decision| decision.release.title == name)
        .unwrap();
    assert!(approved.approved(), "{:?}", approved.rejections);
    denkeeper_server::search::grab::grab(
        &pool,
        &denkeeper_server::search::grab::GrabRequest {
            decision: approved.clone(),
            series_id: show.series,
            episode_ids: vec![episode],
            declared: false,
            download_client_id: None,
            series_tags: Vec::new(),
            recent: false,
            source: denkeeper_server::search::grab::ReleaseSource::InteractiveSearch,
            version_id: Some(version),
        },
    )
    .await
    .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    let linked_downloads: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tracked_download_series_versions WHERE version_id = $1",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(linked_downloads, 1);
    let queue = denkeeper_db::downloads::queue_downloads(&pool)
        .await
        .unwrap();
    let main =
        denkeeper_server::search::series_judge::SeriesJudge::load(&pool, show.series, &queue)
            .await
            .unwrap()
            .unwrap();
    let extra = denkeeper_server::search::series_judge::SeriesJudge::load_for(
        &pool,
        show.series,
        &queue,
        Some(row),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!main.is_queued(episode), "not the main's download");
    assert!(extra.is_queued(episode), "the version's");
    // D192: the release is taken for the main judge, and grabbing it
    // again for the main version (the client answers with the download
    // it has) leaves the download the version's.
    assert!(main.queued_elsewhere(&approved.release));
    assert!(!extra.queued_elsewhere(&approved.release));
    let again = denkeeper_server::search::grab::grab(
        &pool,
        &denkeeper_server::search::grab::GrabRequest {
            decision: approved.clone(),
            series_id: show.series,
            episode_ids: vec![episode],
            declared: false,
            download_client_id: None,
            series_tags: Vec::new(),
            recent: false,
            source: denkeeper_server::search::grab::ReleaseSource::InteractiveSearch,
            version_id: None,
        },
    )
    .await;
    // Refused before it is sent, and not as a client failure (which would
    // hold it as downloadClientUnavailable and send it again each pass).
    assert!(
        matches!(
            again,
            Err(denkeeper_server::search::grab::GrabError::Release(_))
        ),
        "{again:?}"
    );
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "not sent to the client again"
    );
    // The same release by its title alone (another torrent of it), and the
    // same torrent by its hash alone under another title: both are the
    // version's, refused for the main version as movies refuse them.
    let mut same_title = approved.clone();
    let other_magnet = format!("magnet:?xt=urn:btih:{:040x}&dn=x", 10);
    same_title.release.guid = "ver-again".to_owned();
    same_title.release.info_hash = None;
    same_title.release.download_url = Some(other_magnet.clone());
    same_title.release.magnet_url = Some(other_magnet);
    let mut same_hash = approved.clone();
    same_hash.release.guid = "ver-renamed".to_owned();
    same_hash.release.title = "Possible.Agents.S01E03.1080p.WEB-DL-OTHER".to_owned();
    for (decision, by) in [(same_title, "title"), (same_hash, "hash")] {
        assert!(main.queued_elsewhere(&decision.release), "by its {by}");
        assert!(!extra.queued_elsewhere(&decision.release), "by its {by}");
        let again = denkeeper_server::search::grab::grab(
            &pool,
            &denkeeper_server::search::grab::GrabRequest {
                decision,
                series_id: show.series,
                episode_ids: vec![episode],
                declared: false,
                download_client_id: None,
                series_tags: Vec::new(),
                recent: false,
                source: denkeeper_server::search::grab::ReleaseSource::InteractiveSearch,
                version_id: None,
            },
        )
        .await;
        assert!(
            matches!(
                again,
                Err(denkeeper_server::search::grab::GrabError::Release(_))
            ),
            "by its {by}: {again:?}"
        );
    }
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "neither sent to the client"
    );
    let still_linked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tracked_download_series_versions WHERE version_id = $1",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(still_linked, 1, "still the version's");
    assert!(
        denkeeper_db::history::latest_events(&pool, show.series)
            .await
            .unwrap()
            .iter()
            .all(|event| event.source_title != name),
        "nor the main's history"
    );
    assert_eq!(
        denkeeper_db::history::latest_events_for(&pool, show.series, Some(version))
            .await
            .unwrap()
            .iter()
            .filter(|event| event.event_type == HistoryEventType::Grabbed)
            .count(),
        1
    );
    let refused = denkeeper_db::library::series_version_downloads_in_queue(&pool, version)
        .await
        .unwrap();
    assert_eq!(refused, 1, "the version is refused deletion meanwhile");

    // 20e3: the finished download is imported into the version's file,
    // named as the main one with the version's ending.
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] = json!("{Series Title} - S{season:00}E{episode:00}");
    naming["seasonFolderFormat"] = json!("Season {season}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    write_file(&folders.downloads.join(format!("{name}.mkv")), 4096);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 9),
            &format!("{name}.mkv"),
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool)
        .await
        .unwrap();
    let imported = denkeeper_db::library::episode_version_files(&pool, show.series, Some(version))
        .await
        .unwrap();
    assert_eq!(imported.len(), 1, "the version's file");
    assert_eq!(
        imported[0].relative_path,
        "Season 1/Possible Agents - S01E03 - 2160p.mkv"
    );
    assert_eq!(imported[0].episode_ids, [episode]);
    assert!(versioned.exists());
    assert!(
        !episode_has_file(&app, show.series, 1, 3).await,
        "the main version still misses it"
    );
    let imported_history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history h JOIN history_series_versions v ON v.history_id = h.id
         WHERE v.version_id = $1 AND h.event_type = 'downloadFolderImported'",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(imported_history, 1);
    assert_eq!(
        denkeeper_db::library::series_version_downloads_in_queue(&pool, version)
            .await
            .unwrap(),
        0,
        "imported"
    );
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!((scanned.added, scanned.removed), (0, 0), "settled");

    // 20e4: renaming the series renames the version's file with the
    // main's format and its ending, its history linked.
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["standardEpisodeFormat"] = json!("{Series Title} {season:0}x{episode:00}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    // With permissions on, the renamed version file gets them as the
    // main's does (D93).
    let mut media = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    media["setPermissionsLinux"] = json!(true);
    media["chmodFolder"] = json!("750");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(media),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    denkeeper_server::import::rename::rename_series_files(&pool, show.series, None)
        .await
        .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(
            folders
                .series
                .join("Season 1/Possible Agents 1x03 - 2160p.mkv"),
        )
        .unwrap()
        .permissions()
        .mode();
        assert_eq!(
            mode & 0o777,
            0o640,
            "the renamed version file's permissions"
        );
    }
    let renamed = denkeeper_db::library::episode_version_files(&pool, show.series, Some(version))
        .await
        .unwrap();
    assert_eq!(
        renamed[0].relative_path,
        "Season 1/Possible Agents 1x03 - 2160p.mkv"
    );
    assert!(
        folders
            .series
            .join("Season 1/Possible Agents 1x03 - 2160p.mkv")
            .exists()
    );
    let renamed_history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history h JOIN history_series_versions v ON v.history_id = h.id
         WHERE v.version_id = $1 AND h.event_type = 'episodeFileRenamed'",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(renamed_history, 1);
    // D192: renaming the version renames its file to the new ending.
    denkeeper_db::library::update_series_version(&pool, show.series, version, "UHD", 1, true)
        .await
        .unwrap();
    let moved = denkeeper_server::import::episode_version_files::rename_version_files(
        &pool,
        show.series,
        version,
        "2160p",
        "UHD",
    )
    .await
    .unwrap();
    assert_eq!(moved, 1);
    let renamed = denkeeper_db::library::episode_version_files(&pool, show.series, Some(version))
        .await
        .unwrap();
    assert_eq!(
        renamed[0].relative_path,
        "Season 1/Possible Agents 1x03 - UHD.mkv"
    );
    assert!(
        folders
            .series
            .join("Season 1/Possible Agents 1x03 - UHD.mkv")
            .exists()
    );
    assert!(
        !folders
            .series
            .join("Season 1/Possible Agents 1x03 - 2160p.mkv")
            .exists()
    );

    // A failed grab of the version fails as the version's, with no
    // search for the main one.
    let grab = denkeeper_db::history::grabbed_history(&pool, &format!("{:040x}", 9))
        .await
        .unwrap();
    assert_eq!(grab.len(), 1, "the version's grab");
    let searches_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name IN ('EpisodeSearch', 'SeasonSearch')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    denkeeper_server::downloads::failed::mark_failed(
        &pool,
        &denkeeper_server::downloads::failed::FailedDownload {
            grabbed: &grab,
            tracked: None,
            message: "Failed download detected".to_owned(),
            source: None,
            skip_redownload: false,
            remove_from_client: false,
        },
    )
    .await
    .unwrap();
    let searches_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name IN ('EpisodeSearch', 'SeasonSearch')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(searches_after, searches_before, "not the main's search");
    let failed_linked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history h JOIN history_series_versions v ON v.history_id = h.id
         WHERE v.version_id = $1 AND h.event_type = 'downloadFailed'",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed_linked, 1);
    let redownload: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'SeriesVersionsSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        redownload["versionIds"],
        json!([version]),
        "the version's own search"
    );
    assert_eq!(redownload["episodeIds"], json!([episode]));

    // 20e5: the version's own search grabs for it.
    let episode_of = |number: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i32>(
                "SELECT id FROM episodes WHERE series_id = $1
                 AND display_season_number = 1 AND display_episode_number = $2",
            )
            .bind(show.series)
            .bind(number)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let first = episode_of(1).await;
    let adds = || transmission.calls("torrent-add").len();
    let before = adds();
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "v1",
            "Possible.Agents.S01E01.1080p.WEB-DL-VER",
            11,
        )]);
    });
    let message = denkeeper_server::search::series_version_search::series_versions_search(
        &pool,
        &command(
            "SeriesVersionsSearch",
            json!({"versionIds": [version], "episodeIds": [first]}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        message,
        "Completed search for 1 versions. 1 reports downloaded."
    );
    assert_eq!(adds(), before + 1);
    let version_grabs = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM history h JOIN history_series_versions v ON v.history_id = h.id
                 WHERE v.version_id = $1 AND h.event_type = 'grabbed'",
            )
            .bind(version)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(version_grabs().await, 2);

    // An episode search serves the main version and the version: the
    // best release goes to the main one, the next to the version.
    let second = episode_of(2).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("a2", "Possible.Agents.S01E02.1080p.WEB-DL-AAA", 12),
            magnet_item("b2", "Possible.Agents.S01E02.720p.HDTV-BBB", 13),
        ]);
    });
    let before = adds();
    denkeeper_server::search::search_commands::episode_search(
        &pool,
        &command("EpisodeSearch", json!({"episodeIds": [second]})),
    )
    .await
    .unwrap();
    assert_eq!(adds(), before + 2, "one each");
    assert_eq!(version_grabs().await, 3);

    // RSS: the feed's releases for the version too.
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("a4", "Possible.Agents.S01E04.1080p.WEB-DL-AAA", 14),
            magnet_item("b4", "Possible.Agents.S01E04.720p.HDTV-BBB", 15),
        ]);
    });
    let before = adds();
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(adds(), before + 2, "one each");
    assert_eq!(version_grabs().await, 4);
    // D192: refused while its grabs are in the queue, counted under the
    // delete's lock; once they're gone it goes.
    assert_eq!(
        denkeeper_db::library::delete_series_version(&pool, show.series, version)
            .await
            .unwrap(),
        denkeeper_db::library::SeriesVersionDeletion::DownloadsInQueue
    );
    sqlx::query(
        "UPDATE tracked_downloads SET gone_at = now()
         WHERE id IN (SELECT tracked_download_id FROM tracked_download_series_versions
                      WHERE version_id = $1)",
    )
    .bind(version)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        denkeeper_db::library::delete_series_version(&pool, show.series, version)
            .await
            .unwrap(),
        denkeeper_db::library::SeriesVersionDeletion::Deleted
    );
    let left: Vec<String> =
        sqlx::query_scalar("SELECT source_title FROM history WHERE series_id = $1 ORDER BY id")
            .bind(show.series)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        left,
        [
            "Possible.Agents.S01E02.1080p.WEB-DL-AAA",
            "Possible.Agents.S01E04.1080p.WEB-DL-AAA"
        ],
        "the main version's grabs stay; the version's history went with it"
    );
}

/// A version's delete re-checks the queue under its lock before any of
/// its files goes (D181's order): a download of the version in the queue
/// keeps the version with its files; once it is done, the version goes,
/// then its files.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_version_kept_for_its_download_keeps_its_files(pool: PgPool) {
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let version = denkeeper_db::library::add_series_version(&pool, show.series, "2160p", 1, true)
        .await
        .unwrap();
    let versioned = folders
        .series
        .join("Season 2/Possible Agents - S02E01 - 2160p.mkv");
    write_file(&versioned, 2048);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the version's file");

    let episode: i32 = sqlx::query_scalar(
        "SELECT id FROM episodes WHERE series_id = $1
         AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .fetch_one(&pool)
    .await
    .unwrap();
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-VER";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("ver", name, 9)]));
    let row = denkeeper_db::library::series_version(&pool, show.series, version)
        .await
        .unwrap()
        .unwrap();
    let decisions = denkeeper_server::search::release_search::interactive_search_for(
        &pool,
        denkeeper_server::search::release_search::SearchTarget::Episode(episode),
        Some(row),
    )
    .await
    .unwrap();
    let approved = decisions
        .iter()
        .find(|decision| decision.release.title == name)
        .unwrap();
    assert!(approved.approved(), "{:?}", approved.rejections);
    denkeeper_server::search::grab::grab(
        &pool,
        &denkeeper_server::search::grab::GrabRequest {
            decision: approved.clone(),
            series_id: show.series,
            episode_ids: vec![episode],
            declared: false,
            download_client_id: None,
            series_tags: Vec::new(),
            recent: false,
            source: denkeeper_server::search::grab::ReleaseSource::InteractiveSearch,
            version_id: Some(version),
        },
    )
    .await
    .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1);

    let kept = denkeeper_server::import::episode_version_files::delete_version(
        &pool,
        show.series,
        version,
    )
    .await
    .unwrap();
    assert_eq!(
        kept,
        denkeeper_db::library::SeriesVersionDeletion::DownloadsInQueue
    );
    assert!(versioned.is_file(), "the version keeps its file");
    assert_eq!(
        denkeeper_db::library::episode_version_files(&pool, show.series, Some(version))
            .await
            .unwrap()
            .len(),
        1,
        "and its record"
    );

    sqlx::query("UPDATE tracked_downloads SET state = 'imported'")
        .execute(&pool)
        .await
        .unwrap();
    let deleted = denkeeper_server::import::episode_version_files::delete_version(
        &pool,
        show.series,
        version,
    )
    .await
    .unwrap();
    assert_eq!(
        deleted,
        denkeeper_db::library::SeriesVersionDeletion::Deleted
    );
    assert!(!versioned.exists(), "its file went after the version");
    assert!(
        denkeeper_db::library::series_versions(&pool, Some(&[show.series]))
            .await
            .unwrap()
            .is_empty(),
        "the version is gone"
    );
}

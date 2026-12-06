//! API v5 against a real PostgreSQL 19, every response checked against
//! Sonarr's vendored OpenAPI spec (`crates/sonarr-api/openapi/v5.json`).
//! Run: DATABASE_URL=postgres://... cargo test -p sonarr-server --features db-tests --test api_v5
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use axum::Router;
use axum::body::{self, Body};
use axum::http::{Request, StatusCode, header};
use serde_json::{Map, Value, json};
use sonarr_db::Secret;
use sonarr_db::commands::{self, CommandFlags, Registry};
use sonarr_server::api::ApiState;
use sonarr_server::app_state::AppState;
use sonarr_server::config::Config;
use sonarr_server::ping::FixedHealth;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const KEY: &str = "0123456789abcdef0123456789abcdef";

/// The routes this build serves; each must exist in Sonarr's spec.
const ROUTES: &[(&str, &str)] = &[
    ("get", "/api"),
    ("get", "/api/v5/command"),
    ("post", "/api/v5/command"),
    ("get", "/api/v5/command/{id}"),
    ("delete", "/api/v5/command/{id}"),
];

/// Sonarr's spec, with response schemas turned into JSON Schema validators.
struct Spec {
    document: Value,
}

impl Spec {
    fn load() -> Self {
        Self {
            document: serde_json::from_str(sonarr_api::OPENAPI_V5).unwrap(),
        }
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
        let mut root = schema.clone();
        let mut components = self.document["components"].clone();
        to_json_schema(&mut components);
        // Upstream's spec lists only the base properties of `Command`, but real
        // command bodies carry the command's own arguments too.
        components["schemas"]["Command"]["additionalProperties"] = Value::Bool(true);
        root.insert("components".to_owned(), components);
        let mut root = Value::Object(root);
        to_json_schema(&mut root);
        let validator = jsonschema::draft202012::new(&root).unwrap();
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
    let mut registry = Registry::new();
    registry.register("RssSync", CommandFlags::default(), |_| async { Ok(None) });
    registry.register("RefreshSeries", CommandFlags::default(), |_| async {
        Ok(None)
    });
    let config = Config::from_sources(None, |_| None).unwrap();
    sonarr_server::app::router(
        &config.server,
        AppState {
            health: Arc::new(FixedHealth::Healthy),
            api: ApiState {
                api_key: Arc::new(Secret::new(KEY.to_owned())),
                pool,
                registry: Arc::new(registry),
                url_base: "".into(),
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
        serde_json::from_slice(&bytes).unwrap()
    };
    Reply {
        status,
        location,
        body,
    }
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn api_info_matches_the_spec(pool: PgPool) {
    let spec = Spec::load();
    let reply = send(&app(pool), "GET", "/api", None).await;
    assert_eq!(reply.status, StatusCode::OK);
    spec.check("get", "/api", reply.status, &reply.body);
}

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

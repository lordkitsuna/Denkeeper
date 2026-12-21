//! The music API (`/api/v1`, Lidarr's; D177) against a real PostgreSQL
//! 19, every response checked against Lidarr's vendored OpenAPI spec
//! (`crates/denkeeper-api/openapi/lidarr-v1.json`).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test api_v1
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use axum::Router;
use axum::body::{self, Body};
use axum::http::{Request, StatusCode, header};
use denkeeper_db::Secret;
use denkeeper_db::commands::Registry;
use denkeeper_server::api::ApiState;
use denkeeper_server::app_state::AppState;
use denkeeper_server::config::Config;
use denkeeper_server::lifecycle::Lifecycle;
use denkeeper_server::ping::FixedHealth;
use denkeeper_server::ui::ui_state::UiState;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const KEY: &str = "0123456789abcdef0123456789abcdef";

/// The routes this build serves under `/api/v1`; each must exist in
/// Lidarr's spec.
const ROUTES: &[(&str, &str)] = &[
    ("get", "/api/v1/system/status"),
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
];

struct Spec {
    document: Value,
}

impl Spec {
    fn load() -> Self {
        Self {
            document: serde_json::from_str(denkeeper_api::OPENAPI_LIDARR_V1).unwrap(),
        }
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
        let mut root = schema.clone();
        let mut components = self.document["components"].clone();
        to_json_schema(&mut components);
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
    let config = Config::from_sources(None, |_| None).unwrap();
    denkeeper_server::app::router(
        &config.server,
        AppState {
            health: Arc::new(FixedHealth::Healthy),
            ui: UiState::new(pool.clone()),
            api: ApiState {
                api_key: Arc::new(Secret::new(KEY.to_owned())),
                pool,
                registry: Arc::new(Registry::new()),
                url_base: "".into(),
                tmdb: None,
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
    assert_eq!(list.len(), 38);
    assert_eq!(list[0]["quality"]["name"], "Unknown");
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
    assert_eq!(names(&metadata.body), ["Standard", "None"]);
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
    assert_eq!(allowed("releaseStatuses", "releaseStatus"), ["Official"]);
    assert_eq!(
        standard.body["primaryAlbumTypes"][0]["albumType"]["name"], "Single",
        "Lidarr's order: by name descending"
    );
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

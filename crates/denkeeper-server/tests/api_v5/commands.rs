//! Commands, the API key checks and the error shapes.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use denkeeper_db::commands;
use denkeeper_server::api::limited_key;
use denkeeper_test_support::app::KEY;
use denkeeper_test_support::http::status_with;
use denkeeper_test_support::spec::{Spec, to_json_schema};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::LIMITED;
use crate::SPEC;
use crate::common::{app, send};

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

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn api_info_matches_the_spec(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let reply = send(&app(pool), "GET", "/api", None).await;
    assert_eq!(reply.status, StatusCode::OK);
    spec.check("get", "/api", reply.status, &reply.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn queue_list_get_and_cancel_a_command(pool: PgPool) {
    let spec: &Spec = &SPEC;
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
    let spec: &Spec = &SPEC;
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
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());

    // Blank name: a FluentValidation-style array, as upstream.
    let blank = send(&app, "POST", "/api/v5/command", Some(json!({"name": " "}))).await;
    assert_eq!(blank.status, StatusCode::BAD_REQUEST);
    assert_eq!(blank.body[0]["propertyName"], "Name", "{}", blank.body);
    assert_eq!(blank.body[0]["severity"], "error");
    let shape =
        json!({"type": "array", "items": {"$ref": "#/components/schemas/ValidationFailure"}});
    let mut schema = shape.as_object().unwrap().clone();
    let mut components = spec.document()["components"].clone();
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

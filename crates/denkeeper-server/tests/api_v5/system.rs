//! System: the log, shutdown and restart, disk space and the file system
//! browser.

use axum::http::StatusCode;
use denkeeper_server::lifecycle::Lifecycle;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{app, app_with, send};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_database_log_is_paged_and_filtered_by_level(pool: PgPool) {
    use denkeeper_db::log_events::{self, NewLogEvent};
    let spec: &Spec = &SPEC;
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

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn disk_space_lists_the_disks(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);
    let disks = send(&app, "GET", "/api/v5/diskspace", None).await;
    spec.check("get", "/api/v5/diskspace", disks.status, &disks.body);
    assert_eq!(disks.status, StatusCode::OK);
    for disk in disks.body.as_array().unwrap() {
        assert!(disk["path"].as_str().unwrap().starts_with('/'), "{disk}");
        assert!(
            disk["totalSpace"].as_i64().unwrap() >= disk["freeSpace"].as_i64().unwrap(),
            "a disk's free space fits in its total: {disk}"
        );
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn file_system_lists_folders_as_upstream(pool: PgPool) {
    let spec: &Spec = &SPEC;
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
    assert!(
        !top.body["directories"].as_array().unwrap().is_empty(),
        "the top level lists the system's folders: {}",
        top.body
    );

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
async fn shutdown_and_restart_stop_the_server(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let stopping = Lifecycle::default();
    let app = app_with(pool.clone(), None, stopping.clone());
    assert!(!stopping.stopping(), "a new server is not stopping");
    let shut = send(&app, "POST", "/api/v5/system/shutdown", None).await;
    spec.check("post", "/api/v5/system/shutdown", shut.status, &shut.body);
    assert_eq!(shut.body, json!({"shuttingDown": true}));
    assert!(stopping.stopping(), "a shutdown stops the server");
    assert!(!stopping.restarting(), "a shutdown is not a restart");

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
    assert!(restarting.stopping(), "a restart stops the server");
    assert!(restarting.restarting(), "a restart is marked as one");
}

/// The audit's S3: API answers (which carry API keys and settings) are
/// never cached or sniffed; covers keep their own caching.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn api_answers_are_not_cached_or_sniffed(pool: PgPool) {
    use axum::body::Body;
    use axum::http::{Request, header};
    use tower::ServiceExt;

    let app = app(pool);
    for path in ["/api/v5/settings/general", "/api/v5/nothing-here", "/ping"] {
        let response = app
            .clone()
            .oneshot(
                Request::get(path)
                    .header("X-Api-Key", denkeeper_test_support::app::KEY)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let headers = response.headers();
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .map(|value| value.as_bytes()),
            Some(&b"no-store"[..]),
            "{path}"
        );
        assert_eq!(
            headers
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .map(|value| value.as_bytes()),
            Some(&b"nosniff"[..]),
            "{path}"
        );
    }
}

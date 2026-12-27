//! Radarr's system routes: status, tasks and health.

use axum::http::StatusCode;
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn status_says_radarr_and_the_qualities_are_radarrs(pool: PgPool) {
    let spec: &Spec = &SPEC;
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

/// A command as the worker hands it to a handler.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn radarrs_system_routes_read_the_shared_state(pool: PgPool) {
    let spec: &Spec = &SPEC;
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
    assert!(
        !std::path::Path::new(&format!("{root}/manual/{manual}")).exists(),
        "deleting the backup removes its file from disk"
    );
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
async fn movie_health_is_radarrs(pool: PgPool) {
    let spec: &Spec = &SPEC;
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

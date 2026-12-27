//! Health checks.

use axum::Router;
use axum::http::StatusCode;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{app, app_with_folders, library_with_show, send, transmission_client};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn health_lists_failing_checks(pool: PgPool) {
    let spec: &Spec = &SPEC;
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
            .contains(&"rootFolderMissing".to_owned()),
        "a dismissed issue leaves the series' report"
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
            .unwrap(),
        "the kept dismissal is restored"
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
            .unwrap(),
        "the snoozed dismissal is restored"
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
    let spec: &Spec = &SPEC;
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
    let spec: &Spec = &SPEC;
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
    let spec: &Spec = &SPEC;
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
async fn the_poll_stores_client_folders_for_the_health_checks(pool: PgPool) {
    let server_folders = TestFolders::new();
    library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let fake = FakeTransmission::start().await;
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

    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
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
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    assert_eq!(checked().await, first);
}

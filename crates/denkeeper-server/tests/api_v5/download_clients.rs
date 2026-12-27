//! Download clients and remote path mappings.

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_test_support::spec::Spec;
use serde_json::json;
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app, field, first_validation_failure, library_with_show, magnet_item, send, torznab_feed,
    torznab_indexer, transmission_client,
};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn download_clients_are_validated_tested_and_masked(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let fake = FakeTransmission::start().await;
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

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn remote_path_mappings_are_validated_and_kept_as_directories(pool: PgPool) {
    let spec: &Spec = &SPEC;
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
    let fake = FakeIndexer::start().await;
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
async fn a_torrent_blackhole_takes_magnets_as_files_and_tracks_nothing(pool: PgPool) {
    let show = library_with_show(&pool).await;
    sqlx::query("UPDATE episodes SET monitored = true WHERE series_id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone());
    let fake = FakeIndexer::start().await;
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

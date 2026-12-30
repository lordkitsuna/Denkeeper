//! Settings: media management, UI, general, indexer and download client,
//! custom filters, and the provider settings pages.

use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_test_support::app::KEY;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app, automatic_setup, hear_everything, library_with_show, magnet_item, queued_notices,
    root_folder, send, torznab_feed, ui_page,
};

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
    let transmission = FakeTransmission::start().await;
    let fake = FakeIndexer::start().await;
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
    // The client the indexer names can't go, from the page or the API
    // (the audit's I7): the indexer's grabs would silently go elsewhere.
    let (status, page) = ui_page(
        &app,
        "POST",
        &format!("/settings/downloadclients/{id}/delete"),
        Some(""),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{page}");
    assert!(page.contains("Jackett tracker"), "{page}");
    let refused = send(
        &app,
        "DELETE",
        &format!("/api/v5/downloadclient/{id}"),
        None,
    )
    .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(
        send(&app, "GET", "/api/v5/downloadclient", None)
            .await
            .body
            .as_array()
            .map(Vec::len),
        Some(1),
        "the client stays"
    );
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

/// D53: the indexer and download client settings, and the maximum size
/// keeping a release from an RSS grab.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn indexer_and_download_client_settings_are_kept_and_used(pool: PgPool) {
    let spec: &Spec = &SPEC;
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
    let spec: &Spec = &SPEC;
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

/// D54: media management settings; deleted files and folders go to the
/// recycle bin, and a deleted file's episodes are unmonitored on request.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn media_management_settings_recycle_and_unmonitor(pool: PgPool) {
    let spec: &Spec = &SPEC;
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

    // Not upstream's: a bin that is or holds a download client's folder
    // (as its last poll stored it) is refused, or the daily cleanup would
    // delete downloads (the audit's J3).
    let downloads_disk = tempfile::tempdir().unwrap();
    let downloads_parent = downloads_disk.path().to_str().unwrap().to_owned();
    let downloads_folder = format!("{downloads_parent}/torrents/tv");
    std::fs::create_dir_all(&downloads_folder).unwrap();
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings: json!({"host": "localhost"}).as_object().unwrap().clone(),
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    sqlx::query("UPDATE download_clients SET folders = $2 WHERE id = $1")
        .bind(client)
        .bind(json!({"completed": downloads_folder}))
        .execute(&pool)
        .await
        .unwrap();
    for candidate in [&downloads_folder, &downloads_parent] {
        let mut downloads_bin = defaults.body.clone();
        downloads_bin["recycleBin"] = json!(candidate);
        let refused = send(
            &app,
            "PUT",
            "/api/v5/settings/mediamanagement/1",
            Some(downloads_bin),
        )
        .await;
        assert_eq!(
            refused.body[0]["errorCode"], "DownloadClientFolderValidator",
            "{candidate}"
        );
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
    assert!(
        !std::path::Path::new(&series_path).exists(),
        "the series folder leaves the library: {series_path}"
    );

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
    assert!(
        std::path::Path::new(&format!("{bin}/inside/old.mkv")).is_file(),
        "a refused cleanup keeps the bin's files"
    );
}

/// Media management settings that don't read never delete permanently: a
/// recycle bin that reads is kept while another field takes its default,
/// and one that doesn't stops every delete (and the bin's cleanup) until
/// the settings are saved with a bin again.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn unreadable_media_settings_delete_nothing_permanently(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let (_disk, root) = root_folder(&app).await;
    let bin_disk = tempfile::tempdir().unwrap();
    let bin = bin_disk.path().to_str().unwrap().to_owned();
    let series_path = format!("{root}/Possible Agents");
    let file = format!("{series_path}/Season 1/s01e01.mkv");
    std::fs::create_dir_all(format!("{series_path}/Season 1")).unwrap();
    std::fs::write(&file, b"video").unwrap();
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(&series_path)
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();

    // The stored bin doesn't read (a hand edit, say): nothing goes.
    denkeeper_db::client_settings::save_media_management_settings(&pool, &json!({"recycleBin": 5}))
        .await
        .unwrap();
    let delete = format!("/api/v5/episodefile/{}", show.file);
    let refused = send(&app, "DELETE", &delete, None).await;
    assert!(
        refused.status.is_server_error(),
        "the delete is refused: {} {}",
        refused.status,
        refused.body
    );
    assert!(
        std::path::Path::new(&file).is_file(),
        "the file isn't deleted permanently: {file}"
    );
    let cleanup = denkeeper_server::import::recycle_bin::clean_up_recycle_bin(&pool).await;
    assert!(cleanup.is_err(), "nor is the recycle bin cleaned up");
    let partial = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(json!({"recycleBinCleanupDays": 3})),
    )
    .await;
    assert_eq!(
        partial.status,
        StatusCode::BAD_REQUEST,
        "a save must name the bin: {}",
        partial.body
    );
    assert_eq!(partial.body[0]["propertyName"], "RecycleBin");
    // Shown as no bin, never as its placeholder; Radarr's and Lidarr's
    // routes still refuse a save that leaves it out.
    for path in [
        "/api/v5/settings/mediamanagement",
        "/api/v3/config/mediamanagement",
        "/api/v1/config/mediamanagement",
    ] {
        let shown = send(&app, "GET", path, None).await;
        assert_eq!(shown.body["recycleBin"], "", "{path}: {}", shown.body);
        // Saved back whole, the empty bin shown isn't "none": that would
        // delete permanently.
        let put = format!("{path}/1");
        let round_trip = send(&app, "PUT", &put, Some(shown.body.clone())).await;
        assert_eq!(
            round_trip.status,
            StatusCode::BAD_REQUEST,
            "{put}: {}",
            round_trip.body
        );
    }
    let partial = send(
        &app,
        "PUT",
        "/api/v3/config/mediamanagement/1",
        Some(json!({"recycleBinCleanupDays": 3})),
    )
    .await;
    assert_eq!(
        partial.status,
        StatusCode::BAD_REQUEST,
        "Radarr's save must name the bin too: {}",
        partial.body
    );
    let health = send(&app, "GET", "/api/v5/health", None).await;
    let spec: &Spec = &SPEC;
    spec.check("get", "/api/v5/health", health.status, &health.body);
    let issue = health
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|issue| issue["source"] == "RecyclingBinCheck")
        .unwrap_or_else(|| panic!("a recycle bin warning: {}", health.body))
        .clone();
    assert_eq!(issue["type"], "warning", "{issue}");
    assert!(
        !issue["message"].as_str().unwrap().contains('\0'),
        "{issue}"
    );

    // Another field that doesn't read: the bin, which does, is used.
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"recycleBin": bin, "recycleBinCleanupDays": "weekly"}),
    )
    .await
    .unwrap();
    let shown = send(&app, "GET", "/api/v5/settings/mediamanagement", None).await;
    assert_eq!(
        (
            shown.body["recycleBin"].clone(),
            shown.body["recycleBinCleanupDays"].clone()
        ),
        (json!(bin), json!(7)),
        "{}",
        shown.body
    );
    let deleted = send(&app, "DELETE", &delete, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    assert_eq!(
        std::fs::read(format!("{bin}/Possible Agents/Season 1/s01e01.mkv")).unwrap(),
        b"video",
        "the file is in the recycle bin"
    );
}

/// D55: the UI settings, kept with upstream's defaults and rules.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn ui_settings_are_validated_and_kept(pool: PgPool) {
    let spec: &Spec = &SPEC;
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
    let spec: &Spec = &SPEC;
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
    chosen["proxyPassword"] = json!("proxy secret");
    chosen["backupRetention"] = json!(14);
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

    // A partial body keeps the stored host settings it leaves out, not only
    // the config file's: the proxy, backups and sign-in stay as saved.
    let partial = json!({"instanceName": "Home Two"});
    let kept = send(&app, "PUT", "/api/v5/settings/general/1", Some(partial)).await;
    assert_eq!(kept.status, StatusCode::ACCEPTED, "{}", kept.body);
    let shown = send(&app, "GET", "/api/v5/settings/general", None).await;
    assert_eq!(
        (
            shown.body["instanceName"].clone(),
            shown.body["proxyEnabled"].clone(),
            shown.body["proxyHostname"].clone(),
            shown.body["proxyPassword"].clone(),
            shown.body["backupRetention"].clone(),
            shown.body["authenticationRequired"].clone(),
        ),
        (
            json!("Home Two"),
            json!(true),
            json!("proxy.local"),
            json!("proxy secret"),
            json!(14),
            json!("disabledForLocalAddresses"),
        ),
        "only the instance name changed: {}",
        shown.body
    );

    // Upstream's mask sent back for a secret keeps it: the proxy password
    // as stored, the account's password unchanged (no confirmation needed).
    let masked = json!({"password": "********", "proxyPassword": "********"});
    let kept = send(&app, "PUT", "/api/v5/settings/general/1", Some(masked)).await;
    assert_eq!(kept.status, StatusCode::ACCEPTED, "{}", kept.body);
    let shown = send(&app, "GET", "/api/v5/settings/general", None).await;
    assert_eq!(
        shown.body["proxyPassword"], "proxy secret",
        "the mask isn't stored as the password"
    );
    let unchanged: String =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE username = 'owner'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(unchanged, hash, "the mask changes no password");
}

/// A settings `PUT` changes only the fields it sends; the others keep
/// their stored values. Upstream's binder (and Denkeeper before) gave them
/// the type's defaults: an omitted `recycleBin` turned the bin off.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn settings_left_out_of_a_put_keep_their_values(pool: PgPool) {
    let app = app(pool.clone());
    let bin_disk = tempfile::tempdir().unwrap();
    let bin = bin_disk.path().to_str().unwrap().to_owned();
    let put = |path: &'static str, body: Value| {
        let app = app.clone();
        async move {
            let reply = send(&app, "PUT", path, Some(body)).await;
            assert_eq!(reply.status, StatusCode::ACCEPTED, "{path}: {}", reply.body);
            send(&app, "GET", path.trim_end_matches("/1"), None)
                .await
                .body
        }
    };

    let mut media = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    media["recycleBin"] = json!(bin);
    media["recycleBinCleanupDays"] = json!(3);
    put("/api/v5/settings/mediamanagement/1", media).await;
    let media = put(
        "/api/v5/settings/mediamanagement/1",
        json!({"autoUnmonitorPreviouslyDownloadedEpisodes": true}),
    )
    .await;
    assert_eq!(
        (
            media["recycleBin"].clone(),
            media["recycleBinCleanupDays"].clone(),
            media["autoUnmonitorPreviouslyDownloadedEpisodes"].clone(),
        ),
        (json!(bin), json!(3), json!(true)),
        "the recycle bin stays on: {media}"
    );

    let mut ui = send(&app, "GET", "/api/v5/settings/ui", None).await.body;
    ui["firstDayOfWeek"] = json!(1);
    put("/api/v5/settings/ui/1", ui).await;
    let ui = put("/api/v5/settings/ui/1", json!({"THEME": "dark"})).await;
    assert_eq!(
        (ui["firstDayOfWeek"].clone(), ui["theme"].clone()),
        (json!(1), json!("dark")),
        "{ui}"
    );

    put(
        "/api/v5/settings/indexer/1",
        json!({"minimumAge": 0, "retention": 0, "maximumSize": 512, "rssSyncInterval": 15}),
    )
    .await;
    let indexer = put("/api/v5/settings/indexer/1", json!({"rssSyncInterval": 30})).await;
    assert_eq!(
        (
            indexer["maximumSize"].clone(),
            indexer["rssSyncInterval"].clone()
        ),
        (json!(512), json!(30)),
        "{indexer}"
    );

    put(
        "/api/v5/settings/importlist/1",
        json!({"listSyncLevel": "logOnly"}),
    )
    .await;
    let lists = put("/api/v5/settings/importlist/1", json!({"id": 1})).await;
    assert_eq!(lists["listSyncLevel"], "logOnly", "{lists}");

    let naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    let renamed = put("/api/v5/settings/naming/1", json!({"renameEpisodes": true})).await;
    assert_eq!(
        (
            renamed["renameEpisodes"].clone(),
            renamed["standardEpisodeFormat"].clone(),
            renamed["seriesFolderFormat"].clone(),
        ),
        (
            json!(true),
            naming["standardEpisodeFormat"].clone(),
            naming["seriesFolderFormat"].clone(),
        ),
        "the formats stay: {renamed}"
    );
}

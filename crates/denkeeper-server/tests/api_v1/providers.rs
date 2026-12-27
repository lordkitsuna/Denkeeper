//! Indexers, download clients, metadata consumers and connections.

use axum::http::StatusCode;
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app};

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
async fn music_indexers_are_lidarrs_and_linked_to_the_other_copies(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);

    // Lidarr's fields, presets and info link.
    let schema = send(&app, "GET", "/api/v1/indexer/schema", None).await;
    spec.check("get", "/api/v1/indexer/schema", schema.status, &schema.body);
    let template = |implementation: &str| {
        schema
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|template| template["implementation"] == implementation)
            .unwrap()
            .clone()
    };
    let newznab = template("Newznab");
    assert_eq!(
        newznab["infoLink"],
        "https://wiki.servarr.com/lidarr/supported#newznab"
    );
    assert_eq!(
        field(&newznab, "categories"),
        json!([3000, 3010, 3030, 3040])
    );
    let names: Vec<&str> = newznab["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "baseUrl",
            "apiPath",
            "apiKey",
            "categories",
            "earlyReleaseLimit",
            "additionalParameters"
        ]
    );
    assert_eq!(newznab.get("seasonSearchMaximumSingleEpisodeAge"), None);
    assert_eq!(newznab["presets"].as_array().unwrap().len(), 10);
    assert_eq!(newznab["presets"][9]["name"], "VeryCouch LazyMuch");
    let torznab_template = template("Torznab");
    assert_eq!(
        field(&torznab_template, "seedCriteria.discographySeedTime"),
        Value::Null
    );
    assert!(
        torznab_template["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field["name"] == "seedCriteria.discographySeedTime"),
        "the Torznab template lists the discography seed time, empty: {}",
        torznab_template
    );
    let flags = send(&app, "GET", "/api/v1/indexerflag", None).await;
    spec.check("get", "/api/v1/indexerflag", flags.status, &flags.body);
    assert_eq!(flags.body.as_array().unwrap().len(), 7);
    assert_eq!(
        flags.body[3],
        json!({"id": 8, "name": "Internal", "nameLower": "internal"})
    );

    // A music indexer is the music's only.
    let mut body = torznab("Tracker", json!([3000]));
    body["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "earlyReleaseLimit", "value": 7}));
    let music = send(&app, "POST", "/api/v1/indexer", Some(body)).await;
    assert_eq!(music.status, StatusCode::CREATED, "{}", music.body);
    spec.check("post", "/api/v1/indexer", music.status, &music.body);
    let music_id = music.body["id"].as_i64().unwrap();
    assert_eq!(
        music.location.as_deref(),
        Some(format!("/api/v1/indexer/{music_id}").as_str())
    );
    assert_eq!(field(&music.body, "earlyReleaseLimit"), 7);
    assert_eq!(
        send(&app, "GET", "/api/v5/indexer", None).await.body,
        json!([])
    );
    assert_eq!(
        send(&app, "GET", "/api/v3/indexer", None).await.body,
        json!([])
    );
    let wrong = send(&app, "GET", &format!("/api/v3/indexer/{music_id}"), None).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);

    // The same indexer added to the shows and the movies links to it.
    let mut show_body = torznab("Tracker", json!([5030]));
    show_body["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "failDownloads", "value": [0, 1, 2]}));
    let show = send(&app, "POST", "/api/v5/indexer", Some(show_body)).await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();
    let movie = send(
        &app,
        "POST",
        "/api/v3/indexer",
        Some(torznab("Tracker", json!([2000]))),
    )
    .await;
    assert_eq!(movie.status, StatusCode::CREATED, "{}", movie.body);
    let movie_id = movie.body["id"].as_i64().unwrap();

    // A change through Lidarr's API reaches both; categories, the early
    // limit and the shows' fail downloads (the music has none) stay.
    let mut edited = music.body.clone();
    edited["name"] = json!("Tracker 2");
    edited["priority"] = json!(10);
    for field in edited["fields"].as_array_mut().unwrap() {
        match field["name"].as_str().unwrap() {
            "baseUrl" => field["value"] = json!("http://127.0.0.1:1/8/"),
            "categories" => field["value"] = json!([3000, 3010]),
            _ => {}
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/indexer/{music_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v1/indexer/{id}", saved.status, &saved.body);
    for path in [
        format!("/api/v5/indexer/{show_id}"),
        format!("/api/v3/indexer/{movie_id}"),
    ] {
        let other = send(&app, "GET", &path, None).await;
        assert_eq!(other.body["name"], "Tracker 2", "{path}");
        assert_eq!(other.body["priority"], 10, "{path}");
        assert_eq!(field(&other.body, "baseUrl"), "http://127.0.0.1:1/8/");
    }
    let show = send(&app, "GET", &format!("/api/v5/indexer/{show_id}"), None).await;
    assert_eq!(field(&show.body, "categories"), json!([5030]));
    assert_eq!(field(&show.body, "failDownloads"), json!([0, 1, 2]));

    // A change through Sonarr's API reaches the music's copy.
    let mut back = show.body.clone();
    back["priority"] = json!(30);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/indexer/{show_id}"),
        Some(back),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let music = send(&app, "GET", &format!("/api/v1/indexer/{music_id}"), None).await;
    spec.check("get", "/api/v1/indexer/{id}", music.status, &music.body);
    assert_eq!(music.body["priority"], 30);
    assert_eq!(field(&music.body, "categories"), json!([3000, 3010]));
    assert_eq!(field(&music.body, "earlyReleaseLimit"), 7);

    // Lidarr's validator: categories required; the discography seed time's
    // warning, which forceTest lets through.
    let mut empty = torznab("Other", json!([]));
    empty["enableRss"] = json!(true);
    let refused = send(&app, "POST", "/api/v1/indexer/test", Some(empty)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["errorMessage"],
        "'Categories' must be provided"
    );
    let mut warned = torznab("Other", json!([3000]));
    warned["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "seedCriteria.discographySeedTime", "value": 0}));
    let refused = send(&app, "POST", "/api/v1/indexer/test", Some(warned.clone())).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["propertyName"],
        "SeedCriteria.DiscographySeedTime"
    );
    assert_eq!(refused.body[0]["severity"], "warning");
    let forced = send(
        &app,
        "POST",
        "/api/v1/indexer/test?forceTest=true",
        Some(warned),
    )
    .await;
    assert_eq!(forced.status, StatusCode::BAD_REQUEST);
    assert_ne!(
        forced.body[0]["propertyName"], "SeedCriteria.DiscographySeedTime",
        "{}",
        forced.body
    );

    // Bulk edits answer 202, as Lidarr's controller.
    let bulk = send(
        &app,
        "PUT",
        "/api/v1/indexer/bulk",
        Some(json!({"ids": [music_id], "priority": 40})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::ACCEPTED, "{}", bulk.body);
    assert_eq!(bulk.body[0]["priority"], 40);

    // The indexer settings are the shared row.
    let config = send(&app, "GET", "/api/v1/config/indexer", None).await;
    spec.check("get", "/api/v1/config/indexer", config.status, &config.body);
    let mut changed = config.body.clone();
    changed["retention"] = json!(1200);
    let saved = send(&app, "PUT", "/api/v1/config/indexer/1", Some(changed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/config/indexer/{id}",
        saved.status,
        &saved.body,
    );
    let shows = send(&app, "GET", "/api/v5/settings/indexer", None).await;
    assert_eq!(shows.body["retention"], 1200);

    // Deleting a copy leaves the others; v1 answers 200 `{}`.
    let deleted = send(&app, "DELETE", &format!("/api/v1/indexer/{music_id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    let none = send(&app, "GET", "/api/v1/indexer", None).await;
    spec.check("get", "/api/v1/indexer", none.status, &none.body);
    assert_eq!(none.body, json!([]));
    assert_eq!(
        send(&app, "GET", "/api/v5/indexer", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1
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
async fn music_download_clients_are_lidarrs_and_linked_to_the_other_copies(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);

    // Lidarr's names, defaults and help texts.
    let schema = send(&app, "GET", "/api/v1/downloadclient/schema", None).await;
    spec.check(
        "get",
        "/api/v1/downloadclient/schema",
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
        "https://wiki.servarr.com/lidarr/supported#qbittorrent"
    );
    assert_eq!(field(&qbittorrent, "musicCategory"), "lidarr");
    assert_eq!(field(&template("Sabnzbd"), "musicCategory"), "music");
    assert_eq!(field(&template("Nzbget"), "musicCategory"), "Music");
    let names: Vec<&str> = qbittorrent["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"recentMusicPriority"),
        "qBittorrent's template has the recent music priority: {:?}",
        names
    );
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("tv") || *name == "addSeriesTags"),
        "qBittorrent's music template has none of Sonarr's TV fields: {:?}",
        names
    );

    // A music client, linked to the shows' and the movies' copies; each
    // keeps its own category.
    let music = send(
        &app,
        "POST",
        "/api/v1/downloadclient",
        Some(transmission("Box", ("musicCategory", "lidarr"))),
    )
    .await;
    assert_eq!(music.status, StatusCode::CREATED, "{}", music.body);
    spec.check("post", "/api/v1/downloadclient", music.status, &music.body);
    let music_id = music.body["id"].as_i64().unwrap();
    assert_eq!(
        music.location.as_deref(),
        Some(format!("/api/v1/downloadclient/{music_id}").as_str())
    );
    let show = send(
        &app,
        "POST",
        "/api/v5/downloadclient",
        Some(transmission("Box", ("tvCategory", "sonarr"))),
    )
    .await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();
    let movie = send(
        &app,
        "POST",
        "/api/v3/downloadclient",
        Some(transmission("Box", ("movieCategory", "radarr"))),
    )
    .await;
    assert_eq!(movie.status, StatusCode::CREATED, "{}", movie.body);
    let movie_id = movie.body["id"].as_i64().unwrap();
    let mut edited = music.body.clone();
    edited["priority"] = json!(5);
    for field in edited["fields"].as_array_mut().unwrap() {
        match field["name"].as_str().unwrap() {
            "port" => field["value"] = json!(2),
            "musicCategory" => field["value"] = json!("tunes"),
            _ => {}
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/downloadclient/{music_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/downloadclient/{id}",
        saved.status,
        &saved.body,
    );
    for (path, category, value) in [
        (
            format!("/api/v5/downloadclient/{show_id}"),
            "tvCategory",
            "sonarr",
        ),
        (
            format!("/api/v3/downloadclient/{movie_id}"),
            "movieCategory",
            "radarr",
        ),
    ] {
        let other = send(&app, "GET", &path, None).await;
        assert_eq!(other.body["priority"], 5, "{path}");
        assert_eq!(field(&other.body, "port"), 2, "{path}");
        assert_eq!(field(&other.body, category), value, "{path}");
    }
    let music = send(
        &app,
        "GET",
        &format!("/api/v1/downloadclient/{music_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/downloadclient/{id}",
        music.status,
        &music.body,
    );
    assert_eq!(field(&music.body, "musicCategory"), "tunes");

    // Lidarr's validator under its names.
    let mut bad = transmission("Other", ("musicCategory", "no spaces"));
    bad["enable"] = json!(true);
    let refused = send(&app, "POST", "/api/v1/downloadclient", Some(bad)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "MusicCategory");

    // Bulk edits answer 202.
    let bulk = send(
        &app,
        "PUT",
        "/api/v1/downloadclient/bulk",
        Some(json!({"ids": [music_id], "priority": 7})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::ACCEPTED, "{}", bulk.body);
    assert_eq!(bulk.body[0]["priority"], 7);

    // The client settings and remote path mappings are the shared ones.
    let config = send(&app, "GET", "/api/v1/config/downloadclient", None).await;
    spec.check(
        "get",
        "/api/v1/config/downloadclient",
        config.status,
        &config.body,
    );
    let mut changed = config.body.clone();
    changed["autoRedownloadFailed"] = json!(false);
    let saved = send(
        &app,
        "PUT",
        "/api/v1/config/downloadclient/1",
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/config/downloadclient/{id}",
        saved.status,
        &saved.body,
    );
    let shows = send(&app, "GET", "/api/v5/settings/downloadclient", None).await;
    assert_eq!(shows.body["autoRedownloadFailed"], false);
    let folder = tempfile::tempdir().unwrap();
    let path = format!("{}/", folder.path().display());
    let created = send(
        &app,
        "POST",
        "/api/v1/remotepathmapping",
        Some(json!({"host": "seedbox", "remotePath": "/downloads", "localPath": path})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v1/remotepathmapping",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v1/remotepathmapping/{id}").as_str())
    );
    let mut moved = created.body.clone();
    moved["remotePath"] = json!("/data");
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v1/remotepathmapping/{id}"),
        Some(moved),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    let shows = send(&app, "GET", "/api/v5/remotepathmapping", None).await;
    assert_eq!(shows.body[0]["remotePath"], "/data/");
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/remotepathmapping/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);

    // Deleting the music's copy leaves the others.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/downloadclient/{music_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    let none = send(&app, "GET", "/api/v1/downloadclient", None).await;
    spec.check("get", "/api/v1/downloadclient", none.status, &none.body);
    assert_eq!(none.body, json!([]));
    let shows = send(&app, "GET", "/api/v5/downloadclient", None).await;
    assert_eq!(shows.body.as_array().unwrap().len(), 1);
}

/// A Telegram connection with nothing turned on (so saving doesn't test
/// it).
fn telegram(name: &str, chat: &str) -> Value {
    json!({
        "name": name, "implementation": "Telegram", "configContract": "TelegramSettings",
        "tags": [],
        "fields": [
            {"name": "botToken", "value": "token"},
            {"name": "chatId", "value": chat},
        ]
    })
}

/// Lidarr's metadata consumers are the music's own (D177).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_metadata_consumers_are_lidarrs(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);
    let schema = send(&app, "GET", "/api/v1/metadata/schema", None).await;
    spec.check(
        "get",
        "/api/v1/metadata/schema",
        schema.status,
        &schema.body,
    );
    let consumers: Vec<(&str, Vec<&str>)> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| {
            (
                template["implementationName"].as_str().unwrap(),
                template["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|field| field["name"].as_str().unwrap())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        consumers,
        [
            (
                "Kodi (XBMC) / Emby",
                vec![
                    "artistMetadata",
                    "albumMetadata",
                    "artistImages",
                    "albumImages"
                ]
            ),
            (
                "Roksbox",
                vec!["trackMetadata", "artistImages", "albumImages"]
            ),
            ("WDTV", vec!["trackMetadata"]),
        ]
    );
    assert_eq!(
        schema.body[0]["infoLink"],
        "https://wiki.servarr.com/lidarr/supported#xbmcmetadata"
    );
    assert_eq!(
        schema.body[1]["fields"][0]["helpText"],
        "Album\\filename.xml"
    );
    assert_eq!(schema.body[1]["fields"][1]["section"], "image");

    let listed = send(&app, "GET", "/api/v1/metadata", None).await;
    spec.check("get", "/api/v1/metadata", listed.status, &listed.body);
    let seeded = listed.body.as_array().unwrap();
    assert_eq!(seeded.len(), 3, "Lidarr's three, seeded");
    assert!(
        seeded.iter().all(|consumer| consumer["enable"] == false),
        "Lidarr's three metadata consumers are seeded off: {}",
        listed.body
    );
    let mut kodi = seeded[0].clone();
    assert_eq!(kodi["implementation"], "XbmcMetadata");
    let kodi_id = kodi["id"].as_i64().unwrap();
    kodi["enable"] = json!(true);
    kodi["fields"][3]["value"] = json!(false);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/metadata/{kodi_id}"),
        Some(kodi),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v1/metadata/{id}", saved.status, &saved.body);
    let shown = send(&app, "GET", &format!("/api/v1/metadata/{kodi_id}"), None).await;
    assert_eq!(shown.body["enable"], true);
    assert_eq!(shown.body["fields"][3]["value"], false);

    // The other libraries' consumers are apart.
    let wrong = send(&app, "GET", &format!("/api/v3/metadata/{kodi_id}"), None).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
    let shows = send(&app, "GET", "/api/v5/metadata", None).await;
    assert!(
        shows
            .body
            .as_array()
            .unwrap()
            .iter()
            .all(|consumer| consumer["enable"] == false),
        "turning on a music consumer leaves the series consumers off: {}",
        shows.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_connections_have_lidarrs_events_and_link_to_the_other_copies(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);

    // Lidarr's events, fields and links.
    let schema = send(&app, "GET", "/api/v1/notification/schema", None).await;
    spec.check(
        "get",
        "/api/v1/notification/schema",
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
    assert_eq!(emby["supportsOnReleaseImport"], true);
    assert_eq!(emby["supportsOnUpgrade"], true);
    assert_eq!(emby["supportsOnDownloadFailure"], false);
    assert_eq!(emby.get("onSeriesAdd"), None);
    assert_eq!(emby.get("onManualInteractionRequired"), None);
    assert!(
        emby["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|field| field["name"] != "mapFrom"),
        "Emby's music connection has no path mapping fields: {}",
        emby
    );
    let telegram_template = template("Telegram");
    assert_eq!(telegram_template["supportsOnRename"], false);
    assert_eq!(telegram_template["supportsOnTrackRetag"], false);
    assert_eq!(telegram_template["supportsOnArtistAdd"], true);
    let discord = template("Discord");
    assert_eq!(
        discord["infoLink"],
        "https://wiki.servarr.com/lidarr/supported#discord"
    );
    assert_eq!(
        field(&discord, "importFields"),
        json!((0..10).collect::<Vec<i32>>())
    );
    assert_eq!(
        template("Webhook")["link"],
        "https://wiki.servarr.com/lidarr/settings#connections"
    );

    // A shows' Telegram with the instance name in its title, and the same
    // chat added to the music, linked.
    let mut show_body = telegram("Chat", "42");
    show_body["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "includeInstanceNameInTitle", "value": true}));
    let show = send(&app, "POST", "/api/v5/connection", Some(show_body)).await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();
    let music = send(
        &app,
        "POST",
        "/api/v1/notification",
        Some(telegram("Chat", "42")),
    )
    .await;
    assert_eq!(music.status, StatusCode::CREATED, "{}", music.body);
    spec.check("post", "/api/v1/notification", music.status, &music.body);
    let music_id = music.body["id"].as_i64().unwrap();
    assert_eq!(
        music.location.as_deref(),
        Some(format!("/api/v1/notification/{music_id}").as_str())
    );

    // An event turned on makes it enabled and tested; forceSave skips the
    // test on PUT. The chat reaches the shows' copy, its instance name
    // option stays.
    let mut enabled = music.body.clone();
    enabled["onReleaseImport"] = json!(true);
    enabled["onArtistAdd"] = json!(true);
    for field in enabled["fields"].as_array_mut().unwrap() {
        if field["name"] == "chatId" {
            field["value"] = json!("43");
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/notification/{music_id}?forceSave=true"),
        Some(enabled),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/notification/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["onReleaseImport"], true);
    assert_eq!(saved.body["onArtistAdd"], true);
    let show = send(&app, "GET", &format!("/api/v5/connection/{show_id}"), None).await;
    assert_eq!(field(&show.body, "chatId"), "43");
    assert_eq!(field(&show.body, "includeInstanceNameInTitle"), true);
    let music = send(
        &app,
        "GET",
        &format!("/api/v1/notification/{music_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/notification/{id}",
        music.status,
        &music.body,
    );
    assert_eq!(music.body["onArtistAdd"], true);
    assert_eq!(
        field(&music.body, "includeInstanceNameInTitle"),
        Value::Null
    );

    // Lidarr's validator.
    let mut empty = telegram("Other", "");
    empty["onGrab"] = json!(true);
    let refused = send(&app, "POST", "/api/v1/notification", Some(empty)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "ChatId");

    // Deleting the music's copy leaves the shows'.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/notification/{music_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    let none = send(&app, "GET", "/api/v1/notification", None).await;
    spec.check("get", "/api/v1/notification", none.status, &none.body);
    assert_eq!(none.body, json!([]));
    let shows = send(&app, "GET", "/api/v5/connection", None).await;
    assert_eq!(shows.body.as_array().unwrap().len(), 1);
}

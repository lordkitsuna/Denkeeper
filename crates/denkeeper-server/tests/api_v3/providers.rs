//! Indexers, download clients and connections: each library's copy, linked
//! (D129 to D131).

use axum::http::StatusCode;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_fakes::webhook::FakeReceiver;
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app, field, movie_details};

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

/// A Discord connection with nothing turned on (so saving doesn't test it).
fn discord(name: &str, grab_fields: Value) -> Value {
    json!({
        "name": name, "implementation": "Discord", "configContract": "DiscordSettings",
        "tags": [],
        "fields": [
            {"name": "webHookUrl", "value": "http://127.0.0.1:1/hook"},
            {"name": "username", "value": "bot"},
            {"name": "grabFields", "value": grab_fields},
        ]
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn indexers_are_each_librarys_copy_linked(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool, None);

    // Radarr's fields, presets and info link.
    let schema = send(&app, "GET", "/api/v3/indexer/schema", None).await;
    spec.check("get", "/api/v3/indexer/schema", schema.status, &schema.body);
    let newznab = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["implementation"] == "Newznab")
        .unwrap();
    assert_eq!(
        newznab["infoLink"],
        "https://wiki.servarr.com/radarr/supported#newznab"
    );
    assert_eq!(
        field(newznab, "categories"),
        json!([2000, 2010, 2020, 2030, 2040, 2045, 2050, 2060])
    );
    assert_eq!(field(newznab, "removeYear"), json!(false));
    assert_eq!(newznab.get("seasonSearchMaximumSingleEpisodeAge"), None);
    assert!(
        newznab["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|field| field["name"] != "animeCategories"),
        "Radarr's Newznab schema has no anime categories: {}",
        newznab
    );
    assert_eq!(newznab["presets"].as_array().unwrap().len(), 10);
    let languages = newznab["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == "multiLanguages")
        .unwrap();
    assert_eq!(languages["selectOptions"][0]["name"], "Original");
    assert_eq!(languages["selectOptions"][0]["dividerAfter"], true);
    assert_eq!(languages["selectOptions"][1]["dividerAfter"], false);
    let shows_schema = send(&app, "GET", "/api/v5/indexer/schema", None).await;
    let shows_languages = shows_schema.body[0]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == "multiLanguages")
        .unwrap()
        .clone();
    assert_eq!(
        shows_languages["selectOptions"][0].get("dividerAfter"),
        None,
        "v5 has none"
    );

    // A movie indexer is the movies' only.
    let movies = send(
        &app,
        "POST",
        "/api/v3/indexer",
        Some(torznab("Tracker", json!([2000]))),
    )
    .await;
    assert_eq!(movies.status, StatusCode::CREATED, "{}", movies.body);
    spec.check("post", "/api/v3/indexer", movies.status, &movies.body);
    let movie_id = movies.body["id"].as_i64().unwrap();
    assert_eq!(
        movies.location.as_deref(),
        Some(format!("/api/v3/indexer/{movie_id}").as_str())
    );
    assert_eq!(field(&movies.body, "requiredFlags"), json!([]));
    let shows = send(&app, "GET", "/api/v5/indexer", None).await;
    assert_eq!(shows.body, json!([]));
    let wrong = send(&app, "GET", &format!("/api/v5/indexer/{movie_id}"), None).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);

    // The same indexer added to the shows (as Prowlarr adds it to each
    // app) links to it; the name is unique per library only.
    let mut show_body = torznab("Tracker", json!([5030]));
    show_body["seasonSearchMaximumSingleEpisodeAge"] = json!(7);
    let show = send(&app, "POST", "/api/v5/indexer", Some(show_body)).await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();
    assert_ne!(show_id, movie_id);
    let duplicate = send(
        &app,
        "POST",
        "/api/v3/indexer",
        Some(torznab("tracker", json!([2000]))),
    )
    .await;
    assert_eq!(duplicate.status, StatusCode::BAD_REQUEST);
    assert_eq!(duplicate.body[0]["errorMessage"], "Should be unique");

    // A change to the shared fields reaches the other copy; categories and
    // the shows' own fields stay.
    let mut edited = movies.body.clone();
    edited["name"] = json!("Tracker 2");
    edited["priority"] = json!(10);
    for field in edited["fields"].as_array_mut().unwrap() {
        match field["name"].as_str().unwrap() {
            "baseUrl" => field["value"] = json!("http://127.0.0.1:1/8/"),
            "categories" => field["value"] = json!([2000, 2040]),
            // Radarr's Hindi; Sonarr's 26 is Arabic, so it stays here.
            "multiLanguages" => field["value"] = json!([26]),
            _ => {}
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/indexer/{movie_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v3/indexer/{id}", saved.status, &saved.body);
    let show = send(&app, "GET", &format!("/api/v5/indexer/{show_id}"), None).await;
    assert_eq!(show.body["name"], "Tracker 2");
    assert_eq!(show.body["priority"], 10);
    assert_eq!(field(&show.body, "baseUrl"), "http://127.0.0.1:1/8/");
    assert_eq!(field(&show.body, "categories"), json!([5030]));
    assert_eq!(field(&show.body, "multiLanguages"), json!([]));
    assert_eq!(show.body["seasonSearchMaximumSingleEpisodeAge"], 7);
    let mut back = show.body.clone();
    back["enableRss"] = json!(false);
    back["priority"] = json!(30);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/indexer/{show_id}"),
        Some(back),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let movie = send(&app, "GET", &format!("/api/v3/indexer/{movie_id}"), None).await;
    spec.check("get", "/api/v3/indexer/{id}", movie.status, &movie.body);
    assert_eq!(movie.body["priority"], 30);
    assert_eq!(field(&movie.body, "categories"), json!([2000, 2040]));

    // A release profile picks among the movies' indexers.
    let profile = |indexer: i64| json!({"name": "Only here", "enabled": true, "required": ["x"], "ignored": [], "indexerId": indexer, "tags": []});
    let refused = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(profile(show_id)),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["errorMessage"], "Indexer does not exist");
    let taken = send(
        &app,
        "POST",
        "/api/v3/releaseprofile",
        Some(profile(movie_id)),
    )
    .await;
    assert_eq!(taken.status, StatusCode::CREATED, "{}", taken.body);

    // Radarr's validator and options: categories required; forceTest lets
    // the settings' warnings through, so the test itself then fails.
    let mut empty = torznab("Other", json!([]));
    empty["enableRss"] = json!(true);
    let refused = send(&app, "POST", "/api/v3/indexer/test", Some(empty)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["errorMessage"],
        "'Categories' must be provided"
    );
    let mut warned = torznab("Other", json!([2000]));
    warned["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "seedCriteria.seedRatio", "value": 0}));
    let refused = send(&app, "POST", "/api/v3/indexer/test", Some(warned.clone())).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "SeedCriteria.SeedRatio");
    assert_eq!(refused.body[0]["severity"], "warning");
    let forced = send(
        &app,
        "POST",
        "/api/v3/indexer/test?forceTest=true",
        Some(warned),
    )
    .await;
    assert_eq!(forced.status, StatusCode::BAD_REQUEST);
    assert_ne!(
        forced.body[0]["propertyName"], "SeedCriteria.SeedRatio",
        "{}",
        forced.body
    );

    // Deleting a copy leaves the other library's; v3 answers 200 `{}`.
    let deleted = send(&app, "DELETE", &format!("/api/v3/indexer/{movie_id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    let left = send(&app, "GET", "/api/v5/indexer", None).await;
    assert_eq!(left.body.as_array().unwrap().len(), 1);
    let none = send(&app, "GET", "/api/v3/indexer", None).await;
    spec.check("get", "/api/v3/indexer", none.status, &none.body);
    assert_eq!(none.body, json!([]));
}

/// A copy saved disabled still brings its shared fields to its linked
/// copies (D129): while one of those is enabled, the settings are
/// validated, so a partial `fields` body can't write defaults (no URL, no
/// API key) into it unchecked. A valid save that turns both off isn't
/// tested, as a disabled copy's isn't.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_disabled_indexer_copy_is_validated_for_its_enabled_link(pool: PgPool) {
    let app = app(pool.clone(), None);
    let movies = send(
        &app,
        "POST",
        "/api/v3/indexer",
        Some(torznab("Tracker", json!([2000]))),
    )
    .await;
    assert_eq!(movies.status, StatusCode::CREATED, "{}", movies.body);
    let movie_id = movies.body["id"].as_i64().unwrap();
    let show = send(
        &app,
        "POST",
        "/api/v5/indexer",
        Some(torznab("Tracker", json!([5030]))),
    )
    .await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = i32::try_from(show.body["id"].as_i64().unwrap()).unwrap();
    // The shows' copy is on, the movies' off (as separate adds leave them).
    sqlx::query("UPDATE indexers SET enable_rss = true WHERE id = $1")
        .bind(show_id)
        .execute(&pool)
        .await
        .unwrap();
    let stored = |id: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (Option<String>, Option<String>, bool)>(
                "SELECT settings->>'baseUrl', settings->>'apiKey', enable_rss
                 FROM indexers WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    let mut partial = movies.body.clone();
    partial["fields"] = json!([{"name": "categories", "value": [2000]}]);
    let refused = send(
        &app,
        "PUT",
        &format!("/api/v3/indexer/{movie_id}"),
        Some(partial),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(
        refused.body[0]["propertyName"], "BaseUrl",
        "{}",
        refused.body
    );
    assert_eq!(
        stored(show_id).await,
        (
            Some("http://127.0.0.1:1/7/".to_owned()),
            Some("abc123".to_owned()),
            true
        ),
        "the shows' copy keeps its settings"
    );

    // A whole, valid body saves without a test (the port is closed) and
    // turns the linked copy off with it, the switches being shared.
    let mut whole = movies.body.clone();
    whole["priority"] = json!(30);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/indexer/{movie_id}"),
        Some(whole),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let show = send(&app, "GET", &format!("/api/v5/indexer/{show_id}"), None).await;
    assert_eq!(show.body["priority"], 30, "{}", show.body);
    assert_eq!(
        stored(show_id).await,
        (
            Some("http://127.0.0.1:1/7/".to_owned()),
            Some("abc123".to_owned()),
            false
        ),
        "the shows' copy is off, its settings kept"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn download_clients_are_each_librarys_copy_linked(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool, None);

    // Radarr's names, defaults and help texts.
    let schema = send(&app, "GET", "/api/v3/downloadclient/schema", None).await;
    spec.check(
        "get",
        "/api/v3/downloadclient/schema",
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
        "https://wiki.servarr.com/radarr/supported#qbittorrent"
    );
    assert_eq!(field(&qbittorrent, "movieCategory"), "radarr");
    assert_eq!(field(&template("Sabnzbd"), "movieCategory"), "movies");
    assert_eq!(field(&template("Nzbget"), "movieCategory"), "Movies");
    let names: Vec<&str> = qbittorrent["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"recentMoviePriority"),
        "qBittorrent's movie template has the recent movie priority: {:?}",
        names
    );
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("tv") || *name == "addSeriesTags"),
        "qBittorrent's movie template has none of Sonarr's TV fields: {:?}",
        names
    );
    let older = qbittorrent["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == "olderMoviePriority")
        .unwrap()
        .clone();
    assert_eq!(
        older["helpText"],
        "Priority to use when grabbing movies that aired over 21 days ago"
    );

    // A movie client is the movies' only; the same client added to the
    // shows links to it.
    let movies = send(
        &app,
        "POST",
        "/api/v3/downloadclient",
        Some(transmission("Box", ("movieCategory", "films"))),
    )
    .await;
    assert_eq!(movies.status, StatusCode::CREATED, "{}", movies.body);
    spec.check(
        "post",
        "/api/v3/downloadclient",
        movies.status,
        &movies.body,
    );
    let movie_id = movies.body["id"].as_i64().unwrap();
    assert_eq!(field(&movies.body, "movieCategory"), "films");
    assert_eq!(
        send(&app, "GET", "/api/v5/downloadclient", None).await.body,
        json!([])
    );
    let wrong = send(
        &app,
        "GET",
        &format!("/api/v5/downloadclient/{movie_id}"),
        None,
    )
    .await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
    let show = send(
        &app,
        "POST",
        "/api/v5/downloadclient",
        Some(transmission("Box", ("tvCategory", "shows"))),
    )
    .await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();

    // Shared fields reach the other copy; the category stays its own.
    let mut edited = show.body.clone();
    edited["priority"] = json!(5);
    for field in edited["fields"].as_array_mut().unwrap() {
        if field["name"] == "host" {
            field["value"] = json!("127.0.0.2");
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/downloadclient/{show_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let movie = send(
        &app,
        "GET",
        &format!("/api/v3/downloadclient/{movie_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/downloadclient/{id}",
        movie.status,
        &movie.body,
    );
    assert_eq!(movie.body["priority"], 5);
    assert_eq!(field(&movie.body, "host"), "127.0.0.2");
    assert_eq!(field(&movie.body, "movieCategory"), "films");

    // An indexer's client is one of its own library's.
    let mut indexer = torznab("Tracker", json!([2000]));
    indexer["downloadClientId"] = json!(show_id);
    let refused = send(&app, "POST", "/api/v3/indexer", Some(indexer.clone())).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.body[0]["errorMessage"],
        "Download Client does not exist"
    );
    indexer["downloadClientId"] = json!(movie_id);
    let added = send(&app, "POST", "/api/v3/indexer", Some(indexer)).await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let indexer_id = added.body["id"].as_i64().unwrap();
    let pinned = added.body.clone();

    // Radarr's validator under Radarr's names.
    let mut bad = transmission("Other", ("movieCategory", "no spaces"));
    bad["enable"] = json!(true);
    let refused = send(&app, "POST", "/api/v3/downloadclient", Some(bad)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(refused.body[0]["propertyName"], "MovieCategory");

    // While the indexer names the movies' copy, it can't go (D234, I7);
    // once the indexer names none, deleting it leaves the shows' copy.
    let refused = send(
        &app,
        "DELETE",
        &format!("/api/v3/downloadclient/{movie_id}"),
        None,
    )
    .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    let mut unpinned = pinned;
    unpinned["downloadClientId"] = json!(0);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/indexer/{indexer_id}"),
        Some(unpinned),
    )
    .await;
    assert!(saved.status.is_success(), "{}", saved.body);
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/downloadclient/{movie_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    assert_eq!(
        send(&app, "GET", "/api/v5/downloadclient", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let indexer = send(&app, "GET", &format!("/api/v3/indexer/{indexer_id}"), None).await;
    assert_eq!(indexer.body["downloadClientId"], 0);
    let none = send(&app, "GET", "/api/v3/downloadclient", None).await;
    spec.check("get", "/api/v3/downloadclient", none.status, &none.body);
    assert_eq!(none.body, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn connections_are_each_librarys_copy_linked(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool, None);

    // Radarr's events and fields.
    let schema = send(&app, "GET", "/api/v3/notification/schema", None).await;
    spec.check(
        "get",
        "/api/v3/notification/schema",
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
    assert_eq!(emby["supportsOnMovieDelete"], true);
    assert_eq!(emby["supportsOnMovieAdded"], false);
    assert_eq!(emby.get("onSeriesAdd"), None);
    assert_eq!(emby.get("onImportComplete"), None);
    let telegram = template("Telegram");
    assert_eq!(telegram["supportsOnRename"], false);
    assert!(
        telegram["fields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|field| field["name"] != "linkPreview"),
        "Radarr's Telegram template has no link preview field: {}",
        telegram
    );
    let discord_template = template("Discord");
    assert_eq!(
        discord_template["infoLink"],
        "https://wiki.servarr.com/radarr/supported#discord"
    );
    assert_eq!(
        field(&discord_template, "grabFields"),
        json!((0..14).collect::<Vec<i32>>())
    );

    // A movie connection, and the same one added to the shows, linked.
    // An event turned on makes it enabled: Radarr's `forceSave` skips the
    // test on `PUT` only.
    let movies = send(
        &app,
        "POST",
        "/api/v3/notification",
        Some(discord("Chat", json!([13]))),
    )
    .await;
    assert_eq!(movies.status, StatusCode::CREATED, "{}", movies.body);
    spec.check("post", "/api/v3/notification", movies.status, &movies.body);
    let movie_id = movies.body["id"].as_i64().unwrap();
    assert_eq!(
        movies.location.as_deref(),
        Some(format!("/api/v3/notification/{movie_id}").as_str())
    );
    let mut enabled = movies.body.clone();
    enabled["onMovieAdded"] = json!(true);
    let refused = send(
        &app,
        "PUT",
        &format!("/api/v3/notification/{movie_id}"),
        Some(enabled.clone()),
    )
    .await;
    assert_eq!(
        refused.status,
        StatusCode::BAD_REQUEST,
        "tested: nothing listens on port 1"
    );
    let forced = send(
        &app,
        "PUT",
        &format!("/api/v3/notification/{movie_id}?forceSave=true"),
        Some(enabled),
    )
    .await;
    assert_eq!(forced.status, StatusCode::ACCEPTED, "{}", forced.body);
    assert_eq!(forced.body["onMovieAdded"], true);
    assert_eq!(
        send(&app, "GET", "/api/v5/connection", None).await.body,
        json!([])
    );
    let show = send(
        &app,
        "POST",
        "/api/v5/connection",
        Some(discord("Chat", json!([0]))),
    )
    .await;
    assert_eq!(show.status, StatusCode::CREATED, "{}", show.body);
    let show_id = show.body["id"].as_i64().unwrap();
    let wrong = send(
        &app,
        "GET",
        &format!("/api/v3/notification/{show_id}"),
        None,
    )
    .await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);

    // The name and shared settings reach the other copy; the field lists
    // and events stay each copy's.
    let mut edited = show.body.clone();
    edited["name"] = json!("Chat 2");
    for field in edited["fields"].as_array_mut().unwrap() {
        if field["name"] == "username" {
            field["value"] = json!("robot");
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/connection/{show_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let movie = send(
        &app,
        "GET",
        &format!("/api/v3/notification/{movie_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/notification/{id}",
        movie.status,
        &movie.body,
    );
    assert_eq!(movie.body["name"], "Chat 2");
    assert_eq!(field(&movie.body, "username"), "robot");
    assert_eq!(field(&movie.body, "grabFields"), json!([13]));
    assert_eq!(movie.body["onMovieAdded"], true);

    // Deleting the movies' copy leaves the shows'.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/notification/{movie_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    assert_eq!(
        send(&app, "GET", "/api/v5/connection", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let none = send(&app, "GET", "/api/v3/notification", None).await;
    spec.check("get", "/api/v3/notification", none.status, &none.body);
    assert_eq!(none.body, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_connections_hear_radarrs_messages(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    fake.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&fake)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);

    // Saving tests it with Radarr's test payload.
    let receiver = FakeReceiver::start().await;
    let created = send(
        &app,
        "POST",
        "/api/v3/notification",
        Some(json!({
            "name": "Hook",
            "implementation": "Webhook",
            "configContract": "WebhookSettings",
            "onMovieAdded": true,
            "onMovieDelete": true,
            "onHealthIssue": true,
            "tags": [],
            "fields": [
                {"name": "url", "value": receiver.url("/hook")},
                {"name": "method", "value": 1}
            ]
        })),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let test = &receiver.received()[0].body;
    assert_eq!(test["eventType"], "Test");
    assert_eq!(test["movie"]["title"], "Test Title");
    assert!(test.get("series").is_none(), "{test}");

    // Adding and deleting a movie: Radarr's payloads, to the movies' copy.
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let id = added.body["id"].as_i64().unwrap();
    let deleted = send(&app, "DELETE", &format!("/api/v3/movie/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(
        denkeeper_server::notifications::delivery::deliver_due(&pool)
            .await
            .unwrap(),
        2
    );
    let received = receiver.received();
    let mut bodies: Vec<&Value> = received[1..]
        .iter()
        .map(|received| &received.body)
        .collect();
    bodies.sort_by_key(|body| body["eventType"].as_str().unwrap_or_default().to_owned());
    assert_eq!(bodies[0]["eventType"], "MovieAdded", "{}", bodies[0]);
    assert_eq!(bodies[0]["addMethod"], "manual");
    assert_eq!(bodies[0]["movie"]["tmdbId"], MOVIE);
    assert_eq!(bodies[0]["movie"]["title"], "Possible Heist");
    assert_eq!(bodies[1]["eventType"], "MovieDelete", "{}", bodies[1]);
    assert_eq!(bodies[1]["deletedFiles"], false);
    let shows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notification_deliveries d
         JOIN connections c ON c.id = d.connection_id WHERE c.library = 'series'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(shows, 0, "the shows' copy hears nothing of movies");
}

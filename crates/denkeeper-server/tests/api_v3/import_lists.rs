//! Movie import lists, TMDB lists, list sync and exclusions.

use axum::Router;
use axum::http::StatusCode;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app, app_with_folders, command, movie_details};

/// Radarr's import lists are the movies' own (D160).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_import_lists_are_radarrs(pool: PgPool) {
    let app = app(pool.clone(), None);
    let spec: &Spec = &SPEC;
    let schema = send(&app, "GET", "/api/v3/importlist/schema", None).await;
    spec.check(
        "get",
        "/api/v3/importlist/schema",
        schema.status,
        &schema.body,
    );
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["implementationName"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Custom Lists",
            "Plex Watchlist RSS",
            "Radarr",
            "RSS List",
            "StevenLu Custom",
            "TMDb Company",
            "TMDb Keyword",
            "TMDb List",
            "TMDb Person",
            "TMDb Popular"
        ]
    );
    let radarr = &schema.body[2];
    assert_eq!(
        (
            &radarr["enabled"],
            &radarr["enableAuto"],
            &radarr["listType"],
            &radarr["listOrder"],
            &radarr["minRefreshInterval"],
            &radarr["infoLink"],
        ),
        (
            &json!(false),
            &json!(true),
            &json!("program"),
            &json!(0),
            &json!("00:15:00"),
            &json!("https://wiki.servarr.com/radarr/supported#radarrimport"),
        )
    );
    let stevenlu = &schema.body[4];
    assert_eq!(stevenlu["enabled"], true, "its default URL is valid");
    assert_eq!(stevenlu["listOrder"], 6);
    assert_eq!(stevenlu["minRefreshInterval"], "24:00:00");
    assert_eq!(
        stevenlu["fields"][0]["value"],
        "https://popular-movies-data.stevenlu.com/movies.json"
    );
    let presets: Vec<&str> = schema.body[3]["presets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|preset| preset["name"].as_str().unwrap())
        .collect();
    assert_eq!(presets, ["IMDb List", "IMDb Watchlist"]);

    // A list of its own, read through HTTP from a local server.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let router = Router::new().route(
            "/list",
            axum::routing::get(|| async { axum::Json(json!([{"id": 603}])) }),
        );
        axum::serve(listener, router).await.unwrap();
    });
    let list_url = format!("http://127.0.0.1:{port}/list");
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let profiles = send(&app, "GET", "/api/v3/qualityprofile", None).await;
    let profile = profiles.body[0]["id"].as_i64().unwrap();
    let tag = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "lists"}))).await;
    let tag_id = tag.body["id"].as_i64().unwrap();

    let body = |root: &str, profile: i64, url: &str| {
        json!({
            "name": "Mine", "implementation": "RadarrListImport",
            "configContract": "RadarrListSettings", "enabled": true, "enableAuto": true,
            "monitor": "movieAndCollection", "rootFolderPath": root,
            "qualityProfileId": profile, "searchOnAdd": true,
            "minimumAvailability": "released", "tags": [tag_id],
            "fields": [{"name": "url", "value": url}]
        })
    };
    let refused = send(
        &app,
        "POST",
        "/api/v3/importlist",
        Some(body("/nowhere", 0, &list_url)),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let properties: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(properties, ["RootFolderPath", "QualityProfileId"]);

    let created = send(
        &app,
        "POST",
        "/api/v3/importlist",
        Some(body(&movies_path, profile, &list_url)),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v3/importlist", created.status, &created.body);
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/importlist/{id}").as_str())
    );
    assert_eq!(created.body["monitor"], "movieAndCollection");
    assert_eq!(created.body["minimumAvailability"], "released");
    assert_eq!(created.body["listType"], "advanced");
    assert_eq!(created.body["minRefreshInterval"], "12:00:00");
    assert_eq!(created.body["tags"], json!([tag_id]));

    let tested = send(
        &app,
        "POST",
        "/api/v3/importlist/test",
        Some(body(
            &movies_path,
            profile,
            &format!("http://127.0.0.1:{port}/gone"),
        )),
    )
    .await;
    assert_eq!(tested.status, StatusCode::BAD_REQUEST, "{}", tested.body);
    assert!(
        tested.body[0]["errorMessage"]
            .as_str()
            .unwrap()
            .contains("unexpected StatusCode [404]"),
        "{}",
        tested.body
    );
    let all = send(&app, "POST", "/api/v3/importlist/testall", None).await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.body);
    assert_eq!(
        all.body,
        json!([{"id": id, "isValid": true, "validationFailures": []}])
    );

    let bulk = send(
        &app,
        "PUT",
        "/api/v3/importlist/bulk",
        Some(json!({"ids": [id], "enabled": false, "minimumAvailability": "inCinemas"})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    let shown = send(&app, "GET", &format!("/api/v3/importlist/{id}"), None).await;
    spec.check("get", "/api/v3/importlist/{id}", shown.status, &shown.body);
    assert_eq!(
        (&shown.body["enabled"], &shown.body["minimumAvailability"]),
        (&json!(false), &json!("inCinemas"))
    );
    let details = send(&app, "GET", &format!("/api/v3/tag/detail/{tag_id}"), None).await;
    assert_eq!(details.body["importListIds"], json!([id]));
    let shows = send(&app, "GET", "/api/v5/importlist", None).await;
    assert_eq!(shows.body, json!([]), "the shows' lists are apart");

    let config = send(&app, "GET", "/api/v3/config/importlist", None).await;
    spec.check(
        "get",
        "/api/v3/config/importlist",
        config.status,
        &config.body,
    );
    assert_eq!(config.body, json!({"id": 1, "listSyncLevel": "disabled"}));
    let saved = send(
        &app,
        "PUT",
        "/api/v3/config/importlist/1",
        Some(json!({"id": 1, "listSyncLevel": "removeAndKeep"})),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/importlist/{id}",
        saved.status,
        &saved.body,
    );
    let by_id = send(&app, "GET", "/api/v3/config/importlist/1", None).await;
    assert_eq!(by_id.body["listSyncLevel"], "removeAndKeep");
    let wrong = send(
        &app,
        "PUT",
        "/api/v3/config/importlist/1",
        Some(json!({"listSyncLevel": "everything"})),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);

    let deleted = send(&app, "DELETE", &format!("/api/v3/importlist/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    let listed = send(&app, "GET", "/api/v3/importlist", None).await;
    spec.check("get", "/api/v3/importlist", listed.status, &listed.body);
    assert_eq!(listed.body, json!([]));
}

/// Radarr's TMDb lists (D165): validated as Radarr's, tested and synced
/// through the server's TMDB client, every page read.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn tmdb_lists_are_read_through_tmdb(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(
        "/discover/movie",
        json!({"page": 1, "total_pages": 2, "results": [
            {"id": 920_040, "title": "Company Heist", "release_date": "2023-01-01"},
            {"id": 920_041, "title": "Undated Heist", "release_date": ""}
        ]}),
    );
    let mut details = movie_details();
    details["id"] = json!(920_040);
    details["imdb_id"] = json!("tt9200040");
    details["title"] = json!("Company Heist");
    details["original_title"] = json!("Company Heist");
    details["release_date"] = json!("2023-01-01");
    details["belongs_to_collection"] = Value::Null;
    details["release_dates"] = json!({"results": []});
    tmdb.serve("/movie/920040", details);
    let client = tmdb_client(&tmdb);
    let app = app_with_folders(pool.clone(), Some(client.clone()), &server_folders);
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    let spec: &Spec = &SPEC;
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let profiles = send(&app, "GET", "/api/v3/qualityprofile", None).await;
    let profile = profiles.body[0]["id"].as_i64().unwrap();

    let schema = send(&app, "GET", "/api/v3/importlist/schema", None).await;
    let popular = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|template| template["implementation"] == "TMDbPopularImport")
        .unwrap();
    assert_eq!(popular["listType"], "tmdb");
    assert_eq!(popular["minRefreshInterval"], "12:00:00");
    let names: Vec<&str> = popular["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["name"].as_str().unwrap())
        .collect();
    assert_eq!(names[0], "tMDbListType");
    assert_eq!(names[1], "filterCriteria.minVoteAverage");
    let language = &popular["fields"][8];
    assert_eq!(language["selectOptions"][2]["name"], "en");
    assert_eq!(language["selectOptions"][2]["hint"], "English");

    let list = |implementation: &str, contract: &str, fields: Value| {
        json!({
            "name": format!("{implementation} list"), "implementation": implementation,
            "configContract": contract, "enabled": true, "enableAuto": true,
            "monitor": "movieOnly", "rootFolderPath": movies_path,
            "qualityProfileId": profile, "searchOnAdd": false,
            "minimumAvailability": "released", "fields": fields
        })
    };
    let refused = send(
        &app,
        "POST",
        "/api/v3/importlist",
        Some(list(
            "TMDbCompanyImport",
            "TMDbCompanySettings",
            json!([{"name": "companyId", "value": "0"}]),
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.body[0]["propertyName"], "CompanyId");
    assert_eq!(
        refused.body[0]["errorMessage"],
        "'Company Id' is not in the correct format."
    );
    let person = send(
        &app,
        "POST",
        "/api/v3/importlist/test",
        Some(list(
            "TMDbPersonImport",
            "TMDbPersonSettings",
            json!([{"name": "personId", "value": "287"}, {"name": "personCast", "value": true}]),
        )),
    )
    .await;
    assert_eq!(person.status, StatusCode::BAD_REQUEST, "{}", person.body);
    assert!(
        person.body[0]["errorMessage"]
            .as_str()
            .unwrap()
            .starts_with("Unable to connect to import list:"),
        "TMDB has no such person: {}",
        person.body
    );
    let company = list(
        "TMDbCompanyImport",
        "TMDbCompanySettings",
        json!([{"name": "companyId", "value": "3"}]),
    );
    let tested = send(
        &app,
        "POST",
        "/api/v3/importlist/test",
        Some(company.clone()),
    )
    .await;
    assert_eq!(tested.status, StatusCode::NO_CONTENT, "{}", tested.body);
    let created = send(&app, "POST", "/api/v3/importlist", Some(company)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/importlist",
        StatusCode::CREATED,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();

    let before = tmdb.seen().len();
    let synced = registry
        .get("ImportListSync")
        .unwrap()
        .start(command("ImportListSync", json!({"movieDefinitionId": id})))
        .await
        .unwrap();
    assert_eq!(
        synced.as_deref(),
        Some("Import List Sync Completed. Items found: 1, Movies added: 1")
    );
    let pages: Vec<String> = tmdb.seen()[before..]
        .iter()
        .filter(|seen| seen.path == "/discover/movie")
        .map(|seen| seen.query.clone())
        .collect();
    assert_eq!(pages.len(), 2, "both pages: {pages:?}");
    assert!(
        pages.iter().all(|query| query.contains("with_companies=3")),
        "every page asks TMDB for the company's movies: {:?}",
        pages
    );
    assert!(pages[1].contains("page=2"), "{pages:?}");
    let library = send(&app, "GET", "/api/v3/movie", None).await;
    assert_eq!(library.body[0]["tmdbId"], 920_040);
    assert_eq!(library.body[0]["addOptions"]["addMethod"], "list");
}

/// The movie lists' sync: matched by TMDB, IMDb id, added with the
/// list's options unless in the library or excluded, and the library
/// cleaned by the sync level (D161).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_lists_sync_add_and_clean(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let other = |id: i64, imdb: &str, title: &str| {
        let mut details = movie_details();
        details["id"] = json!(id);
        details["imdb_id"] = json!(imdb);
        details["title"] = json!(title);
        details["original_title"] = json!(title);
        details["release_date"] = json!("2022-07-01");
        details["belongs_to_collection"] = Value::Null;
        details["release_dates"] = json!({"results": []});
        details
    };
    tmdb.serve(
        &format!("/movie/{}", MOVIE + 1),
        other(MOVIE + 1, "tt9100011", "Probable Heist"),
    );
    tmdb.serve("/movie/920020", other(920_020, "tt9200020", "Second Heist"));
    tmdb.serve(
        "/movie/920021",
        other(920_021, "tt9200021", "Excluded Heist"),
    );
    tmdb.serve(
        "/find/tt9200020",
        json!({"movie_results": [{"id": 920_020, "title": "Second Heist"}]}),
    );
    let client = tmdb_client(&tmdb);
    let app = app_with_folders(pool.clone(), Some(client.clone()), &server_folders);
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let router = Router::new()
            .route(
                "/custom",
                axum::routing::get(|| async {
                    axum::Json(json!([{"id": 920_021}, {"id": MOVIE}]))
                }),
            )
            .route(
                "/stevenlu",
                axum::routing::get(|| async {
                    axum::Json(json!([
                        {"title": "Second Heist", "imdb_id": "tt9200020"},
                        {"title": "Nobody Knows", "imdb_id": "tt0000001"}
                    ]))
                }),
            );
        axum::serve(listener, router).await.unwrap();
    });
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let profiles = send(&app, "GET", "/api/v3/qualityprofile", None).await;
    let profile = profiles.body[0]["id"].as_i64().unwrap();
    for tmdb_id in [MOVIE, MOVIE + 1] {
        let added = send(
            &app,
            "POST",
            "/api/v3/movie",
            Some(json!({"tmdbId": tmdb_id, "qualityProfileId": profile,
                        "rootFolderPath": movies_path, "monitored": true})),
        )
        .await;
        assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    }
    send(
        &app,
        "POST",
        "/api/v3/exclusions",
        Some(json!({"tmdbId": 920_021, "movieTitle": "Excluded Heist"})),
    )
    .await;
    let list = |name: &str, implementation: &str, contract: &str, key: &str, path: &str| {
        json!({
            "name": name, "implementation": implementation, "configContract": contract,
            "enabled": true, "enableAuto": true, "monitor": "none",
            "rootFolderPath": movies_path, "qualityProfileId": profile,
            "searchOnAdd": true, "minimumAvailability": "released",
            "fields": [{"name": key, "value": format!("http://127.0.0.1:{port}{path}")}]
        })
    };
    let mut ids = Vec::new();
    for body in [
        list(
            "Custom",
            "RadarrListImport",
            "RadarrListSettings",
            "url",
            "/custom",
        ),
        list(
            "Popular",
            "StevenLuImport",
            "StevenLuSettings",
            "link",
            "/stevenlu",
        ),
    ] {
        let created = send(&app, "POST", "/api/v3/importlist", Some(body)).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
        ids.push(created.body["id"].as_i64().unwrap());
    }
    let queued: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'ImportListSync' ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        queued,
        ids.iter()
            .map(|id| json!({"movieDefinitionId": id}))
            .collect::<Vec<_>>(),
        "a saved list syncs"
    );
    send(
        &app,
        "PUT",
        "/api/v3/config/importlist/1",
        Some(json!({"listSyncLevel": "keepAndUnmonitor"})),
    )
    .await;

    let sync = |body: Value| {
        registry
            .get("ImportListSync")
            .unwrap()
            .start(command("ImportListSync", body))
    };
    assert_eq!(
        sync(json!({})).await.unwrap().as_deref(),
        Some("Import List Sync Completed. Items found: 3, Movies added: 1")
    );
    let library = send(&app, "GET", "/api/v3/movie", None).await;
    let shown: Vec<(i64, bool)> = library
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|movie| {
            (
                movie["tmdbId"].as_i64().unwrap(),
                movie["monitored"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [(MOVIE, true), (MOVIE + 1, false), (920_020, false)],
        "the list's movie kept, the other unmonitored, the new one unmonitored by `none`"
    );
    let new = library
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|movie| movie["tmdbId"] == 920_020)
        .unwrap();
    assert_eq!(new["minimumAvailability"], "released");
    assert_eq!(new["path"], format!("{movies_path}/Second Heist (2022)"));
    assert_eq!(new["addOptions"]["addMethod"], "list");
    assert_eq!(new["addOptions"]["searchForMovie"], false);

    // Not due again for hours; one list named syncs now, without a clean.
    assert_eq!(
        sync(json!({})).await.unwrap().as_deref(),
        Some("Import List Sync Completed. Items found: 0, Movies added: 0")
    );
    let finds = || {
        tmdb.seen()
            .iter()
            .filter(|seen| seen.path.starts_with("/find/"))
            .count()
    };
    let before = finds();
    assert_eq!(
        sync(json!({"movieDefinitionId": ids[1]}))
            .await
            .unwrap()
            .as_deref(),
        Some("Import List Sync Completed. Items found: 1, Movies added: 0")
    );
    assert_eq!(finds(), before, "matches and misses are kept");

    // Discover: TMDB's trending first, then the lists' movies, once each
    // (D162).
    tmdb.serve(
        "/trending/movie/week",
        json!({"results": [
            {"id": 920_030, "title": "Trendy Heist", "release_date": "2024-01-01"},
            {"id": 920_020, "title": "Second Heist", "release_date": "2022-07-01"}
        ]}),
    );
    let spec: &Spec = &SPEC;
    let discover = send(
        &app,
        "GET",
        "/api/v3/importlist/movie?includeTrending=true&includeRecommendations=true",
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/importlist/movie",
        discover.status,
        &discover.body,
    );
    let shown: Vec<(i64, bool, bool, bool, Value)> = discover
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|movie| {
            (
                movie["tmdbId"].as_i64().unwrap(),
                movie["isTrending"].as_bool().unwrap(),
                movie["isExisting"].as_bool().unwrap(),
                movie["isExcluded"].as_bool().unwrap(),
                movie["lists"].clone(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            (920_030, true, false, false, json!([])),
            (920_020, true, true, false, json!([ids[1]])),
            (920_021, false, false, true, json!([ids[0]])),
            (MOVIE, false, true, false, json!([ids[0]])),
        ]
    );
    let excluded = &discover.body[2];
    assert_eq!(excluded["title"], "Excluded Heist", "TMDB's details kept");
    assert_eq!(excluded["folder"], "Excluded Heist (2022)");
    let plain = send(&app, "GET", "/api/v3/importlist/movie", None).await;
    assert_eq!(plain.body.as_array().unwrap().len(), 3, "the lists' only");

    tmdb.serve("/movie/920030", other(920_030, "tt9200030", "Trendy Heist"));
    let added = send(
        &app,
        "POST",
        "/api/v3/importlist/movie",
        Some(json!([
            {"tmdbId": 920_030, "qualityProfileId": profile, "rootFolderPath": movies_path,
             "monitored": true, "minimumAvailability": "released",
             "addOptions": {"searchForMovie": false}},
            {"tmdbId": MOVIE, "qualityProfileId": profile, "rootFolderPath": movies_path}
        ])),
    )
    .await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    spec.check(
        "post",
        "/api/v3/importlist/movie",
        added.status,
        &added.body,
    );
    let titles: Vec<&str> = added
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|movie| movie["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        ["Trendy Heist"],
        "the one in the library is skipped"
    );
}

/// A list item given only by its title, whose TMDB lookup fails, isn't
/// taken for off the list: the list's sync counts as failed and the
/// clean library removes nothing. Radarr drops the item and removes the
/// movie.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failed_title_lookup_cleans_nothing(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let client = tmdb_client(&tmdb);
    let app = app_with_folders(pool.clone(), Some(client.clone()), &server_folders);
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let router = Router::new().route(
            "/titles",
            axum::routing::get(|| async { axum::Json(json!([{"title": "Possible Heist"}])) }),
        );
        axum::serve(listener, router).await.unwrap();
    });
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let profiles = send(&app, "GET", "/api/v3/qualityprofile", None).await;
    let profile = profiles.body[0]["id"].as_i64().unwrap();
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(json!({"tmdbId": MOVIE, "qualityProfileId": profile,
                    "rootFolderPath": movies_path, "monitored": true})),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let created = send(
        &app,
        "POST",
        "/api/v3/importlist",
        Some(json!({
            "name": "Titles", "implementation": "StevenLuImport",
            "configContract": "StevenLuSettings",
            "enabled": true, "enableAuto": true, "monitor": "none",
            "rootFolderPath": movies_path, "qualityProfileId": profile,
            "searchOnAdd": false, "minimumAvailability": "released",
            "fields": [{"name": "link", "value": format!("http://127.0.0.1:{port}/titles")}]
        })),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    send(
        &app,
        "PUT",
        "/api/v3/config/importlist/1",
        Some(json!({"listSyncLevel": "removeAndKeep"})),
    )
    .await;

    // TMDB's search fails, every retry included.
    tmdb.fail_next(&[StatusCode::SERVICE_UNAVAILABLE; 4]);
    registry
        .get("ImportListSync")
        .unwrap()
        .start(command("ImportListSync", json!({})))
        .await
        .unwrap();
    assert!(
        tmdb.seen().iter().any(|seen| seen.path == "/search/movie"),
        "the title was looked up: {:?}",
        tmdb.seen()
    );
    let library = send(&app, "GET", "/api/v3/movie", None).await;
    let kept: Vec<i64> = library
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|movie| movie["tmdbId"].as_i64().unwrap())
        .collect();
    assert_eq!(kept, [MOVIE], "the list's movie stays in the library");
}

/// Radarr's import list exclusions: added, listed, paged, edited and
/// deleted, one at a time and in bulk (D159).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_exclusions_are_radarrs(pool: PgPool) {
    let app = app(pool.clone(), None);
    let spec: &Spec = &SPEC;
    let created = send(
        &app,
        "POST",
        "/api/v3/exclusions",
        Some(json!({"tmdbId": 603, "movieTitle": "The Matrix", "movieYear": 1999})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v3/exclusions", created.status, &created.body);
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/exclusions/{id}").as_str())
    );
    assert_eq!(
        created.body,
        json!({"id": id, "tmdbId": 603, "movieTitle": "The Matrix", "movieYear": 1999})
    );
    let again = send(
        &app,
        "POST",
        "/api/v3/exclusions",
        Some(json!({"tmdbId": 603, "movieTitle": "The Matrix"})),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        again.body[0]["errorMessage"],
        "This exclusion has already been added."
    );
    let bad = send(
        &app,
        "POST",
        "/api/v3/exclusions",
        Some(json!({"tmdbId": 0, "movieTitle": " ", "movieYear": -1})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad.body.as_array().unwrap().len(), 3, "{}", bad.body);

    let one = send(&app, "GET", &format!("/api/v3/exclusions/{id}"), None).await;
    spec.check("get", "/api/v3/exclusions/{id}", one.status, &one.body);
    assert_eq!(one.body, created.body);
    let missing = send(&app, "GET", "/api/v3/exclusions/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v3/exclusions/{id}"),
        Some(json!({"id": id, "tmdbId": 603, "movieTitle": "Matrix", "movieYear": 1999})),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v3/exclusions/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(edited.body["movieTitle"], "Matrix");
    let gone = send(
        &app,
        "PUT",
        "/api/v3/exclusions/999999",
        Some(json!({"tmdbId": 1, "movieTitle": "X"})),
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    // Bulk: the excluded one is left as it is, every one comes back.
    let bulk = send(
        &app,
        "POST",
        "/api/v3/exclusions/bulk",
        Some(json!([
            {"tmdbId": 604, "movieTitle": "The Matrix Reloaded", "movieYear": 2003},
            {"tmdbId": 603, "movieTitle": "Ignored", "movieYear": 1999},
            {"tmdbId": 605, "movieTitle": "The Matrix Revolutions", "movieYear": 2003}
        ])),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("post", "/api/v3/exclusions/bulk", bulk.status, &bulk.body);
    let titles: Vec<&str> = bulk
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["movieTitle"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        ["The Matrix Reloaded", "Matrix", "The Matrix Revolutions"]
    );
    let all = send(&app, "GET", "/api/v3/exclusions", None).await;
    spec.check("get", "/api/v3/exclusions", all.status, &all.body);
    assert_eq!(all.body.as_array().unwrap().len(), 3);

    // Paged: newest first, or by a sort key.
    let page = send(&app, "GET", "/api/v3/exclusions/paged?pageSize=2", None).await;
    spec.check("get", "/api/v3/exclusions/paged", page.status, &page.body);
    assert_eq!(page.body["totalRecords"], 3);
    assert_eq!(page.body["sortKey"], "id");
    assert_eq!(page.body["records"][0]["tmdbId"], 605);
    let by_title = send(
        &app,
        "GET",
        "/api/v3/exclusions/paged?sortKey=movieTitle&sortDirection=ascending&page=1&pageSize=5",
        None,
    )
    .await;
    assert_eq!(by_title.body["records"][0]["movieTitle"], "Matrix");
    assert_eq!(by_title.body["sortDirection"], "ascending");

    // Deletes: one (unknown ids too), then in bulk.
    let deleted = send(&app, "DELETE", &format!("/api/v3/exclusions/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    let unknown = send(&app, "DELETE", "/api/v3/exclusions/999999", None).await;
    assert_eq!(unknown.status, StatusCode::OK);
    let ids: Vec<i64> = bulk
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_i64().unwrap())
        .collect();
    let cleared = send(
        &app,
        "DELETE",
        "/api/v3/exclusions/bulk",
        Some(json!({"ids": ids})),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    assert_eq!(cleared.body, json!({}));
    assert_eq!(
        send(&app, "GET", "/api/v3/exclusions", None).await.body,
        json!([])
    );
}

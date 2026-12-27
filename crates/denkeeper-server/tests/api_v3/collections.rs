//! Movie collections: kept, refreshed, edited, and adding their missing
//! movies (D157).

use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app_with_folders, command, movie_details};

/// Collections kept as movies refresh, read, edited one at a time and in
/// bulk, refreshed from TMDB, and removed with TMDB or their last movie
/// (D157).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_collections_are_kept_refreshed_and_edited(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let collection = json!({
        "id": 920_001, "name": "Possible Heist Collection", "overview": "Every job.",
        "poster_path": "/c.jpg",
        "parts": [
            {"id": MOVIE, "title": "Possible Heist", "release_date": "2021-03-05"},
            {"id": 920_010, "title": "Possible Heist 2", "release_date": "2023-06-01",
             "vote_average": 6.1, "vote_count": 40},
            {"id": 920_011, "title": "Possible Heist 3", "release_date": ""}
        ]
    });
    tmdb.serve("/collection/920001", collection.clone());
    let client = tmdb_client(&tmdb);
    let app = app_with_folders(pool.clone(), Some(client.clone()), &server_folders);
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    let refresh_movie = |id: i64| {
        registry
            .get("RefreshMovie")
            .unwrap()
            .start(command("RefreshMovie", json!({"movieIds": [id]})))
    };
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
    let tag = send(
        &app,
        "POST",
        "/api/v3/tag",
        Some(json!({"label": "heists"})),
    )
    .await;
    let tag_id = tag.body["id"].as_i64().unwrap();
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "minimumAvailability": "inCinemas", "tags": [tag_id],
                    "addOptions": {"monitor": "movieAndCollection", "searchForMovie": true}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    assert_eq!(
        send(&app, "GET", "/api/v3/collection", None).await.body,
        json!([]),
        "kept once the movie is refreshed"
    );

    // The refresh keeps the collection with the movie's settings.
    refresh_movie(movie_id).await.unwrap();
    let all = send(&app, "GET", "/api/v3/collection", None).await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.body);
    spec.check("get", "/api/v3/collection", all.status, &all.body);
    let kept = &all.body[0];
    assert_eq!(kept["tmdbId"], 920_001);
    assert_eq!(kept["title"], "Possible Heist Collection");
    assert_eq!(kept["sortTitle"], "possible heist collection");
    assert_eq!(kept["overview"], "Every job.");
    assert_eq!(kept["monitored"], true, "movieAndCollection");
    assert_eq!(kept["searchOnAdd"], true);
    assert_eq!(kept["qualityProfileId"], 4);
    assert_eq!(kept["minimumAvailability"], "inCinemas");
    assert_eq!(kept["rootFolderPath"], movies_path);
    assert_eq!(kept["tags"], json!([tag_id]));
    assert_eq!(kept["images"][0]["coverType"], "poster");
    assert_eq!(kept["missingMovies"], 2);
    let parts = kept["movies"].as_array().unwrap();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[0]["tmdbId"], MOVIE);
    assert_eq!(parts[0]["isExisting"], true);
    assert_eq!(parts[0]["imdbId"], "tt9100010", "the library's");
    assert_eq!(parts[0]["runtime"], 118);
    assert_eq!(parts[0]["genres"], json!(["Crime"]));
    assert_eq!(parts[1]["title"], "Possible Heist 2");
    assert_eq!(parts[1]["isExisting"], false);
    assert_eq!(parts[1]["isExcluded"], false);
    assert_eq!(parts[1]["folder"], "Possible Heist 2 (2023)");
    assert_eq!(parts[1]["status"], "released");
    assert_eq!(parts[1]["ratings"]["tmdb"]["votes"], 40);
    assert_eq!(parts[2]["year"], 0, "undated last");
    let id = kept["id"].as_i64().unwrap();
    let by_tmdb = send(&app, "GET", "/api/v3/collection?tmdbId=920001", None).await;
    assert_eq!(by_tmdb.body, all.body);
    let unknown = send(&app, "GET", "/api/v3/collection?tmdbId=1", None).await;
    assert_eq!(unknown.body, json!([]));
    let one = send(&app, "GET", &format!("/api/v3/collection/{id}"), None).await;
    spec.check("get", "/api/v3/collection/{id}", one.status, &one.body);
    assert_eq!(one.body, *kept);
    let missing = send(&app, "GET", "/api/v3/collection/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // One edited: the values given change, the rest stay.
    let mut edit = kept.clone();
    edit["monitored"] = json!(false);
    edit["minimumAvailability"] = json!("announced");
    edit["tags"] = json!([]);
    let edited = send(&app, "PUT", &format!("/api/v3/collection/{id}"), Some(edit)).await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check(
        "put",
        "/api/v3/collection/{id}",
        edited.status,
        &edited.body,
    );
    assert_eq!(edited.body["monitored"], false);
    assert_eq!(edited.body["minimumAvailability"], "announced");
    assert_eq!(edited.body["tags"], json!([]));
    assert_eq!(edited.body["searchOnAdd"], true);
    let bad = send(
        &app,
        "PUT",
        &format!("/api/v3/collection/{id}"),
        Some(json!({"qualityProfileId": 999, "minimumAvailability": "soon"})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad.body.as_array().unwrap().len(), 2, "{}", bad.body);
    let gone = send(&app, "PUT", "/api/v3/collection/999999", Some(json!({}))).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    // Several edited: their library movies too, then a refresh queued.
    let bulk = send(
        &app,
        "PUT",
        "/api/v3/collection",
        Some(
            json!({"collectionIds": [id], "monitored": true, "searchOnAdd": false,
                    "monitorMovies": false, "rootFolderPath": "/elsewhere"}),
        ),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v3/collection", bulk.status, &bulk.body);
    assert_eq!(bulk.body[0]["monitored"], true);
    assert_eq!(bulk.body[0]["searchOnAdd"], false);
    assert_eq!(bulk.body[0]["rootFolderPath"], "/elsewhere");
    assert_eq!(
        bulk.body[0]["movies"],
        json!([]),
        "Radarr's: without movies"
    );
    let movie = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(movie.body["monitored"], false);
    let queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'RefreshCollections'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        queued, 2,
        "one when kept monitored (D158), one by the bulk edit"
    );

    // RefreshCollections: TMDB's changes replace what was kept.
    let mut changed = collection.clone();
    changed["name"] = json!("The Possible Heist Collection");
    changed["parts"].as_array_mut().unwrap().pop();
    tmdb.serve("/collection/920001", changed);
    let refresh_collections = |body: Value| {
        registry
            .get("RefreshCollections")
            .unwrap()
            .start(command("RefreshCollections", body))
    };
    refresh_collections(json!({"collectionIds": [id]}))
        .await
        .unwrap();
    let refreshed = send(&app, "GET", &format!("/api/v3/collection/{id}"), None).await;
    assert_eq!(refreshed.body["title"], "The Possible Heist Collection");
    assert_eq!(refreshed.body["sortTitle"], "possible heist collection");
    assert_eq!(refreshed.body["movies"].as_array().unwrap().len(), 2);
    assert_eq!(refreshed.body["monitored"], true, "settings stay");

    // A collection TMDB no longer has is removed.
    tmdb.forget("/collection/920001");
    refresh_collections(json!({})).await.unwrap();
    assert_eq!(
        send(&app, "GET", "/api/v3/collection", None).await.body,
        json!([])
    );

    // Kept again by the next refresh, and removed with its last movie.
    tmdb.serve("/collection/920001", collection);
    // D182: its scan waits for the disk lock, as a move or rename holds.
    let disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    let mut refreshing = tokio::spawn(refresh_movie(movie_id));
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut refreshing)
            .await
            .is_err(),
        "waits for the disk"
    );
    drop(disk);
    refreshing.await.unwrap().unwrap();
    let again = send(&app, "GET", "/api/v3/collection", None).await;
    assert_eq!(
        again.body[0]["monitored"], false,
        "the add options are spent"
    );
    let deleted = send(&app, "DELETE", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(
        send(&app, "GET", "/api/v3/collection", None).await.body,
        json!([])
    );
}

/// A monitored collection adds its movies in cinemas or released that the
/// library lacks, with its own settings (D158).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn monitored_collections_add_their_missing_movies(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let mut sequel = movie_details();
    sequel["id"] = json!(920_010);
    sequel["imdb_id"] = json!("tt9100011");
    sequel["title"] = json!("Possible Heist 2");
    sequel["original_title"] = json!("Possible Heist 2");
    sequel["release_date"] = json!("2023-06-01");
    sequel["release_dates"] = json!({"results": []});
    tmdb.serve("/movie/920010", sequel);
    tmdb.serve(
        "/collection/920001",
        json!({
            "id": 920_001, "name": "Possible Heist Collection",
            "parts": [
                {"id": MOVIE, "title": "Possible Heist", "release_date": "2021-03-05"},
                {"id": 920_010, "title": "Possible Heist 2", "release_date": "2023-06-01"},
                {"id": 920_011, "title": "Possible Heist 3", "release_date": ""}
            ]
        }),
    );
    let client = tmdb_client(&tmdb);
    let app = app_with_folders(pool.clone(), Some(client.clone()), &server_folders);
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    let tag = send(
        &app,
        "POST",
        "/api/v3/tag",
        Some(json!({"label": "heists"})),
    )
    .await;
    let tag_id = tag.body["id"].as_i64().unwrap();
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "tags": [tag_id], "addOptions": {"monitor": "movieAndCollection"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(command("RefreshMovie", json!({"movieIds": [movie_id]})))
        .await
        .unwrap();

    // Kept monitored, it queues its own sync.
    let collection = send(&app, "GET", "/api/v3/collection", None).await;
    let id = collection.body[0]["id"].as_i64().unwrap();
    assert_eq!(collection.body[0]["monitored"], true);
    let queued: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RefreshCollections'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(queued, vec![json!({"collectionIds": [id]})]);

    // The sync adds the released sequel, not the announced third.
    let sync = || {
        registry.get("RefreshCollections").unwrap().start(command(
            "RefreshCollections",
            json!({"collectionIds": [id]}),
        ))
    };
    assert_eq!(
        sync().await.unwrap().as_deref(),
        Some("Refreshed 1 collections, added 1 movies")
    );
    let library = send(&app, "GET", "/api/v3/movie", None).await;
    assert_eq!(library.body.as_array().unwrap().len(), 2);
    let new = library
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|movie| movie["tmdbId"] == 920_010)
        .unwrap();
    assert_eq!(new["title"], "Possible Heist 2");
    assert_eq!(
        new["path"],
        format!("{movies_path}/Possible Heist 2 (2023)")
    );
    assert_eq!(new["monitored"], true);
    assert_eq!(new["qualityProfileId"], 4);
    assert_eq!(new["minimumAvailability"], "released");
    assert_eq!(new["tags"], json!([tag_id]));
    let new_id = new["id"].as_i64().unwrap();
    let options: Value =
        sqlx::query_scalar("SELECT add_options FROM movies WHERE tmdb_id = 920010")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(options["addMethod"], "collection");
    assert_eq!(options["searchForMovie"], false);
    let refreshes: Vec<Value> = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'RefreshMovie' ORDER BY id DESC LIMIT 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        refreshes,
        vec![json!({"movieIds": [new_id], "isNewMovie": true})]
    );
    let kept = send(&app, "GET", &format!("/api/v3/collection/{id}"), None).await;
    assert_eq!(kept.body["missingMovies"], 1, "the announced third");

    // Nothing left to add; an unmonitored collection adds nothing.
    assert_eq!(
        sync().await.unwrap().as_deref(),
        Some("Refreshed 1 collections, added 0 movies")
    );
    let unmonitored = send(
        &app,
        "PUT",
        &format!("/api/v3/collection/{id}"),
        Some(json!({"monitored": false})),
    )
    .await;
    assert_eq!(unmonitored.status, StatusCode::ACCEPTED);
    send(
        &app,
        "DELETE",
        &format!("/api/v3/movie/{new_id}?addImportExclusion=true"),
        None,
    )
    .await;
    assert_eq!(
        sync().await.unwrap().as_deref(),
        Some("Refreshed 1 collections, added 0 movies")
    );
    // Monitored again, the excluded sequel stays out (D159).
    let excluded = send(&app, "GET", "/api/v3/exclusions", None).await;
    assert_eq!(excluded.body[0]["tmdbId"], 920_010);
    assert_eq!(excluded.body[0]["movieTitle"], "Possible Heist 2");
    assert_eq!(excluded.body[0]["movieYear"], 2023);
    send(
        &app,
        "PUT",
        &format!("/api/v3/collection/{id}"),
        Some(json!({"monitored": true})),
    )
    .await;
    assert_eq!(
        sync().await.unwrap().as_deref(),
        Some("Refreshed 1 collections, added 0 movies")
    );
    let kept = send(&app, "GET", &format!("/api/v3/collection/{id}"), None).await;
    let sequel = kept.body["movies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|movie| movie["tmdbId"] == 920_010)
        .unwrap()
        .clone();
    assert_eq!(sequel["isExcluded"], true);
    assert_eq!(sequel["isExisting"], false);
    assert_eq!(kept.body["missingMovies"], 1, "the announced third only");
    assert_eq!(
        send(&app, "GET", "/api/v3/movie", None)
            .await
            .body
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

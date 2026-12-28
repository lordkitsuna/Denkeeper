//! Movies: lookup, add, edit and delete, bulk edits, titles, credits and
//! covers, translations, import, parse, folders and filters.

use axum::http::StatusCode;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app, app_with_folders, command, movie_details};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movies_are_looked_up_added_edited_and_deleted(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let fake = FakeTmdb::start().await;
    fake.serve(&format!("/movie/{MOVIE}"), movie_details());
    fake.serve(
        "/search/movie",
        json!({"results": [{"id": MOVIE, "title": "Possible Heist", "release_date": "2021-03-05"}]}),
    );
    fake.serve(
        "/find/tt9100010",
        json!({"tv_results": [], "movie_results": [{"id": MOVIE}]}),
    );
    let app = app(pool.clone(), Some(tmdb_client(&fake)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();

    // Root folders are the movies' own.
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    spec.check("post", "/api/v3/rootfolder", root.status, &root.body);
    assert_eq!(
        root.location.as_deref(),
        Some(format!("/api/v3/rootfolder/{}", root.body["id"]).as_str())
    );
    let listed = send(&app, "GET", "/api/v3/rootfolder", None).await;
    spec.check("get", "/api/v3/rootfolder", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 1);
    let shows = send(&app, "GET", "/api/v5/rootfolder", None).await;
    assert_eq!(shows.body, json!([]), "not a shows' root folder");
    let again = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);

    let found = send(
        &app,
        "GET",
        "/api/v3/movie/lookup?term=Possible%20Heist%202021",
        None,
    )
    .await;
    assert_eq!(found.status, StatusCode::OK);
    spec.check("get", "/api/v3/movie/lookup", found.status, &found.body);
    assert_eq!(found.body[0]["folder"], "Possible Heist (2021)");
    let by_imdb = send(
        &app,
        "GET",
        "/api/v3/movie/lookup/imdb?imdbId=tt9100010",
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/movie/lookup/imdb",
        by_imdb.status,
        &by_imdb.body,
    );
    assert_eq!(by_imdb.body["certification"], "PG-13");

    let tag = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "films"}))).await;
    assert_eq!(tag.status, StatusCode::CREATED);
    assert!(
        tag.location.unwrap().starts_with("/api/v3/tag/"),
        "the created tag's Location header points at the tag"
    );
    let tag_id = tag.body["id"].as_i64().unwrap();

    // Adding validates, then writes TMDB's details at once.
    let refused = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(json!({"tmdbId": MOVIE, "qualityProfileId": 99, "rootFolderPath": "/nowhere"})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let properties: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(properties, ["RootFolderPath", "QualityProfileId"]);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "inCinemas", "tags": [tag_id],
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    spec.check("post", "/api/v3/movie", added.status, &added.body);
    let id = added.body["id"].as_i64().unwrap();
    assert_eq!(
        added.location.as_deref(),
        Some(format!("/api/v3/movie/{id}").as_str())
    );
    assert_eq!(
        added.body["path"],
        format!("{movies_path}/Possible Heist (2021)")
    );
    assert_eq!(added.body["rootFolderPath"], movies_path);
    assert_eq!(added.body["titleSlug"], format!("possible-heist-{MOVIE}"));
    assert_eq!(added.body["status"], "released");
    assert_eq!(added.body["isAvailable"], true);
    assert_eq!(
        added.body["collection"]["title"],
        "Possible Heist Collection"
    );
    assert_eq!(added.body["alternateTitles"][0]["title"], "Der letzte Coup");
    assert_eq!(added.body["originalLanguage"]["name"], "English");
    let twice = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path})),
    )
    .await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        twice.body[0]["errorMessage"],
        "This movie has already been added"
    );

    let listed = send(&app, "GET", "/api/v3/movie", None).await;
    spec.check("get", "/api/v3/movie", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 1);
    let filtered = send(&app, "GET", &format!("/api/v3/movie?tmdbId={MOVIE}"), None).await;
    assert_eq!(filtered.body.as_array().unwrap().len(), 1);
    let one = send(&app, "GET", &format!("/api/v3/movie/{id}"), None).await;
    spec.check("get", "/api/v3/movie/{id}", one.status, &one.body);
    let in_library = send(
        &app,
        "GET",
        &format!("/api/v3/movie/lookup/tmdb?tmdbId={MOVIE}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/movie/lookup/tmdb",
        in_library.status,
        &in_library.body,
    );
    assert_eq!(
        in_library.body["id"], id,
        "the library's movie, as upstream"
    );

    let details = send(&app, "GET", &format!("/api/v3/tag/detail/{tag_id}"), None).await;
    spec.check(
        "get",
        "/api/v3/tag/detail/{id}",
        details.status,
        &details.body,
    );
    assert_eq!(details.body["movieIds"], json!([id]));
    let in_use = send(&app, "DELETE", &format!("/api/v3/tag/{tag_id}"), None).await;
    assert_eq!(in_use.status, StatusCode::CONFLICT, "a movie uses it");

    let mut edit = one.body.clone();
    edit["monitored"] = json!(false);
    edit["minimumAvailability"] = json!("released");
    edit["qualityProfileId"] = json!(5);
    edit["tags"] = json!([]);
    let edited = send(&app, "PUT", &format!("/api/v3/movie/{id}"), Some(edit)).await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check("put", "/api/v3/movie/{id}", edited.status, &edited.body);
    assert_eq!(edited.body["monitored"], false);
    assert_eq!(edited.body["qualityProfileId"], 5);
    assert_eq!(edited.body["tags"], json!([]));

    let command = send(
        &app,
        "POST",
        "/api/v3/command",
        Some(json!({"name": "RefreshMovie", "movieIds": [id]})),
    )
    .await;
    assert_eq!(command.status, StatusCode::CREATED, "{}", command.body);
    spec.check("post", "/api/v3/command", command.status, &command.body);
    assert!(
        command.location.unwrap().starts_with("/api/v3/command/"),
        "the queued command's Location header points at the command"
    );

    let deleted = send(&app, "DELETE", &format!("/api/v3/movie/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(
        send(&app, "GET", &format!("/api/v3/movie/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let tag_gone = send(&app, "DELETE", &format!("/api/v3/tag/{tag_id}"), None).await;
    assert_eq!(tag_gone.status, StatusCode::OK);
    let root_id = root.body["id"].as_i64().unwrap();
    let root_gone = send(
        &app,
        "DELETE",
        &format!("/api/v3/rootfolder/{root_id}"),
        None,
    )
    .await;
    assert_eq!(root_gone.status, StatusCode::OK);
}

/// Alternative titles, and the certification country refreshes use
/// (D155).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn alternative_titles_and_the_certification_country(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    let mut details = movie_details();
    details["release_dates"]["results"]
        .as_array_mut()
        .unwrap()
        .push(json!({"iso_3166_1": "GB", "release_dates": [
            {"type": 3, "release_date": "2021-03-12T00:00:00.000Z", "certification": "15"}]}));
    tmdb.serve(&format!("/movie/{MOVIE}"), details);
    let client = tmdb_client(&tmdb);
    let app = app_with_folders(pool.clone(), Some(client.clone()), &server_folders);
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
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path})),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert_eq!(added.body["certification"], "PG-13", "Radarr's default: us");
    let movie_id = added.body["id"].as_i64().unwrap();

    // Alternative titles: a movie's, every one, one by id.
    let titles = send(
        &app,
        "GET",
        &format!("/api/v3/alttitle?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(titles.status, StatusCode::OK, "{}", titles.body);
    spec.check("get", "/api/v3/alttitle", titles.status, &titles.body);
    assert_eq!(titles.body[0]["title"], "Der letzte Coup");
    assert_eq!(titles.body[0]["movieMetadataId"], movie_id);
    let by_metadata = send(
        &app,
        "GET",
        &format!("/api/v3/alttitle?movieMetadataId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(by_metadata.body, titles.body);
    assert_eq!(
        send(&app, "GET", "/api/v3/alttitle", None).await.body,
        titles.body
    );
    let gone = send(&app, "GET", "/api/v3/alttitle?movieId=999999", None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let id = titles.body[0]["id"].as_i64().unwrap();
    let one = send(&app, "GET", &format!("/api/v3/alttitle/{id}"), None).await;
    spec.check("get", "/api/v3/alttitle/{id}", one.status, &one.body);
    assert_eq!(one.body, titles.body[0]);
    let missing = send(&app, "GET", "/api/v3/alttitle/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // The certification country.
    let config = send(&app, "GET", "/api/v3/config/metadata", None).await;
    spec.check(
        "get",
        "/api/v3/config/metadata",
        config.status,
        &config.body,
    );
    assert_eq!(config.body, json!({"id": 1, "certificationCountry": "us"}));
    let refused = send(
        &app,
        "PUT",
        "/api/v3/config/metadata/1",
        Some(json!({"id": 1, "certificationCountry": "xx"})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let saved = send(
        &app,
        "PUT",
        "/api/v3/config/metadata/1",
        Some(json!({"id": 1, "certificationCountry": "GB"})),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/metadata/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["certificationCountry"], "gb");
    let by_id = send(&app, "GET", "/api/v3/config/metadata/1", None).await;
    assert_eq!(by_id.body["certificationCountry"], "gb");

    // The next refresh shows that country's certification.
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(command("RefreshMovie", json!({"movieIds": [movie_id]})))
        .await
        .unwrap();
    let movie = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(movie.body["certification"], "15");

    // The scheduled refresh of every movie skips one fetched within 12
    // hours; a user's fetches it (D156).
    let fetches = || {
        tmdb.seen()
            .iter()
            .filter(|seen| seen.path == format!("/movie/{MOVIE}"))
            .count()
    };
    let before = fetches();
    let mut scheduled = command("RefreshMovie", json!({}));
    scheduled.trigger = denkeeper_db::commands::Trigger::Scheduled;
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(scheduled.clone())
        .await
        .unwrap();
    assert_eq!(fetches(), before, "fresh: skipped");
    sqlx::query("UPDATE movies SET last_refreshed = now() - interval '181 days'")
        .execute(&pool)
        .await
        .unwrap();
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(scheduled)
        .await
        .unwrap();
    assert_eq!(fetches(), before + 1, "half a year on: fetched");
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(command("RefreshMovie", json!({})))
        .await
        .unwrap();
    assert_eq!(fetches(), before + 2, "a user's refresh fetches all");
}

/// A new movie is refreshed and scanned, then searched when asked; the
/// editor changes movies in bulk and deletes them (D153).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn new_movies_are_searched_and_movies_are_edited_in_bulk(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let mut other = movie_details();
    other["id"] = json!(MOVIE + 1);
    other["imdb_id"] = json!("tt9100011");
    other["title"] = json!("Probable Heist");
    other["original_title"] = json!("Probable Heist");
    other["belongs_to_collection"] = Value::Null;
    tmdb.serve(&format!("/movie/{}", MOVIE + 1), other);
    let client = tmdb_client(&tmdb);
    let app = app_with_folders(pool.clone(), Some(client.clone()), &server_folders);
    let spec: &Spec = &SPEC;
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let elsewhere = tempfile::tempdir().unwrap();
    let elsewhere_path = elsewhere.path().display().to_string();
    for path in [&movies_path, &elsewhere_path] {
        send(
            &app,
            "POST",
            "/api/v3/rootfolder",
            Some(json!({"path": path})),
        )
        .await;
    }
    let add = |tmdb_id: i64, title: &str, search: bool| {
        json!({"tmdbId": tmdb_id, "title": title, "qualityProfileId": 4,
               "rootFolderPath": movies_path, "monitored": true,
               "addOptions": {"searchForMovie": search}})
    };
    let first = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(add(MOVIE, "Possible Heist", true)),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    let second = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(add(MOVIE + 1, "Probable Heist", false)),
    )
    .await;
    assert_eq!(second.status, StatusCode::CREATED, "{}", second.body);
    let first_id = first.body["id"].as_i64().unwrap();
    let second_id = second.body["id"].as_i64().unwrap();

    // Each add queued Radarr's refresh of a new movie.
    let queued = |name: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Value>(
                "SELECT body FROM commands WHERE name = $1 AND status = 'queued' ORDER BY id",
            )
            .bind(name)
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(
        queued("RefreshMovie").await,
        vec![
            json!({"movieIds": [first_id], "isNewMovie": true}),
            json!({"movieIds": [second_id], "isNewMovie": true}),
        ]
    );
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    for id in [first_id, second_id] {
        registry
            .get("RefreshMovie")
            .unwrap()
            .start(command(
                "RefreshMovie",
                json!({"movieIds": [id], "isNewMovie": true}),
            ))
            .await
            .unwrap();
    }
    // Only the first asked for a search; both add options are spent.
    assert_eq!(
        queued("MoviesSearch").await,
        vec![json!({"movieIds": [first_id]})]
    );
    let options: Vec<Option<Value>> =
        sqlx::query_scalar("SELECT add_options FROM movies ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(options, vec![None, None]);
    // A second refresh doesn't search again.
    registry
        .get("RefreshMovie")
        .unwrap()
        .start(command("RefreshMovie", json!({"movieIds": [first_id]})))
        .await
        .unwrap();
    assert_eq!(queued("MoviesSearch").await.len(), 1);

    // Bulk edit: settings and tags; an unknown id is skipped.
    let tag = send(&app, "POST", "/api/v3/tag", Some(json!({"label": "kept"}))).await;
    let tag_id = tag.body["id"].as_i64().unwrap();
    let edited = send(
        &app,
        "PUT",
        "/api/v3/movie/editor",
        Some(
            json!({"movieIds": [first_id, second_id, 999_999], "monitored": false,
                    "qualityProfileId": 5, "minimumAvailability": "inCinemas",
                    "tags": [tag_id], "applyTags": "add"}),
        ),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    spec.check("put", "/api/v3/movie/editor", edited.status, &edited.body);
    let edited = edited.body.as_array().unwrap().clone();
    assert_eq!(edited.len(), 2);
    for movie in &edited {
        assert_eq!(movie["monitored"], false);
        assert_eq!(movie["qualityProfileId"], 5);
        assert_eq!(movie["minimumAvailability"], "inCinemas");
        assert_eq!(movie["tags"], json!([tag_id]));
    }

    // Refused: a root folder that isn't one, a missing profile and tag.
    let refused = send(
        &app,
        "PUT",
        "/api/v3/movie/editor",
        Some(json!({"movieIds": [first_id], "rootFolderPath": "/nowhere",
                    "qualityProfileId": 999, "tags": [999]})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let rules: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|failure| failure["errorCode"].as_str())
        .collect();
    assert_eq!(
        rules,
        [
            "RootFolderExistsValidator",
            "QualityProfileExistsValidator",
            "TagExistsValidator"
        ]
    );

    // A new root folder: the path alone keeps the folder's name...
    let moved = send(
        &app,
        "PUT",
        "/api/v3/movie/editor",
        Some(
            json!({"movieIds": [second_id], "rootFolderPath": elsewhere_path,
                    "tags": [tag_id], "applyTags": "remove"}),
        ),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(
        moved.body[0]["path"],
        format!("{elsewhere_path}/Probable Heist (2021)")
    );
    assert_eq!(moved.body[0]["tags"], json!([]));
    // ...and moveFiles queues a move to the folder the naming gives.
    let moving = send(
        &app,
        "PUT",
        "/api/v3/movie/editor",
        Some(
            json!({"movieIds": [first_id], "rootFolderPath": elsewhere_path,
                    "moveFiles": true}),
        ),
    )
    .await;
    assert_eq!(moving.status, StatusCode::OK, "{}", moving.body);
    assert_eq!(
        moving.body[0]["path"],
        format!("{movies_path}/Possible Heist (2021)"),
        "the path changes once the folder has moved"
    );
    assert_eq!(
        queued("MoveMovie").await,
        vec![json!({"movieId": first_id,
                    "sourcePath": format!("{movies_path}/Possible Heist (2021)"),
                    "destinationPath": format!("{elsewhere_path}/Possible Heist (2021)")})]
    );

    // Bulk delete.
    let deleted = send(
        &app,
        "DELETE",
        "/api/v3/movie/editor",
        Some(
            json!({"movieIds": [first_id, second_id, 999_999], "deleteFiles": false,
                    "addImportExclusion": true}),
        ),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(deleted.body, json!({}));
    spec.check(
        "delete",
        "/api/v3/movie/editor",
        deleted.status,
        &deleted.body,
    );
    assert_eq!(
        send(&app, "GET", "/api/v3/movie", None).await.body,
        json!([])
    );
}

/// A refresh keeps the movie's cast and crew and its covers (D147).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn credits_and_covers_come_with_a_refresh(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    let mut details = movie_details();
    details["credits"] = json!({
        "cast": [
            {"id": 930_001, "credit_id": "c-lead", "name": "Ada Example",
             "character": "The Planner", "order": 0, "profile_path": "/ada.jpg"},
            {"id": 930_002, "credit_id": "c-second", "name": "Ben Example",
             "character": "The Driver", "order": 1},
            {"id": 930_003, "credit_id": "", "name": "No Credit Id", "order": 2}
        ],
        "crew": [
            {"id": 930_004, "credit_id": "c-director", "name": "Cy Example",
             "department": "Directing", "job": "Director"}
        ]
    });
    tmdb.serve(&format!("/movie/{MOVIE}"), details.clone());
    for (size, body) in [("original", "full"), ("w342", "mid"), ("w185", "small")] {
        tmdb.serve(&format!("/t/p/{size}/poster.jpg"), json!(body));
    }
    let client = tmdb_client(&tmdb);
    let app = app_with_folders(pool.clone(), Some(client.clone()), &server_folders);
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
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
    let movie_id = added.body["id"].as_i64().unwrap();
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    let refresh = || async {
        registry
            .get("RefreshMovie")
            .unwrap()
            .start(command("RefreshMovie", json!({"movieIds": [movie_id]})))
            .await
            .unwrap()
    };
    refresh().await;

    let spec: &Spec = &SPEC;
    let credits = send(
        &app,
        "GET",
        &format!("/api/v3/credit?movieId={movie_id}"),
        None,
    )
    .await;
    spec.check("get", "/api/v3/credit", credits.status, &credits.body);
    let lead_id = credits.body[0]["id"].clone();
    assert_eq!(
        credits.body,
        json!([
            {"id": lead_id, "personName": "Ada Example", "creditTmdbId": "c-lead",
             "personTmdbId": 930_001, "movieMetadataId": movie_id,
             "images": [{"coverType": "headshot",
                         "url": "https://image.tmdb.org/t/p/original/ada.jpg",
                         "remoteUrl": "https://image.tmdb.org/t/p/original/ada.jpg"}],
             "character": "The Planner", "order": 0, "type": "cast"},
            {"id": credits.body[1]["id"], "personName": "Ben Example",
             "creditTmdbId": "c-second", "personTmdbId": 930_002,
             "movieMetadataId": movie_id, "images": [], "character": "The Driver",
             "order": 1, "type": "cast"},
            {"id": credits.body[2]["id"], "personName": "Cy Example",
             "creditTmdbId": "c-director", "personTmdbId": 930_004,
             "movieMetadataId": movie_id, "images": [], "department": "Directing",
             "job": "Director", "order": 0, "type": "crew"}
        ]),
        "the role without a credit id is dropped"
    );
    let one = send(&app, "GET", &format!("/api/v3/credit/{lead_id}"), None).await;
    spec.check("get", "/api/v3/credit/{id}", one.status, &one.body);
    assert_eq!(one.body, credits.body[0]);
    let missing = send(&app, "GET", "/api/v3/credit/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let all = send(&app, "GET", "/api/v3/credit", None).await;
    assert_eq!(all.body, credits.body, "every movie's without an id");

    // The poster is kept at three sizes and the movie points at it.
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    let url = shown.body["images"][0]["url"].as_str().unwrap().to_owned();
    assert!(
        url.starts_with(&format!(
            "/MediaCover/Movies/{movie_id}/poster.jpg?lastWrite="
        )),
        "{url}"
    );
    let small = send(
        &app,
        "GET",
        &format!("/api/v3/mediacover/{movie_id}/poster-250.jpg"),
        None,
    )
    .await;
    assert_eq!(small.status, StatusCode::OK);
    assert_eq!(small.body, json!("small"));
    let none = send(
        &app,
        "GET",
        &format!("/api/v3/mediacover/{movie_id}/fanart.jpg"),
        None,
    )
    .await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);

    // A second refresh: a changed role keeps its id, a dropped one goes.
    details["credits"]["cast"][0]["character"] = json!("The Mastermind");
    details["credits"]["crew"] = json!([]);
    tmdb.serve(&format!("/movie/{MOVIE}"), details);
    refresh().await;
    let credits = send(
        &app,
        "GET",
        &format!("/api/v3/credit?movieMetadataId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(
        credits.body.as_array().unwrap().len(),
        2,
        "{}",
        credits.body
    );
    assert_eq!(credits.body[0]["id"], lead_id);
    assert_eq!(credits.body[0]["character"], "The Mastermind");

    // Deleting the movie takes its covers and credits.
    let deleted = send(&app, "DELETE", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    let gone = send(
        &app,
        "GET",
        &format!("/api/v3/mediacover/{movie_id}/poster.jpg"),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let credits = send(&app, "GET", "/api/v3/credit", None).await;
    assert_eq!(credits.body, json!([]));
}

/// Radarr's `AllMovie`: `languageId` shows the movie's translation into
/// that language, `excludeLocalCovers` the remote cover addresses only.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_movie_list_translates_and_can_leave_local_covers_out(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app_with_folders(pool.clone(), Some(tmdb_client(&tmdb)), &server_folders);
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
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
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    // Radarr's ids: French 2, German 4.
    sqlx::query(
        "INSERT INTO movie_translations (movie_id, title, clean_title, overview, language_id)
         VALUES ($1, 'Le Dernier Coup', 'lederniercoup', 'Une équipe prépare un dernier coup.', 2),
                ($1, 'Der letzte Coup', 'derletztecoup', NULL, 4)",
    )
    .bind(movie_id)
    .execute(&pool)
    .await
    .unwrap();
    let folder = denkeeper_server::media_cover::movie_root(server_folders.covers())
        .join(movie_id.to_string());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("poster.jpg"), b"poster").unwrap();
    let spec: &Spec = &SPEC;

    let plain = send(&app, "GET", "/api/v3/movie", None).await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.body);
    assert_eq!(plain.body[0]["title"], "Possible Heist", "{}", plain.body);
    let poster = plain.body[0]["images"][0]["url"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        poster.starts_with(&format!(
            "/MediaCover/Movies/{movie_id}/poster.jpg?lastWrite="
        )),
        "the local cover by default: {poster}"
    );

    let french = send(&app, "GET", "/api/v3/movie?languageId=2", None).await;
    assert_eq!(french.status, StatusCode::OK, "{}", french.body);
    spec.check("get", "/api/v3/movie", french.status, &french.body);
    assert_eq!(
        french.body[0]["title"], "Le Dernier Coup",
        "{}",
        french.body
    );
    assert_eq!(
        french.body[0]["sortTitle"], "le dernier coup",
        "{}",
        french.body
    );
    assert_eq!(
        french.body[0]["overview"], "Une équipe prépare un dernier coup.",
        "{}",
        french.body
    );
    assert_eq!(
        french.body[0]["originalTitle"], "Possible Heist",
        "the original title stays"
    );
    let german = send(&app, "GET", "/api/v3/movie?languageId=4", None).await;
    assert_eq!(
        german.body[0]["title"], "Der letzte Coup",
        "{}",
        german.body
    );
    assert_eq!(
        german.body[0]["overview"], "A crew plans one last job.",
        "no translated overview: the movie's"
    );
    let spanish = send(&app, "GET", "/api/v3/movie?languageId=3", None).await;
    assert_eq!(
        spanish.body[0]["title"], "Possible Heist",
        "no translation: the movie's own title"
    );
    let by_tmdb = send(
        &app,
        "GET",
        &format!("/api/v3/movie?tmdbId={MOVIE}&languageId=2"),
        None,
    )
    .await;
    assert_eq!(
        by_tmdb.body[0]["title"], "Le Dernier Coup",
        "translated by TMDB id too: {}",
        by_tmdb.body
    );
    let unknown = send(&app, "GET", "/api/v3/movie?languageId=9999", None).await;
    assert_eq!(
        unknown.status,
        StatusCode::BAD_REQUEST,
        "not a Radarr language: {}",
        unknown.body
    );

    let remote = send(&app, "GET", "/api/v3/movie?excludeLocalCovers=true", None).await;
    assert_eq!(remote.status, StatusCode::OK, "{}", remote.body);
    spec.check("get", "/api/v3/movie", remote.status, &remote.body);
    assert_eq!(
        remote.body[0]["images"][0]["url"], remote.body[0]["images"][0]["remoteUrl"],
        "the remote address only: {}",
        remote.body
    );
    let one = send(
        &app,
        "GET",
        &format!("/api/v3/movie?tmdbId={MOVIE}&excludeLocalCovers=true"),
        None,
    )
    .await;
    assert_eq!(
        one.body[0]["images"][0]["url"], poster,
        "Radarr ignores it for a TMDB id"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn radarrs_import_parse_folder_and_filters(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let fake = FakeTmdb::start().await;
    fake.serve(&format!("/movie/{MOVIE}"), movie_details());
    let mut other = movie_details();
    other["id"] = json!(MOVIE + 1);
    other["imdb_id"] = json!("tt9100011");
    other["title"] = json!("Probable Heist");
    other["original_title"] = json!("Probable Heist");
    other["release_date"] = json!("2022-07-01");
    other["belongs_to_collection"] = Value::Null;
    fake.serve(&format!("/movie/{}", MOVIE + 1), other);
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

    // Library import: every movie checked before any is added.
    let first_path = format!("{movies_path}/Possible Heist");
    let second_path = format!("{movies_path}/Probable Heist (2022)");
    let twice = send(
        &app,
        "POST",
        "/api/v3/movie/import",
        Some(json!([
            {"tmdbId": MOVIE, "qualityProfileId": 4, "path": first_path},
            {"tmdbId": MOVIE + 1, "qualityProfileId": 4, "path": first_path},
        ])),
    )
    .await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST, "{}", twice.body);
    let bad = send(
        &app,
        "POST",
        "/api/v3/movie/import",
        Some(json!([
            {"tmdbId": MOVIE, "qualityProfileId": 4, "path": first_path},
            {"tmdbId": MOVIE + 1, "qualityProfileId": 999, "path": second_path},
        ])),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{}", bad.body);
    let none = send(&app, "GET", "/api/v3/movie", None).await;
    assert_eq!(none.body, json!([]), "nothing added");
    // One TMDB doesn't know, found only on looking it up: refused, and the
    // first isn't added either (Radarr's `AddMovies` looks every movie up
    // before inserting any).
    let unknown = send(
        &app,
        "POST",
        "/api/v3/movie/import",
        Some(json!([
            {"tmdbId": MOVIE, "qualityProfileId": 4, "path": first_path},
            {"tmdbId": MOVIE + 2, "qualityProfileId": 4, "path": second_path},
        ])),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "{}", unknown.body);
    let none = send(&app, "GET", "/api/v3/movie", None).await;
    assert_eq!(none.body, json!([]), "nothing added, as the answer says");
    let imported = send(
        &app,
        "POST",
        "/api/v3/movie/import",
        Some(json!([
            {"tmdbId": MOVIE, "qualityProfileId": 4, "path": first_path,
             "monitored": false, "addOptions": {"searchForMovie": false}},
            {"tmdbId": MOVIE + 1, "qualityProfileId": 4, "path": second_path,
             "minimumAvailability": "announced"},
        ])),
    )
    .await;
    assert_eq!(imported.status, StatusCode::OK, "{}", imported.body);
    spec.check(
        "post",
        "/api/v3/movie/import",
        imported.status,
        &imported.body,
    );
    let added = imported.body.as_array().unwrap();
    assert_eq!(added.len(), 2);
    assert_eq!(added[0]["tmdbId"], MOVIE);
    assert_eq!(added[0]["path"], first_path.as_str());
    assert_eq!(added[0]["monitored"], false);
    assert_eq!(added[1]["title"], "Probable Heist");
    assert_eq!(added[1]["minimumAvailability"], "announced");
    let first_id = added[0]["id"].as_i64().unwrap();
    let again = send(
        &app,
        "POST",
        "/api/v3/movie/import",
        Some(json!([{"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path}])),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST, "already added");

    // The folder the naming settings would give it.
    let folder = send(
        &app,
        "GET",
        &format!("/api/v3/movie/{first_id}/folder"),
        None,
    )
    .await;
    assert_eq!(folder.status, StatusCode::OK, "{}", folder.body);
    spec.check(
        "get",
        "/api/v3/movie/{id}/folder",
        folder.status,
        &folder.body,
    );
    assert_eq!(folder.body["folder"], "Possible Heist (2021)");
    // An id no movie has.
    let missing = send(&app, "GET", "/api/v3/movie/999999/folder", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND, "{}", missing.body);

    // Parse: the movie found by title, its languages and formats.
    let parsed = send(
        &app,
        "GET",
        "/api/v3/parse?title=Possible.Heist.2021.1080p.BluRay.x264-GRP",
        None,
    )
    .await;
    assert_eq!(parsed.status, StatusCode::OK, "{}", parsed.body);
    spec.check("get", "/api/v3/parse", parsed.status, &parsed.body);
    assert_eq!(parsed.body["movie"]["id"], first_id);
    assert_eq!(
        parsed.body["parsedMovieInfo"]["movieTitles"],
        json!(["Possible Heist"])
    );
    assert_eq!(
        parsed.body["parsedMovieInfo"]["primaryMovieTitle"],
        "Possible Heist"
    );
    assert_eq!(parsed.body["parsedMovieInfo"]["year"], 2021);
    assert_eq!(parsed.body["parsedMovieInfo"]["releaseGroup"], "GRP");
    assert_eq!(
        parsed.body["parsedMovieInfo"]["quality"]["quality"]["name"],
        "Bluray-1080p"
    );
    assert_eq!(
        parsed.body["languages"],
        json!([{"id": 1, "name": "English"}])
    );
    assert_eq!(parsed.body["customFormatScore"], 0);
    let unknown = send(
        &app,
        "GET",
        "/api/v3/parse?title=Unknown.Film.1999.720p.WEB-DL-GRP",
        None,
    )
    .await;
    spec.check("get", "/api/v3/parse", unknown.status, &unknown.body);
    assert!(
        unknown.body.get("movie").is_none(),
        "a title naming no movie in the library parses without one: {}",
        unknown.body
    );
    assert_eq!(unknown.body["parsedMovieInfo"]["year"], 1999);
    let garbage = send(&app, "GET", "/api/v3/parse?title=x", None).await;
    assert_eq!(garbage.body, json!({"id": 0, "title": "x"}));

    // Custom filters, shared with v5, Radarr's statuses.
    let created = send(
        &app,
        "POST",
        "/api/v3/customfilter",
        Some(json!({"type": "movieIndex", "label": "Unmonitored",
                    "filters": [{"key": "monitored", "value": false, "type": "equal"}]})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/customfilter",
        created.status,
        &created.body,
    );
    let filter_id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/customfilter/{filter_id}").as_str())
    );
    let listed = send(&app, "GET", "/api/v3/customfilter", None).await;
    spec.check("get", "/api/v3/customfilter", listed.status, &listed.body);
    assert_eq!(listed.body[0]["type"], "movieIndex");
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/customfilter/{filter_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
}

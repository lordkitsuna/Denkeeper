//! Movie metadata consumers and the files they write.

use axum::http::StatusCode;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app, app_with_folders, command, movie_details};

/// Radarr's metadata consumers are the movies' own (D148).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_metadata_consumers_are_radarrs(pool: PgPool) {
    let app = app(pool.clone(), None);
    let spec: &Spec = &SPEC;
    let schema = send(&app, "GET", "/api/v3/metadata/schema", None).await;
    spec.check(
        "get",
        "/api/v3/metadata/schema",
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
        ["Emby (Legacy)", "Kodi (XBMC) / Emby", "Roksbox", "WDTV"]
    );
    let kodi = &schema.body[1];
    assert_eq!(
        kodi["infoLink"],
        "https://wiki.servarr.com/radarr/supported#xbmcmetadata"
    );
    let fields: Vec<(&str, &str)> = kodi["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| {
            (
                field["name"].as_str().unwrap(),
                field["section"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        fields,
        [
            ("movieMetadata", "metadata"),
            ("useMovieNfo", "metadata"),
            ("movieMetadataLanguage", "metadata"),
            ("movieMetadataURL", "metadata"),
            ("addCollectionName", "metadata"),
            ("movieImages", "image"),
        ]
    );
    let language = &kodi["fields"][2];
    assert_eq!(language["value"], 1);
    assert_eq!(
        language["selectOptions"][0],
        json!({"value": -2, "name": "Original", "order": 0, "dividerAfter": true})
    );

    let listed = send(&app, "GET", "/api/v3/metadata", None).await;
    spec.check("get", "/api/v3/metadata", listed.status, &listed.body);
    let consumers = listed.body.as_array().unwrap();
    assert_eq!(consumers.len(), 4, "Radarr's four, seeded");
    assert!(
        consumers.iter().all(|consumer| consumer["enable"] == false),
        "Radarr's four metadata consumers are seeded off: {}",
        listed.body
    );
    let emby = consumers
        .iter()
        .find(|consumer| consumer["implementation"] == "MediaBrowserMetadata")
        .unwrap();
    assert_eq!(
        emby["message"],
        json!({"message": "Media Browser metadata is deprecated, support will be removed completely in v6.",
               "type": "warning"})
    );
    let mut kodi = consumers
        .iter()
        .find(|consumer| consumer["implementation"] == "XbmcMetadata")
        .unwrap()
        .clone();
    assert!(
        kodi.get("message").is_none(),
        "a consumer with nothing to warn of has no message: {}",
        kodi
    );
    let kodi_id = kodi["id"].as_i64().unwrap();
    kodi["enable"] = json!(true);
    for field in kodi["fields"].as_array_mut().unwrap() {
        if field["name"] == "useMovieNfo" {
            field["value"] = json!(true);
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/metadata/{kodi_id}"),
        Some(kodi),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v3/metadata/{id}", saved.status, &saved.body);
    let shown = send(&app, "GET", &format!("/api/v3/metadata/{kodi_id}"), None).await;
    assert_eq!(shown.body["enable"], true);
    assert_eq!(shown.body["fields"][1]["value"], true);

    // The shows' consumers are apart: still off, with Sonarr's fields.
    let shows = send(&app, "GET", "/api/v5/metadata", None).await;
    let show_kodi = shows
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|consumer| consumer["implementation"] == "XbmcMetadata")
        .unwrap();
    assert_eq!(show_kodi["enable"], false);
    assert_eq!(show_kodi["fields"][0]["name"], "seriesMetadata");
    assert!(
        show_kodi["fields"][0].get("section").is_none(),
        "the series consumer's fields have no Radarr section: {}",
        show_kodi
    );
    let show_id = show_kodi["id"].as_i64().unwrap();
    let wrong = send(&app, "GET", &format!("/api/v3/metadata/{show_id}"), None).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
    let wrong = send(&app, "GET", &format!("/api/v5/metadata/{kodi_id}"), None).await;
    assert_eq!(wrong.status, StatusCode::NOT_FOUND);
}

/// The movies' Kodi consumer writes Radarr's NFO and images (D149).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn kodi_files_are_written_for_movies(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    let mut details = movie_details();
    details["credits"] = json!({
        "cast": [{"id": 930_001, "credit_id": "c-lead", "name": "Ada Example",
                  "character": "The Planner", "order": 0}],
        "crew": [{"id": 930_004, "credit_id": "c-director", "name": "Cy Example",
                  "department": "Directing", "job": "Director"}]
    });
    tmdb.serve(&format!("/movie/{MOVIE}"), details);
    for size in ["original", "w342", "w185"] {
        tmdb.serve(&format!("/t/p/{size}/poster.jpg"), json!("poster bytes"));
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
    let folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("Possible.Heist.2021.1080p.BluRay.x264-GRP.mkv"),
        vec![7_u8; 2048],
    )
    .unwrap();
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    let run = |name: &'static str, body: Value| {
        let registry = &registry;
        async move {
            registry
                .get(name)
                .unwrap()
                .start(command(name, body))
                .await
                .unwrap()
        }
    };
    let nfo = folder.join("Possible.Heist.2021.1080p.BluRay.x264-GRP.nfo");

    // Off: a refresh and its scan write nothing.
    run(
        "RefreshMovie",
        json!({"movieIds": [movie_id], "isNewMovie": true}),
    )
    .await;
    assert!(
        !nfo.exists() && !folder.join("poster.jpg").exists(),
        "with the consumer off, a refresh writes no NFO and no poster"
    );

    sqlx::query(
        "UPDATE metadata_consumers SET enable = true
         WHERE library = 'movies' AND implementation = 'XbmcMetadata'",
    )
    .execute(&pool)
    .await
    .unwrap();
    run("RescanMovie", json!({"movieId": movie_id})).await;
    let text = std::fs::read_to_string(&nfo).unwrap();
    assert!(text.contains("<title>Possible Heist</title>"), "{text}");
    assert!(text.contains("<director>Cy Example</director>"), "{text}");
    assert!(text.contains("<role>The Planner</role>"), "{text}");
    assert!(text.contains("<mpaa>PG-13</mpaa>"), "{text}");
    assert_eq!(
        std::fs::read(folder.join("poster.jpg")).unwrap(),
        br#""poster bytes""#,
        "the kept cover, copied"
    );
    let listed = send(
        &app,
        "GET",
        &format!("/api/v3/extrafile?movieId={movie_id}"),
        None,
    )
    .await;
    let metadata: Vec<&str> = listed
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|extra| extra["type"] == "metadata")
        .map(|extra| extra["relativePath"].as_str().unwrap())
        .collect();
    assert_eq!(
        metadata,
        [
            "Possible.Heist.2021.1080p.BluRay.x264-GRP.nfo",
            "poster.jpg"
        ],
        "{}",
        listed.body
    );

    // Unchanged: a second scan leaves the NFO as it is; a watched mark is
    // kept when it is rewritten.
    std::fs::write(
        &nfo,
        text.replace("<watched>false</watched>", "<watched>true</watched>"),
    )
    .unwrap();
    run("RescanMovie", json!({"movieId": movie_id})).await;
    assert!(
        std::fs::read_to_string(&nfo)
            .unwrap()
            .contains("<watched>true</watched>"),
        "same hash: not rewritten"
    );

    // A rename takes the NFO along.
    sqlx::query(
        "UPDATE movie_naming_config SET rename_movies = true,
                standard_movie_format = '{Movie Title}'",
    )
    .execute(&pool)
    .await
    .unwrap();
    run("RenameMovie", json!({"movieIds": [movie_id]})).await;
    let renamed = folder.join("Possible Heist.nfo");
    assert!(
        renamed.exists() && !nfo.exists(),
        "a rename moves the NFO to the movie's new name"
    );
    assert!(
        folder.join("Possible Heist.mkv").exists(),
        "a rename gives the movie's file its new name"
    );

    // Deleting the file recycles its NFO; the images stay.
    let file_id = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None)
        .await
        .body["movieFile"]["id"]
        .as_i64()
        .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/moviefile/{file_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert!(!renamed.exists(), "deleting the movie file deletes its NFO");
    assert!(
        folder.join("poster.jpg").exists(),
        "deleting the movie file keeps the movie's poster"
    );
}

/// Metadata files already in a movie folder are recorded as their
/// consumers'; Emby (Legacy) and WDTV write theirs (D150).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn existing_and_player_metadata_for_movies(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    for size in ["original", "w342", "w185"] {
        tmdb.serve(&format!("/t/p/{size}/poster.jpg"), json!("poster bytes"));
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
    let movie_id = added.body["id"].as_i64().unwrap();
    let folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let stem = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    std::fs::write(folder.join(format!("{stem}.mkv")), vec![7_u8; 2048]).unwrap();
    for (name, text) in [
        ("movie.nfo", "<movie><title>x</title></movie>"),
        ("clearlogo.png", "logo"),
        ("folder.jpg", "folder"),
        (&format!("{stem}.xml"), "<video><title>x</title></video>"),
        ("notes.nfo", "not Kodi's"),
    ] {
        std::fs::write(folder.join(name), text).unwrap();
    }
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    let run = |name: &'static str, body: Value| {
        let registry = &registry;
        async move {
            registry
                .get(name)
                .unwrap()
                .start(command(name, body))
                .await
                .unwrap()
        }
    };
    let rows = || async {
        sqlx::query_as::<_, (String, Option<String>, Option<String>, bool)>(
            "SELECT relative_path, consumer, metadata_type, movie_file_id IS NOT NULL
             FROM movie_extra_files WHERE kind = 'metadata' ORDER BY relative_path",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let row = |path: &str, consumer: &str, kind: &str, with_file: bool| {
        (
            path.to_owned(),
            Some(consumer.to_owned()),
            Some(kind.to_owned()),
            with_file,
        )
    };

    // Every consumer off: the files are found, nothing is written.
    run(
        "RefreshMovie",
        json!({"movieIds": [movie_id], "isNewMovie": true}),
    )
    .await;
    let xml = format!("{stem}.xml");
    assert_eq!(
        rows().await,
        [
            row(&xml, "RoksboxMetadata", "MovieMetadata", true),
            row("clearlogo.png", "XbmcMetadata", "MovieImage", false),
            row("folder.jpg", "WdtvMetadata", "MovieImage", false),
            row("movie.nfo", "XbmcMetadata", "MovieMetadata", true),
        ]
    );
    assert!(
        !folder.join("movie.xml").exists(),
        "with every consumer off, no Emby file is written"
    );

    sqlx::query(
        "UPDATE metadata_consumers SET enable = true
         WHERE library = 'movies'
           AND implementation IN ('MediaBrowserMetadata', 'WdtvMetadata')",
    )
    .execute(&pool)
    .await
    .unwrap();
    run("RescanMovie", json!({"movieId": movie_id})).await;
    let emby = std::fs::read_to_string(folder.join("movie.xml")).unwrap();
    assert!(emby.starts_with("<Movie>\n  <id>"), "{emby}");
    assert!(
        emby.contains("<LocalTitle>Possible Heist</LocalTitle>"),
        "{emby}"
    );
    let wdtv = std::fs::read_to_string(folder.join(&xml)).unwrap();
    assert!(
        wdtv.starts_with(&format!("<details>\n  <id>{movie_id}</id>")),
        "{wdtv}"
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("folder.jpg")).unwrap(),
        "folder",
        "an image there is left"
    );
    assert_eq!(
        rows().await,
        [
            row(&xml, "WdtvMetadata", "MovieMetadata", true),
            row("clearlogo.png", "XbmcMetadata", "MovieImage", false),
            row("folder.jpg", "WdtvMetadata", "MovieImage", false),
            row("movie.nfo", "XbmcMetadata", "MovieMetadata", true),
            row("movie.xml", "MediaBrowserMetadata", "MovieMetadata", true),
        ]
    );

    // A rename moves WDTV's file; Emby's `movie.xml` stays.
    sqlx::query(
        "UPDATE movie_naming_config SET rename_movies = true,
                standard_movie_format = '{Movie Title}'",
    )
    .execute(&pool)
    .await
    .unwrap();
    run("RenameMovie", json!({"movieIds": [movie_id]})).await;
    assert!(
        folder.join("Possible Heist.xml").exists(),
        "a rename moves WDTV's file to the movie's new name"
    );
    assert!(
        !folder.join(&xml).exists(),
        "WDTV's file leaves nothing under its old name"
    );
    assert!(
        folder.join("movie.xml").exists(),
        "Emby's movie.xml keeps its fixed name through a rename"
    );
}

/// D206 for movies: the NFO kept under its old name by a rename (a file
/// no row knows holds the new one) stays there with its row through the
/// next scan, which neither moves it over that file nor writes there
/// (Radarr's `ProcessMovieMetadata` moves without overwriting).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_nfo_never_takes_a_new_name_another_file_holds(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    for size in ["original", "w342", "w185"] {
        tmdb.serve(&format!("/t/p/{size}/poster.jpg"), json!("poster bytes"));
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
    let folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("Possible.Heist.2021.1080p.BluRay.x264-GRP.mkv"),
        vec![7_u8; 2048],
    )
    .unwrap();
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    let run = |name: &'static str, body: Value| {
        let registry = &registry;
        async move {
            registry
                .get(name)
                .unwrap()
                .start(command(name, body))
                .await
                .unwrap()
        }
    };
    let read = |relative: &str| {
        std::fs::read_to_string(folder.join(relative))
            .unwrap_or_else(|error| panic!("{relative}: {error}"))
    };
    let recorded = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT relative_path FROM movie_extra_files WHERE metadata_type = 'MovieMetadata'",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    run(
        "RefreshMovie",
        json!({"movieIds": [movie_id], "isNewMovie": true}),
    )
    .await;
    sqlx::query(
        "UPDATE metadata_consumers SET enable = true
         WHERE library = 'movies' AND implementation = 'XbmcMetadata'",
    )
    .execute(&pool)
    .await
    .unwrap();
    run("RescanMovie", json!({"movieId": movie_id})).await;
    let (old, new) = (
        "Possible.Heist.2021.1080p.BluRay.x264-GRP.nfo",
        "Possible Heist.nfo",
    );
    assert!(
        read(old).contains("<title>Possible Heist</title>"),
        "the scan writes the NFO under the movie file's name: {}",
        read(old)
    );
    assert_eq!(recorded().await, [old]);

    std::fs::write(folder.join(new), b"mine").unwrap();
    sqlx::query(
        "UPDATE movie_naming_config SET rename_movies = true,
                standard_movie_format = '{Movie Title}'",
    )
    .execute(&pool)
    .await
    .unwrap();
    run("RenameMovie", json!({"movieIds": [movie_id]})).await;
    assert!(
        folder.join("Possible Heist.mkv").exists(),
        "a rename gives the movie's file its new name"
    );
    assert_eq!(recorded().await, [old], "the rename leaves the NFO's row");

    run("RescanMovie", json!({"movieId": movie_id})).await;
    assert_eq!(
        read(new),
        "mine",
        "the file at the NFO's new name is neither replaced nor written over"
    );
    assert!(
        read(old).contains("<title>Possible Heist</title>"),
        "the NFO stays under its old name: {}",
        read(old)
    );
    assert_eq!(
        recorded().await,
        [old],
        "the NFO's row stays on its old name"
    );
}

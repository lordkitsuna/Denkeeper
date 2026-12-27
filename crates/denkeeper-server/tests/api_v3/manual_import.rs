//! Movies imported by hand.

use axum::http::StatusCode;
use denkeeper_db::movies::MovieHistoryEvent;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app_with_folders, command, movie_details};

/// Radarr's manual import: a folder listed and judged, an item judged
/// again, files imported by `ManualImport` and `DownloadedMoviesScan`,
/// and a file already in the movie folder recorded in place (D151).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movies_are_imported_by_hand(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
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
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    let movie_id = added.body["id"].as_i64().unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    sqlx::query(
        "UPDATE movie_naming_config SET rename_movies = true,
                standard_movie_format = '{Movie Title}'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    let run = |name: &'static str, body: Value| {
        let registry = &registry;
        async move { registry.get(name).unwrap().start(command(name, body)).await }
    };

    let downloads = tempfile::tempdir().unwrap();
    let release = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    let folder = downloads.path().join(release);
    std::fs::create_dir_all(&folder).unwrap();
    let video = folder.join(format!("{release}.mkv"));
    std::fs::write(&video, vec![1_u8; 4096]).unwrap();
    std::fs::write(folder.join(format!("{release}.sample.mkv")), vec![1_u8; 64]).unwrap();
    let stray = downloads.path().join("Unrelated.Film.1999.720p.mkv");
    std::fs::write(&stray, vec![1_u8; 512]).unwrap();

    // The folder: the movie's folder judged for it, the stray unknown.
    let listed = send(
        &app,
        "GET",
        &format!("/api/v3/manualimport?folder={}", downloads.path().display()),
        None,
    )
    .await;
    spec.check("get", "/api/v3/manualimport", listed.status, &listed.body);
    let items = listed.body.as_array().unwrap();
    let item = |name: &str| {
        items
            .iter()
            .find(|item| item["relativePath"].as_str().unwrap().ends_with(name))
            .unwrap_or_else(|| panic!("{name} in {}", listed.body))
    };
    let main = item(&format!("{release}.mkv"));
    assert_eq!(main["movie"]["id"], movie_id, "{main}");
    assert_eq!(main["folderName"], release);
    assert_eq!(main["quality"]["quality"]["name"], "Bluray-1080p");
    assert_eq!(main["rejections"], json!([]), "{main}");
    assert!(
        main["qualityWeight"].as_i64().unwrap() > 0,
        "the release's quality has a weight to rank by: {}",
        main
    );
    assert_eq!(
        item("sample.mkv")["rejections"],
        json!([{"reason": "Sample", "type": "permanent"}])
    );
    let unknown = item("Unrelated.Film.1999.720p.mkv");
    assert!(unknown.get("movie").is_none(), "{unknown}");
    assert_eq!(
        unknown["rejections"],
        json!([{"reason": "Unknown Movie", "type": "permanent"}])
    );

    // The stray judged again for the movie: its quality read, the movie's
    // language.
    let stray_path = stray.display().to_string();
    let again = send(
        &app,
        "POST",
        "/api/v3/manualimport",
        Some(json!([{"id": 1, "path": stray_path, "movieId": movie_id,
                     "quality": {"quality": {"id": 0}}, "languages": [{"id": 0}]}])),
    )
    .await;
    spec.check("post", "/api/v3/manualimport", again.status, &again.body);
    assert_eq!(again.body[0]["movie"]["id"], movie_id, "{}", again.body);
    assert_eq!(again.body[0]["quality"]["quality"]["name"], "WEBDL-720p");
    assert_eq!(
        again.body[0]["languages"],
        json!([{"id": 1, "name": "English"}])
    );
    let none = send(&app, "POST", "/api/v3/manualimport", Some(json!([]))).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let missing = send(
        &app,
        "POST",
        "/api/v3/manualimport",
        Some(json!([{"path": stray_path, "movieId": 99_999}])),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // `ManualImport` copies the pick in at the quality chosen.
    run(
        "ManualImport",
        json!({"files": [{"path": video.display().to_string(), "folderName": release,
                          "movieId": movie_id, "releaseGroup": "GRP",
                          "quality": {"quality": {"id": 6}, "revision": {"version": 1}},
                          "languages": [{"id": 1}]}],
               "importMode": "copy"}),
    )
    .await
    .unwrap();
    assert!(video.exists(), "copied, not moved");
    let imported = movie_folder.join("Possible Heist.mkv");
    assert!(imported.exists(), "the copy is placed in the movie folder");
    let files = send(
        &app,
        "GET",
        &format!("/api/v3/moviefile?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(files.body[0]["quality"]["quality"]["name"], "Bluray-720p");
    assert_eq!(files.body[0]["releaseGroup"], "GRP");
    assert_eq!(
        files.body[0]["originalFilePath"],
        format!("{release}/{release}.mkv"),
        "from the grandparent folder"
    );
    let history = sqlx::query_scalar::<_, String>(
        "SELECT event_type::text FROM movie_history WHERE movie_id = $1 ORDER BY id",
    )
    .bind(i32::try_from(movie_id).unwrap())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(history, ["downloadFolderImported"]);

    // The movie's own listing: its file and another video beside it.
    let other = movie_folder.join("Possible Heist (Alternate Cut).mkv");
    std::fs::write(&other, vec![2_u8; 1024]).unwrap();
    let own = send(
        &app,
        "GET",
        &format!("/api/v3/manualimport?movieId={movie_id}"),
        None,
    )
    .await;
    spec.check("get", "/api/v3/manualimport", own.status, &own.body);
    let own = own.body.as_array().unwrap();
    assert_eq!(own.len(), 2, "{own:?}");
    assert_eq!(own[0]["relativePath"], "Possible Heist.mkv");
    assert!(
        own[0]["movieFileId"].as_i64().is_some(),
        "the movie's own file is listed with its movie file id: {:?}",
        own
    );
    assert!(
        own[1].get("movieFileId").is_none(),
        "another video beside the movie's file has no movie file id: {:?}",
        own
    );
    let unknown_movie = send(&app, "GET", "/api/v3/manualimport?movieId=99999", None).await;
    assert_eq!(unknown_movie.status, StatusCode::NOT_FOUND);

    // A file already in the folder is recorded where it is.
    run(
        "ManualImport",
        json!({"files": [{"path": other.display().to_string(), "movieId": movie_id,
                          "quality": {"quality": {"id": 7}}}]}),
    )
    .await
    .unwrap();
    assert!(other.exists() && imported.exists(), "nothing moved");
    let files = send(
        &app,
        "GET",
        &format!("/api/v3/moviefile?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(
        files.body[0]["relativePath"],
        "Possible Heist (Alternate Cut).mkv"
    );
    let reasons = sqlx::query_scalar::<_, String>(
        "SELECT data->>'reason' FROM movie_history
         WHERE movie_id = $1 AND event_type = 'movieFileDeleted'",
    )
    .bind(i32::try_from(movie_id).unwrap())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(reasons, ["ManualOverride"]);

    // `DownloadedMoviesScan` moves a better release in and removes its
    // folder.
    let proper = "Possible.Heist.2021.2160p.BluRay.x265-GRP2";
    let second = downloads.path().join(proper);
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join(format!("{proper}.mkv")), vec![3_u8; 8192]).unwrap();
    let file_id = files.body[0]["id"].as_i64().unwrap();
    send(
        &app,
        "DELETE",
        &format!("/api/v3/moviefile/{file_id}"),
        None,
    )
    .await;
    // The file the in-place record replaced is left untracked; a release
    // can't take its name while it is there.
    std::fs::remove_file(&imported).unwrap();
    let message = run(
        "DownloadedMoviesScan",
        json!({"path": second.display().to_string(), "importMode": "move"}),
    )
    .await
    .unwrap();
    assert!(
        message.unwrap().starts_with("Manually imported 1 files"),
        "a scan of a download folder imports its file"
    );
    assert!(!second.exists(), "the emptied download folder is gone");
    assert!(
        movie_folder.join("Possible Heist.mkv").exists(),
        "the scan places the file in the movie folder"
    );
    assert!(
        run("DownloadedMoviesScan", json!({"path": "/nowhere/at/all"}))
            .await
            .is_err(),
        "a scan of a path that doesn't exist fails"
    );

    // D192: manual import and a movie's extra versions. A file named for
    // a version isn't listed as one of the movie's own, nor recorded as
    // its main file.
    let movie = i32::try_from(movie_id).unwrap();
    let any_profile: i32 =
        sqlx::query_scalar("SELECT id FROM movie_quality_profiles ORDER BY id LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    denkeeper_db::movies::add_movie_version(&pool, movie, "4K", any_profile, true)
        .await
        .unwrap();
    let four_k = movie_folder.join("Possible Heist - 4K.mkv");
    std::fs::write(&four_k, vec![4_u8; 2048]).unwrap();
    let own = send(
        &app,
        "GET",
        &format!("/api/v3/manualimport?movieId={movie_id}"),
        None,
    )
    .await;
    assert!(
        own.body
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["relativePath"] != "Possible Heist - 4K.mkv"),
        "{}",
        own.body
    );
    let main_file = denkeeper_db::movies::movie_files(&pool, Some(&[movie]), None)
        .await
        .unwrap();
    assert_eq!(main_file.len(), 1);
    assert!(
        run(
            "ManualImport",
            json!({"files": [{"path": four_k.display().to_string(), "movieId": movie_id,
                              "quality": {"quality": {"id": 7}}}]}),
        )
        .await
        .is_err(),
        "a version's file isn't the main one"
    );
    assert_eq!(
        denkeeper_db::movies::movie_files(&pool, Some(&[movie]), None)
            .await
            .unwrap(),
        main_file
    );

    // A download grabbed for a version goes to the version's own file,
    // judged by the version and named with its ending, when a client's
    // script asks for it (DownloadedMoviesScan with its id) as when the
    // queue imports it; the main file stays.
    let remux = denkeeper_db::movies::add_movie_version(&pool, movie, "Remux", any_profile, true)
        .await
        .unwrap();
    let nzb_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": downloads.path().display().to_string()});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let versioned = "Possible.Heist.2021.1080p.BluRay.x264-VER";
    let version_folder = downloads.path().join(versioned);
    std::fs::create_dir_all(&version_folder).unwrap();
    std::fs::write(
        version_folder.join(format!("{versioned}.mkv")),
        vec![5_u8; 4096],
    )
    .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let tracked = denkeeper_db::downloads::record_movie_grab(
        &mut connection,
        &denkeeper_db::downloads::MovieGrab {
            download_client_id: client_id,
            download_id: "remux-dl".to_owned(),
            protocol: denkeeper_profiles::DownloadProtocol::Usenet,
            title: versioned.to_owned(),
            indexer: "Usenet films".to_owned(),
            movie_id: movie,
        },
    )
    .await
    .unwrap();
    denkeeper_db::movies::link_download_version(&mut connection, tracked, Some(remux))
        .await
        .unwrap();
    drop(connection);
    let message = run(
        "DownloadedMoviesScan",
        json!({"path": version_folder.display().to_string(), "downloadClientId": "remux-dl",
               "importMode": "copy"}),
    )
    .await
    .unwrap();
    assert!(
        message
            .as_deref()
            .is_some_and(|message| message.starts_with("Manually imported 1 files")),
        "{message:?}"
    );
    let version_files = denkeeper_db::movies::movie_version_files(&pool, &[movie])
        .await
        .unwrap();
    assert_eq!(version_files.len(), 1, "{version_files:?}");
    assert_eq!(version_files[0].version_id, remux);
    assert_eq!(
        version_files[0].file.relative_path,
        "Possible Heist - Remux.mkv"
    );
    assert!(
        movie_folder.join("Possible Heist - Remux.mkv").exists(),
        "the version's file is placed in the movie folder under its suffixed name"
    );
    assert_eq!(
        denkeeper_db::movies::movie_files(&pool, Some(&[movie]), None)
            .await
            .unwrap(),
        main_file,
        "the main file as it was"
    );
    assert_eq!(
        denkeeper_db::movies::movie_version_history(&pool, remux)
            .await
            .unwrap()
            .iter()
            .filter(|row| row.event_type == MovieHistoryEvent::DownloadFolderImported)
            .count(),
        1,
        "the version's history"
    );
    // One path is one version's file: the main's can't take the
    // version's (migration 125).
    let doubled = sqlx::query("UPDATE movie_files SET relative_path = $1 WHERE movie_id = $2")
        .bind("Possible Heist - Remux.mkv")
        .bind(movie)
        .execute(&pool)
        .await;
    assert!(doubled.is_err(), "{doubled:?}");
}

/// `DownloadedMoviesScan` of a folder many releases share moves the
/// movie's file out of its release's folder but leaves the shared folder
/// and what else is in it: only a folder whose own name gives the movie,
/// or the named download's output folder, goes (Radarr's
/// `ProcessFolder` imports nothing from a folder whose name gives none).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_shared_downloads_folder_stays_after_a_movie_scan(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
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
    let registry = denkeeper_server::commands::registry(
        pool.clone(),
        Some(client),
        None,
        server_folders.cloned(),
    );
    let downloads = tempfile::tempdir().unwrap();
    let release = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    let folder = downloads.path().join(release);
    std::fs::create_dir_all(&folder).unwrap();
    let video = folder.join(format!("{release}.mkv"));
    std::fs::write(&video, vec![1_u8; 4096]).unwrap();
    let notes = downloads.path().join("notes.txt");
    std::fs::write(&notes, b"mine").unwrap();

    let message = registry
        .get("DownloadedMoviesScan")
        .unwrap()
        .start(command(
            "DownloadedMoviesScan",
            json!({"path": downloads.path().display().to_string(), "importMode": "move"}),
        ))
        .await
        .unwrap();
    assert!(
        message
            .as_deref()
            .is_some_and(|message| message.starts_with("Manually imported 1 files")),
        "{message:?}"
    );
    assert!(!video.exists(), "the movie's file is moved");
    assert!(
        notes.is_file(),
        "the shared folder stays with what else is in it"
    );
}

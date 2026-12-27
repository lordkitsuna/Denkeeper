//! Finished movie downloads imported, upgrades, grabs again and lost
//! downloads.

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

/// Radarr's completed download handling (D142): a finished download's
/// movie file is named by the naming settings and moved in; a better one
/// replaces it, a worse one is skipped and its download waits for
/// removal, shown blocked, until it is removed (Denkeeper's own; Radarr
/// marks it imported).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn finished_movie_downloads_are_imported(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app_with_folders(pool.clone(), Some(tmdb_client(&tmdb)), &server_folders);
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
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    sqlx::query("UPDATE movie_naming_config SET rename_movies = true")
        .execute(&pool)
        .await
        .unwrap();

    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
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
    // Extras come in with the movie file (D146).
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["importExtraFiles"] = json!(true);
    settings["extraFileExtensions"] = json!("srt, nfo");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let extras = |movie_id: i64| {
        let app = app.clone();
        async move {
            let listed = send(
                &app,
                "GET",
                &format!("/api/v3/extrafile?movieId={movie_id}"),
                None,
            )
            .await;
            SPEC.check("get", "/api/v3/extrafile", listed.status, &listed.body);
            listed.body
        }
    };
    // A download in the watch folder, tracked by the poll, then finished.
    let finish = |title: &'static str| {
        let pool = pool.clone();
        let server_folders = server_folders.cloned();
        let folder = watch_folder.path().join(title);
        async move {
            std::fs::create_dir_all(folder.join("Sample")).unwrap();
            std::fs::write(folder.join(format!("{title}.mkv")), vec![7_u8; 2048]).unwrap();
            std::fs::write(folder.join("Sample").join("sample.mkv"), b"s").unwrap();
            denkeeper_server::downloads::monitor::refresh_monitored_downloads(
                &pool,
                &server_folders,
            )
            .await
            .unwrap();
            let (tracked_id, download_id): (i32, String) = sqlx::query_as(
                "UPDATE tracked_downloads SET state = 'importPending' WHERE title = $1
                 RETURNING id, download_id",
            )
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap();
            (tracked_id, download_id, folder)
        }
    };
    let state = |tracked_id: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT state FROM tracked_downloads WHERE id = $1")
                .bind(tracked_id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };

    let web = "Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-GRP";
    let (tracked_id, download_id, folder) = finish(web).await;
    std::fs::write(folder.join(format!("{web}.en.srt")), b"subtitle").unwrap();
    std::fs::write(folder.join(format!("{web}.nfo")), b"nfo").unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::NewMovieHistory {
        movie_id: i32::try_from(movie_id).unwrap(),
        event_type: MovieHistoryEvent::Grabbed,
        quality_id: 3,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        source_title: web.to_owned(),
        download_id: Some(download_id.clone()),
        languages: vec![1],
        data: json!({"indexer": "Usenet films", "indexerFlags": "G_Freeleech"}),
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    // D181: a database error on one download is shown on it and tried
    // again at the next poll, not the whole poll's failure.
    for statement in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'refused for the test'; END $$",
        "CREATE TRIGGER refuse BEFORE INSERT ON movie_files \
         FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    let imported = denkeeper_server::import::movie_import_download::process_movie_imports(
        &pool,
        &server_folders,
        client_id,
    )
    .await
    .unwrap();
    assert_eq!(imported, 0);
    assert_eq!(state(tracked_id).await, "importPending");
    let shown: String =
        sqlx::query_scalar("SELECT status_messages::text FROM tracked_downloads WHERE id = $1")
            .bind(tracked_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(shown.contains("Import failed"), "{shown}");
    assert!(folder.join(format!("{web}.mkv")).exists(), "left in place");
    sqlx::query("DROP TRIGGER refuse ON movie_files")
        .execute(&pool)
        .await
        .unwrap();

    let imported = denkeeper_server::import::movie_import_download::process_movie_imports(
        &pool,
        &server_folders,
        client_id,
    )
    .await
    .unwrap();
    assert_eq!(imported, 1);
    assert_eq!(state(tracked_id).await, "imported");
    let first = movie_folder.join("Possible Heist (2021) WEBDL-1080p.mkv");
    assert!(first.exists(), "{}", first.display());
    assert!(
        !folder.join(format!("{web}.mkv")).exists(),
        "a usenet download's file is moved"
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["hasFile"], true, "{}", shown.body);
    let file = &shown.body["movieFile"];
    assert_eq!(file["quality"]["quality"]["name"], "WEBDL-1080p");
    assert_eq!(
        file["relativePath"],
        "Possible Heist (2021) WEBDL-1080p.mkv"
    );
    assert_eq!(file["sceneName"], web);
    assert_eq!(file["releaseGroup"], "GRP");
    assert_eq!(file["indexerFlags"], 1);
    assert_eq!(file["originalFilePath"], format!("{web}/{web}.mkv"));
    // The grab's indexer is kept on the file (D191).
    let indexer: Option<String> = sqlx::query_scalar("SELECT indexer FROM movie_files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(indexer.as_deref(), Some("Usenet films"));
    let history: (String, Value) = sqlx::query_as(
        "SELECT source_title, data FROM movie_history
         WHERE event_type = 'downloadFolderImported'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(history.0, web);
    assert_eq!(history.1["importedPath"], first.to_string_lossy().as_ref());
    assert_eq!(history.1["downloadClientName"], "Film drop");
    assert_eq!(history.1["indexerFlags"], "G_Freeleech");
    let files: Vec<(String, String, Option<i32>)> = sqlx::query_as(
        "SELECT relative_path, state, movie_file_id FROM download_files
         WHERE tracked_download_id = $1",
    )
    .bind(tracked_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        files.len(),
        1,
        "the sample's folder isn't listed: {files:?}"
    );
    assert_eq!(files[0].1, "imported");
    assert_eq!(
        files[0].2.map(i64::from),
        file["id"].as_i64(),
        "the download's file row names the movie file"
    );
    let listed = extras(movie_id).await;
    assert_eq!(
        listed,
        json!([{"id": listed[0]["id"], "movieId": movie_id, "movieFileId": file["id"],
                "relativePath": "Possible Heist (2021) WEBDL-1080p.en.srt",
                "extension": ".srt", "languageTags": [], "type": "subtitle"},
               {"id": listed[1]["id"], "movieId": movie_id, "movieFileId": file["id"],
                "relativePath": "Possible Heist (2021) WEBDL-1080p.nfo",
                "extension": ".nfo", "type": "other"}])
    );
    assert!(
        movie_folder
            .join("Possible Heist (2021) WEBDL-1080p.en.srt")
            .exists(),
        "the subtitle is placed beside the movie under its new name"
    );

    // A Bluray replaces it: the old file's record goes with an Upgrade.
    let bluray = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    let (tracked_id, _, folder) = finish(bluray).await;
    std::fs::write(folder.join(format!("{bluray}.en.forced.srt")), b"forced").unwrap();
    denkeeper_server::import::movie_import_download::process_movie_imports(
        &pool,
        &server_folders,
        client_id,
    )
    .await
    .unwrap();
    assert_eq!(state(tracked_id).await, "imported");
    assert!(!first.exists(), "the replaced file is gone");
    assert!(
        movie_folder
            .join("Possible Heist (2021) Bluray-1080p.mkv")
            .exists(),
        "the better file is placed in the movie folder"
    );
    let deleted: String = sqlx::query_scalar(
        "SELECT data->>'reason' FROM movie_history WHERE event_type = 'movieFileDeleted'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(deleted, "Upgrade");
    assert!(
        !movie_folder
            .join("Possible Heist (2021) WEBDL-1080p.en.srt")
            .exists(),
        "the replaced file's extras go with it"
    );
    let listed = extras(movie_id).await;
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(
        listed[0]["relativePath"],
        "Possible Heist (2021) Bluray-1080p.en.forced.srt"
    );
    assert_eq!(listed[0]["languageTags"], json!(["forced"]));

    // A worse one is skipped: nothing of it imported, the download waits
    // for removal, shown blocked with the reason.
    let worse = "Possible.Heist.2021.1080p.HDTV.x264-GRP";
    let (tracked_id, _, folder) = finish(worse).await;
    denkeeper_server::import::movie_import_download::process_movie_imports(
        &pool,
        &server_folders,
        client_id,
    )
    .await
    .unwrap();
    assert_eq!(state(tracked_id).await, "awaitingRemoval");
    assert!(folder.join(format!("{worse}.mkv")).exists(), "left alone");
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    SPEC.check("get", "/api/v3/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    let item = &queue.body["records"][0];
    assert_eq!(item["trackedDownloadState"], "importBlocked", "{item}");
    assert_eq!(item["trackedDownloadStatus"], "warning", "{item}");
    assert_eq!(
        item["statusMessages"][1]["messages"],
        json!([
            "Not an upgrade for existing movie file. Existing quality: Bluray-1080p. New Quality HDTV-1080p."
        ]),
        "{item}"
    );
    let reasons: Vec<String> =
        sqlx::query_scalar("SELECT reasons FROM download_files WHERE tracked_download_id = $1")
            .bind(tracked_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        reasons,
        [
            "Not an upgrade for existing movie file. Existing quality: Bluray-1080p. New Quality HDTV-1080p."
        ]
    );
    // Removed now, with its data: a blackhole item goes with its folder.
    assert_eq!(
        denkeeper_server::downloads::awaiting_removal::remove_now(
            &pool,
            tracked_id,
            denkeeper_download::RemoveData::Delete,
        )
        .await
        .unwrap(),
        denkeeper_server::downloads::awaiting_removal::WaitingActionOutcome::Done
    );
    assert!(!folder.exists(), "removed with its data");
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);

    // Renaming (D143): a new format, previewed, then each command.
    let spec: &Spec = &SPEC;
    sqlx::query(
        "UPDATE movie_naming_config SET standard_movie_format = '{Movie Title} [{Quality Title}]'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let none = send(&app, "GET", "/api/v3/rename", None).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let previews = send(
        &app,
        "GET",
        &format!("/api/v3/rename?movieId={movie_id}&movieId=999"),
        None,
    )
    .await;
    spec.check("get", "/api/v3/rename", previews.status, &previews.body);
    let file_id = previews.body[0]["movieFileId"].as_i64().unwrap();
    assert_eq!(
        previews.body,
        json!([{"id": 0, "movieId": movie_id, "movieFileId": file_id,
                "existingPath": "Possible Heist (2021) Bluray-1080p.mkv",
                "newPath": "Possible Heist [Bluray-1080p].mkv"}])
    );
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let message = registry
        .get("RenameFiles")
        .unwrap()
        .start(command(
            "RenameFiles",
            json!({"movieId": movie_id, "files": [file_id]}),
        ))
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("1 selected movie files renamed for Possible Heist")
    );
    assert!(
        movie_folder
            .join("Possible Heist [Bluray-1080p].mkv")
            .exists(),
        "renaming the selected file gives it the new format's name"
    );
    assert!(
        movie_folder
            .join("Possible Heist [Bluray-1080p].en.forced.srt")
            .exists(),
        "the extras follow a rename"
    );
    let renamed: (String, Value) = sqlx::query_as(
        "SELECT source_title, data FROM movie_history WHERE event_type = 'movieFileRenamed'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        renamed.1["relativePath"], "Possible Heist [Bluray-1080p].mkv",
        "{renamed:?}"
    );
    assert_eq!(
        renamed.1["sourceRelativePath"],
        "Possible Heist (2021) Bluray-1080p.mkv"
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(
        shown.body["movieFile"]["relativePath"],
        "Possible Heist [Bluray-1080p].mkv"
    );
    sqlx::query("UPDATE movie_naming_config SET standard_movie_format = '{Movie.Title}'")
        .execute(&pool)
        .await
        .unwrap();
    let message = registry
        .get("RenameMovie")
        .unwrap()
        .start(command("RenameMovie", json!({"movieIds": [movie_id]})))
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("1 movie files renamed for Possible Heist")
    );
    assert!(
        movie_folder.join("Possible.Heist.mkv").exists(),
        "renaming the whole movie gives its file the new format's name"
    );
    assert_eq!(
        extras(movie_id).await[0]["relativePath"],
        "Possible.Heist.en.forced.srt"
    );
    let previews = send(
        &app,
        "GET",
        &format!("/api/v3/rename?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(previews.body, json!([]), "nothing left to rename");

    // RescanMovie (D144): a size change is recorded, a vanished file's
    // record goes, and a file put in the folder by hand becomes the movie's.
    let rescan = |body: Value| {
        let registry = &registry;
        async move {
            registry
                .get("RescanMovie")
                .unwrap()
                .start(command("RescanMovie", body))
                .await
                .unwrap()
        }
    };
    std::fs::write(movie_folder.join("Possible.Heist.mkv"), vec![7_u8; 4096]).unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 0 removed")
    );
    let size: i64 = sqlx::query_scalar("SELECT size FROM movie_files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(size, 4096);
    std::fs::remove_file(movie_folder.join("Possible.Heist.mkv")).unwrap();
    assert_eq!(
        rescan(json!({})).await.as_deref(),
        Some("0 file(s) found, 1 removed")
    );
    let missing: String = sqlx::query_scalar(
        "SELECT data->>'reason' FROM movie_history WHERE event_type = 'movieFileDeleted'
         ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, "MissingFromDisk");
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["hasFile"], false, "{}", shown.body);
    // Radarr's `ExtraFileService` on `MovieFileDeletedEvent`: the gone
    // file's subtitle goes with it (no recycle bin: deleted).
    let subtitle = movie_folder.join("Possible.Heist.en.forced.srt");
    assert!(
        !subtitle.exists(),
        "the missing file's extra is recycled with it"
    );
    // One put back by hand, to be found beside the next file.
    std::fs::write(&subtitle, b"forced").unwrap();
    let by_hand = movie_folder.join("Possible.Heist.2021.720p.BluRay.x264-HAND.mkv");
    std::fs::write(&by_hand, vec![7_u8; 1024]).unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("1 file(s) found, 0 removed")
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    let file = &shown.body["movieFile"];
    assert_eq!(file["quality"]["quality"]["name"], "Bluray-720p", "{file}");
    assert_eq!(
        file["relativePath"],
        "Possible.Heist.2021.720p.BluRay.x264-HAND.mkv"
    );
    assert_eq!(file["releaseGroup"], "HAND");
    // The scan gives the found file the subtitles beside it (D146).
    let listed = extras(movie_id).await;
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed[0]["relativePath"], "Possible.Heist.en.forced.srt");
    assert_eq!(listed[0]["movieFileId"], file["id"]);
    assert!(by_hand.exists(), "a file found in place stays put");
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 0 removed"),
        "known now"
    );
    // D182: a second copy as good isn't recorded (the movie has one
    // file); the scan of every movie goes on. A better one replaces the
    // record, and the old file stays on disk.
    let twin = movie_folder.join("Possible.Heist.2021.720p.BluRay.x264-TWIN.mkv");
    std::fs::write(&twin, vec![7_u8; 2048]).unwrap();
    assert_eq!(
        rescan(json!({})).await.as_deref(),
        Some("0 file(s) found, 0 removed"),
        "the recorded one kept"
    );
    let better = movie_folder.join("Possible.Heist.2021.1080p.BluRay.x264-BIG.mkv");
    std::fs::write(&better, vec![7_u8; 1024]).unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("1 file(s) found, 0 removed")
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(
        shown.body["movieFile"]["relativePath"], "Possible.Heist.2021.1080p.BluRay.x264-BIG.mkv",
        "{}",
        shown.body
    );
    let replaced: String = sqlx::query_scalar(
        "SELECT data->>'reason' FROM movie_history WHERE event_type = 'movieFileDeleted'
         ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(replaced, "ManualOverride");
    assert!(by_hand.exists() && twin.exists(), "files stay put");
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 0 removed"),
        "settled"
    );
    // D186: a file named for one of the movie's versions is never taken
    // as the main file, better or not; without the version it would be.
    let extra = movie_folder.join("Possible.Heist.2021.1080p.BluRay.PROPER.x264-BIG - Extra.mkv");
    std::fs::write(&extra, vec![7_u8; 1024]).unwrap();
    let version = denkeeper_db::movies::add_movie_version(
        &pool,
        i32::try_from(movie_id).unwrap(),
        "extra",
        1,
        true,
    )
    .await
    .unwrap();
    let main_kept = denkeeper_db::movies::movie_files(&pool, None, None)
        .await
        .unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("1 file(s) found, 0 removed"),
        "found as the version's file (20c2)"
    );
    assert_eq!(
        denkeeper_db::movies::movie_files(&pool, None, None)
            .await
            .unwrap(),
        main_kept,
        "not the main's"
    );
    assert_eq!(
        denkeeper_db::movies::delete_movie_version(
            &pool,
            i32::try_from(movie_id).unwrap(),
            version
        )
        .await
        .unwrap(),
        denkeeper_db::movies::MovieVersionDeletion::Deleted
    );
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("1 file(s) found, 0 removed"),
        "with the version gone, the better file is the movie's"
    );
    std::fs::remove_file(&extra).unwrap();
    std::fs::remove_file(&twin).unwrap();
    std::fs::remove_file(&better).unwrap();
    // D186: a download grabbed for a version is imported into the
    // version's own file, named with the version's ending, beside the
    // main one; scans keep it, and drop its record once it's gone.
    rescan(json!({"movieId": movie_id})).await;
    rescan(json!({"movieId": movie_id})).await;
    let main_before = denkeeper_db::movies::movie_files(&pool, None, None)
        .await
        .unwrap();
    let version = denkeeper_db::movies::add_movie_version(
        &pool,
        i32::try_from(movie_id).unwrap(),
        "Extra Cut",
        1,
        true,
    )
    .await
    .unwrap();
    let versioned = "Possible.Heist.2021.720p.BluRay.x264-VER";
    let (version_download, _, version_folder) = finish(versioned).await;
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::link_download_version(&mut connection, version_download, Some(version))
        .await
        .unwrap();
    drop(connection);
    assert_eq!(
        denkeeper_server::import::movie_import_download::process_movie_imports(
            &pool,
            &server_folders,
            client_id
        )
        .await
        .unwrap(),
        1
    );
    assert_eq!(state(version_download).await, "imported");
    let version_files =
        denkeeper_db::movies::movie_version_files(&pool, &[i32::try_from(movie_id).unwrap()])
            .await
            .unwrap();
    assert_eq!(version_files.len(), 1);
    assert_eq!(version_files[0].version_id, version);
    let version_path = movie_folder.join(&version_files[0].file.relative_path);
    assert!(
        version_files[0]
            .file
            .relative_path
            .ends_with(" - Extra Cut.mkv")
            && version_path.exists(),
        "{}",
        version_files[0].file.relative_path
    );
    assert!(
        !version_folder.join(format!("{versioned}.mkv")).exists(),
        "the version's download is moved out of its folder"
    );
    assert_eq!(
        denkeeper_db::movies::movie_files(&pool, None, None)
            .await
            .unwrap(),
        main_before,
        "the main file as it was"
    );
    let imported_rows: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM movie_history WHERE event_type = 'downloadFolderImported'
         AND source_title = $1",
    )
    .bind(versioned)
    .fetch_all(&pool)
    .await
    .unwrap();
    let version_history = denkeeper_db::movies::movie_version_history(&pool, version)
        .await
        .unwrap();
    assert_eq!(
        version_history.iter().map(|row| row.id).collect::<Vec<_>>(),
        imported_rows
    );
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 0 removed"),
        "the version's file stays the version's"
    );
    std::fs::remove_file(&version_path).unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 1 removed")
    );
    assert!(
        denkeeper_db::movies::movie_version_files(&pool, &[i32::try_from(movie_id).unwrap()])
            .await
            .unwrap()
            .is_empty(),
        "a rescan forgets the version whose file is gone"
    );
    let missing: String = sqlx::query_scalar(
        "SELECT h.data->>'reason' FROM movie_history h
         JOIN movie_history_versions v ON v.history_id = h.id
         WHERE h.event_type = 'movieFileDeleted' AND v.version_id = $1",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(missing, "MissingFromDisk");
    // 20c2: a file named for the version is found by a scan and becomes
    // its file; a rename names it as the main file with the version's
    // ending; a failed grab of the version fails as the version's and
    // doesn't search for the main one.
    let movie = i32::try_from(movie_id).unwrap();
    let by_hand_version =
        movie_folder.join("Possible.Heist.2021.1080p.BluRay.x264-NEW - Extra Cut.mkv");
    std::fs::write(&by_hand_version, vec![7_u8; 1536]).unwrap();
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("1 file(s) found, 0 removed")
    );
    let adopted = denkeeper_db::movies::movie_version_files(&pool, &[movie])
        .await
        .unwrap();
    assert_eq!(adopted.len(), 1);
    assert_eq!(
        adopted[0].file.relative_path,
        "Possible.Heist.2021.1080p.BluRay.x264-NEW - Extra Cut.mkv"
    );
    assert_eq!(adopted[0].file.quality_id, 7, "Bluray-1080p");
    assert_eq!(
        denkeeper_db::movies::movie_files(&pool, None, None)
            .await
            .unwrap(),
        main_before,
        "the main file as it was"
    );
    registry
        .get("RenameMovie")
        .unwrap()
        .start(command("RenameMovie", json!({"movieIds": [movie_id]})))
        .await
        .unwrap();
    let renamed = denkeeper_db::movies::movie_version_files(&pool, &[movie])
        .await
        .unwrap();
    assert_eq!(
        renamed[0].file.relative_path,
        "Possible.Heist - Extra Cut.mkv"
    );
    assert!(
        movie_folder.join("Possible.Heist - Extra Cut.mkv").exists(),
        "renaming the movie renames its version's file too"
    );
    assert!(
        !by_hand_version.exists(),
        "the version's file leaves nothing under its old name"
    );
    let renamed_history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM movie_history h JOIN movie_history_versions v ON v.history_id = h.id
         WHERE h.event_type = 'movieFileRenamed' AND v.version_id = $1",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(renamed_history, 1);
    assert_eq!(
        rescan(json!({"movieId": movie_id})).await.as_deref(),
        Some("0 file(s) found, 0 removed"),
        "settled"
    );
    let grab_id: i32 = sqlx::query_scalar(
        r#"INSERT INTO movie_history (movie_id, event_type, quality_id, source_title,
                                     download_id, data)
           VALUES ($1, 'grabbed', 7, 'Possible.Heist.2021.1080p.BluRay.x264-BAD', 'ver-bad',
                   '{"releaseSource": "Rss"}')
           RETURNING id"#,
    )
    .bind(movie)
    .fetch_one(&pool)
    .await
    .unwrap();
    denkeeper_db::movies::link_history_version(&pool, grab_id, version)
        .await
        .unwrap();
    let grab = denkeeper_db::movies::movie_version_history(&pool, version)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.id == grab_id)
        .unwrap();
    let searches = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM commands WHERE name = 'MoviesSearch'",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let searches_before = searches().await;
    denkeeper_server::downloads::movie_failed::mark_movie_failed(
        &pool,
        &denkeeper_server::downloads::movie_failed::FailedMovieDownload {
            event: &grab,
            tracked: None,
            failed_row: None,
            message: "Failed download detected".to_owned(),
            skip_redownload: false,
            remove_from_client: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(searches().await, searches_before, "not the main's search");
    let version_search: serde_json::Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'MovieVersionsSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        version_search["versionIds"],
        json!([version]),
        "its own search"
    );
    assert!(
        denkeeper_db::movies::movie_version_history(&pool, version)
            .await
            .unwrap()
            .iter()
            .any(|row| row.event_type == MovieHistoryEvent::DownloadFailed),
        "the failure is the version's"
    );
    assert!(
        denkeeper_db::movies::movie_history_of(
            &pool,
            movie,
            Some(MovieHistoryEvent::DownloadFailed)
        )
        .await
        .unwrap()
        .iter()
        .all(|row| row.source_title != "Possible.Heist.2021.1080p.BluRay.x264-BAD"),
        "the version's failed release is not recorded as a failure of the main file"
    );
    assert_eq!(
        denkeeper_db::movies::delete_movie_version(
            &pool,
            i32::try_from(movie_id).unwrap(),
            version
        )
        .await
        .unwrap(),
        denkeeper_db::movies::MovieVersionDeletion::Deleted
    );

    // A download no movie matches needs the user.
    let unknown = "Some.Other.Film.1999.1080p.BluRay.x264-GRP";
    let (tracked_id, _, _) = finish(unknown).await;
    denkeeper_server::import::movie_import_download::process_movie_imports(
        &pool,
        &server_folders,
        client_id,
    )
    .await
    .unwrap();
    assert_eq!(state(tracked_id).await, "importBlocked");
    let queue = send(
        &app,
        "GET",
        "/api/v3/queue?includeUnknownMovieItems=true",
        None,
    )
    .await;
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    assert_eq!(
        queue.body["records"][0]["statusMessages"][0]["messages"],
        json!(["Unable to parse download, automatic import is not possible."])
    );

    // Deleting the movie removes its downloads from the client, as
    // Activity > Cleanup would (D188); the unknown one stays.
    let waiting = "Possible.Heist.2021.720p.WEB-DL.x264-NEW";
    let (waiting_id, _, waiting_folder) = finish(waiting).await;
    // Only Denkeeper's grabs go with their item (D212): this one was
    // grabbed, not just matched by the poll.
    sqlx::query("UPDATE tracked_downloads SET added = now() WHERE id = $1")
        .bind(waiting_id)
        .execute(&pool)
        .await
        .unwrap();
    let deleted = send(&app, "DELETE", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    let body: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'RemoveDeletedDownloads' AND status = 'queued'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let message = denkeeper_server::downloads::cleanup::remove_deleted_downloads(
        &pool,
        &command("RemoveDeletedDownloads", body),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(message.starts_with("Removed "), "{message}");
    assert!(!waiting_folder.exists(), "{message}");
    assert!(
        watch_folder.path().join(unknown).exists(),
        "not the movie's"
    );
}

/// Radarr's `MediaFileDeletionService` on an upgrade's `MovieFileDeletedEvent`
/// (D93): with "Delete Empty Folders" on, the folder the replaced file
/// leaves empty goes as the import finishes, not at the next scan.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_upgrade_removes_the_folder_its_old_file_left_empty(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app_with_folders(pool.clone(), Some(tmdb_client(&tmdb)), &server_folders);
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
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    sqlx::query("UPDATE movie_naming_config SET rename_movies = true")
        .execute(&pool)
        .await
        .unwrap();
    // The file on disk sits in a folder of its own.
    let old_folder = movie_folder.join("Old");
    std::fs::create_dir_all(&old_folder).unwrap();
    let old = old_folder.join("Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-GRP.mkv");
    std::fs::write(&old, vec![7_u8; 1024]).unwrap();
    let scanned =
        denkeeper_server::import::movie_disk_scan::scan_movie(&pool, &server_folders, movie_id)
            .await
            .unwrap();
    assert_eq!(scanned.added, 1, "the old file is the movie's");
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["deleteEmptyFolders"] = json!(true);
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let watch_folder = tempfile::tempdir().unwrap();
    let nzb_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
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
    let bluray = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    let download = watch_folder.path().join(bluray);
    std::fs::create_dir_all(&download).unwrap();
    std::fs::write(download.join(format!("{bluray}.mkv")), vec![7_u8; 2048]).unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let tracked: i32 = sqlx::query_scalar(
        "UPDATE tracked_downloads SET state = 'importPending' WHERE title = $1 RETURNING id",
    )
    .bind(bluray)
    .fetch_one(&pool)
    .await
    .unwrap();
    denkeeper_server::import::movie_import_download::process_movie_imports(
        &pool,
        &server_folders,
        client_id,
    )
    .await
    .unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads WHERE id = $1")
        .bind(tracked)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "imported", "the Bluray is an upgrade");
    assert!(
        movie_folder
            .join("Possible Heist (2021) Bluray-1080p.mkv")
            .exists(),
        "the new file is in the movie folder"
    );
    assert!(!old.exists(), "the replaced file is gone");
    assert!(
        !old_folder.exists(),
        "the folder the replaced file left empty goes with it"
    );
    assert!(movie_folder.is_dir(), "the movie folder stays");
}

/// A movie download grabbed again after its file was deleted is a new
/// grab of it (Radarr's latest history event is the grab): imported
/// again, not left settled by the first import (D8) while the movie stays
/// missing.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_download_grabbed_again_is_imported_again(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app_with_folders(pool.clone(), Some(tmdb_client(&tmdb)), &server_folders);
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
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    sqlx::query("UPDATE movie_naming_config SET rename_movies = true")
        .execute(&pool)
        .await
        .unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let nzb_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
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
    let web = "Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-GRP";
    let download = watch_folder.path().join(web);
    // The client's download, as it finishes: the same file each time.
    let finish_download = || {
        std::fs::create_dir_all(&download).unwrap();
        std::fs::write(download.join(format!("{web}.mkv")), vec![7_u8; 2048]).unwrap();
    };
    let pending = |tracked: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query("UPDATE tracked_downloads SET state = 'importPending' WHERE id = $1")
                .bind(tracked)
                .execute(&pool)
                .await
                .unwrap();
        }
    };
    let import = || async {
        denkeeper_server::import::movie_import_download::process_movie_imports(
            &pool,
            &server_folders,
            client_id,
        )
        .await
        .unwrap()
    };
    finish_download();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let (tracked, download_id): (i32, String) =
        sqlx::query_as("SELECT id, download_id FROM tracked_downloads WHERE title = $1")
            .bind(web)
            .fetch_one(&pool)
            .await
            .unwrap();
    pending(tracked).await;
    assert_eq!(import().await, 1, "the first import");
    let placed = movie_folder.join("Possible Heist (2021) WEBDL-1080p.mkv");
    assert!(placed.exists(), "imported: {}", placed.display());

    // Deleted from the library; grabbed again, the client downloads the
    // same release into the same folder.
    std::fs::remove_file(&placed).unwrap();
    sqlx::query("DELETE FROM movie_files WHERE movie_id = $1")
        .bind(movie_id)
        .execute(&pool)
        .await
        .unwrap();
    finish_download();
    let mut transaction = pool.begin().await.unwrap();
    let again = denkeeper_db::downloads::record_movie_grab(
        &mut transaction,
        &denkeeper_db::downloads::MovieGrab {
            download_client_id: client_id,
            download_id,
            protocol: denkeeper_profiles::DownloadProtocol::Usenet,
            title: web.to_owned(),
            indexer: "Usenet films".to_owned(),
            movie_id,
        },
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    assert_eq!(again, tracked, "the same download's row");
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads WHERE id = $1")
        .bind(tracked)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "downloading", "the grab starts the download over");
    pending(tracked).await;
    assert_eq!(import().await, 1, "imported again");
    assert!(placed.exists(), "back in the library: {}", placed.display());
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["hasFile"], true, "{}", shown.body);
}

/// Radarr's `TrackDownload` history fallback: a download whose row went
/// (with a client deleted and added again) takes what its grab wrote
/// again: the movie, the time, the indexer and the version (D186).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_lost_movie_download_takes_its_grab_from_history(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app_with_folders(pool.clone(), Some(tmdb_client(&tmdb)), &server_folders);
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
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    let version = denkeeper_db::movies::add_movie_version(&pool, movie_id, "2160p", 4, true)
        .await
        .unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let nzb_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    denkeeper_db::downloads::insert_download_client(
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
    // Named so that it names no movie.
    let download = watch_folder.path().join("Some.Other.Name");
    std::fs::create_dir_all(&download).unwrap();
    std::fs::write(download.join("movie.mkv"), b"film").unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    // The row lost, its grab (for the version) left in the history.
    let download_id: String =
        sqlx::query_scalar("DELETE FROM tracked_downloads RETURNING download_id")
            .fetch_one(&pool)
            .await
            .unwrap();
    let grab: i32 = sqlx::query_scalar(
        "INSERT INTO movie_history (movie_id, event_type, quality_id, source_title, download_id,
                                    data)
         VALUES ($1, 'grabbed', 19, 'Possible.Heist.2021.2160p.BluRay.x265-UHD', $2,
                 '{\"indexer\": \"Usenet films\"}')
         RETURNING id",
    )
    .bind(movie_id)
    .bind(&download_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    denkeeper_db::movies::link_history_version(&pool, grab, version)
        .await
        .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let tracked: (Option<i32>, bool, Option<String>) = sqlx::query_as(
        "SELECT movie_id, added IS NOT NULL, indexer FROM tracked_downloads
         WHERE download_id = $1",
    )
    .bind(&download_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        tracked,
        (Some(movie_id), true, Some("Usenet films".to_owned())),
        "the grab's movie, time and indexer"
    );
    assert_eq!(
        denkeeper_db::movies::version_downloads_in_queue(&pool, version)
            .await
            .unwrap(),
        1,
        "the version's download again"
    );
}

/// Denkeeper's own: a movie download no file of which is an upgrade waits
/// for removal, though its client removes completed downloads and calls
/// it removable; imported anyway, it replaces the movie's file as an
/// upgrade would.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_download_of_no_upgrade_waits_until_imported_anyway(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app_with_folders(pool.clone(), Some(tmdb_client(&tmdb)), &server_folders);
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
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    sqlx::query("UPDATE movie_naming_config SET rename_movies = true")
        .execute(&pool)
        .await
        .unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let nzb_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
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
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let poll = || async {
        denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
            .await
            .unwrap();
    };
    // A download in the watch folder, tracked by the poll, then finished
    // and imported.
    let finish = |title: &'static str| {
        let pool = pool.clone();
        let server_folders = server_folders.cloned();
        let folder = watch_folder.path().join(title);
        async move {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(format!("{title}.mkv")), vec![7_u8; 2048]).unwrap();
            denkeeper_server::downloads::monitor::refresh_monitored_downloads(
                &pool,
                &server_folders,
            )
            .await
            .unwrap();
            let tracked: i32 = sqlx::query_scalar(
                "UPDATE tracked_downloads SET state = 'importPending' WHERE title = $1
                 RETURNING id",
            )
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap();
            denkeeper_server::import::movie_import_download::process_movie_imports(
                &pool,
                &server_folders,
                client_id,
            )
            .await
            .unwrap();
            let (state, removable): (String, bool) =
                sqlx::query_as("SELECT state, can_be_removed FROM tracked_downloads WHERE id = $1")
                    .bind(tracked)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            (tracked, state, removable, folder)
        }
    };

    let bluray = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    assert_eq!(finish(bluray).await.1, "imported");
    let better = movie_folder.join("Possible Heist (2021) Bluray-1080p.mkv");
    assert!(better.exists(), "{}", better.display());

    let worse = "Possible.Heist.2021.1080p.HDTV.x264-GRP";
    let (tracked, state, removable, worse_folder) = finish(worse).await;
    assert_eq!(state, "awaitingRemoval");
    assert!(removable, "the client calls it removable");
    poll().await;
    assert!(
        worse_folder.join(format!("{worse}.mkv")).exists(),
        "never removed on its own"
    );
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    SPEC.check("get", "/api/v3/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    assert_eq!(
        queue.body["records"][0]["trackedDownloadState"], "importBlocked",
        "{}",
        queue.body
    );

    assert_eq!(
        denkeeper_server::downloads::awaiting_removal::import_anyway(
            &pool,
            &server_folders,
            tracked
        )
        .await
        .unwrap(),
        denkeeper_db::downloads::TrackedState::Imported
    );
    assert!(!better.exists(), "the movie's file is replaced");
    assert!(
        movie_folder
            .join("Possible Heist (2021) HDTV-1080p.mkv")
            .exists(),
        "the download's file is the movie's now"
    );
    let reason: String = sqlx::query_scalar(
        "SELECT data->>'reason' FROM movie_history WHERE event_type = 'movieFileDeleted'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reason, "Upgrade");
    assert_eq!(
        denkeeper_server::downloads::awaiting_removal::import_anyway(
            &pool,
            &server_folders,
            tracked
        )
        .await
        .map_err(|error| error.to_string()),
        Err("The download no longer waits for removal".to_owned())
    );
}

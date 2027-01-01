//! Movie files: shown, edited, deleted, scanned, placed by a script, and
//! movie folders moved.

use axum::http::StatusCode;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::send;
use denkeeper_test_support::program::stand_in_program;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app, app_with_folders, command, movie_details};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_files_are_shown_edited_and_deleted(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let fake = FakeTmdb::start().await;
    fake.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&fake)));
    let movies_folder = tempfile::tempdir().unwrap();
    let movies_path = movies_folder.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    // The folder format names the folder of a movie added without a path.
    let naming = send(
        &app,
        "PUT",
        "/api/v3/config/naming/1",
        Some(
            json!({"renameMovies": true, "replaceIllegalCharacters": true,
                    "colonReplacementFormat": "smart",
                    "standardMovieFormat": "{Movie Title} ({Release Year}) {Quality Full}",
                    "movieFolderFormat": "{Movie Title} ({Release Year}) {tmdb-{TmdbId}}"}),
        ),
    )
    .await;
    assert_eq!(naming.status, StatusCode::ACCEPTED, "{}", naming.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "qualityProfileId": 4, "rootFolderPath": movies_path,
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    let movie_path = format!("{movies_path}/Possible Heist (2021) {{tmdb-{MOVIE}}}");
    assert_eq!(added.body["path"], movie_path.as_str());
    assert_eq!(added.body["hasFile"], false);

    let missing = send(&app, "GET", "/api/v3/moviefile", None).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    let none = send(
        &app,
        "GET",
        &format!("/api/v3/moviefile?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(none.body, json!([]));

    // A file on disk and its record, as an import leaves them.
    std::fs::create_dir_all(&movie_path).unwrap();
    let name = "Possible Heist (2021) Bluray-1080p.mkv";
    std::fs::write(format!("{movie_path}/{name}"), b"movie").unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let file_id = denkeeper_db::movies::NewMovieFile {
        movie_id: i32::try_from(movie_id).unwrap(),
        relative_path: name.to_owned(),
        size: 5,
        scene_name: Some("Possible.Heist.2021.1080p.BluRay.x264-GRP".to_owned()),
        release_group: Some("GRP".to_owned()),
        edition: None,
        original_file_path: Some("Possible.Heist.2021.1080p.BluRay.x264-GRP.mkv".to_owned()),
        indexer_flags: 1,
        indexer: None,
        quality_id: 7,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
        media_info: None,
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);

    let listed = send(
        &app,
        "GET",
        &format!("/api/v3/moviefile?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK);
    spec.check("get", "/api/v3/moviefile", listed.status, &listed.body);
    let file = &listed.body[0];
    assert_eq!(file["id"], file_id);
    assert_eq!(file["path"], format!("{movie_path}/{name}").as_str());
    assert_eq!(file["quality"]["quality"]["name"], "Bluray-1080p");
    assert_eq!(file["languages"], json!([{"id": 1, "name": "English"}]));
    assert_eq!(file["indexerFlags"], 1);
    assert!(file.get("edition").is_none(), "nulls are left out");
    let by_ids = send(
        &app,
        "GET",
        &format!("/api/v3/moviefile?movieFileIds={file_id}"),
        None,
    )
    .await;
    assert_eq!(by_ids.body, listed.body);
    let one = send(&app, "GET", &format!("/api/v3/moviefile/{file_id}"), None).await;
    spec.check("get", "/api/v3/moviefile/{id}", one.status, &one.body);
    assert_eq!(&one.body, file);
    let gone = send(&app, "GET", "/api/v3/moviefile/999", None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    // The automatic searches: no longer missing; its Bluray-1080p meets
    // the HD-1080p profile's cutoff.
    let searched = |name: &'static str| {
        let pool = pool.clone();
        async move {
            let command = command(name, json!({}));
            let found = if name == "MissingMoviesSearch" {
                denkeeper_server::movie_search::movie_search_commands::missing_movies_search(
                    &pool, &command,
                )
                .await
            } else {
                denkeeper_server::movie_search::movie_search_commands::cutoff_unmet_movies_search(
                    &pool, &command,
                )
                .await
            };
            found.unwrap().unwrap()
        }
    };
    assert!(
        searched("MissingMoviesSearch")
            .await
            .starts_with("Completed search for 0 movies."),
        "a movie with its file is no longer missing, so the search finds none"
    );
    assert!(
        searched("CutoffUnmetMoviesSearch")
            .await
            .starts_with("Completed search for 0 movies."),
        "a file meeting the profile's cutoff leaves nothing to upgrade"
    );

    // Its releases are judged against it: the upgrade specifications read
    // its quality and its formats' score.
    let judged = denkeeper_server::movie_search::movie_release_search::load_movie(
        &pool,
        i32::try_from(movie_id).unwrap(),
    )
    .await
    .unwrap()
    .unwrap();
    let judged_file = judged.judge.file.unwrap();
    assert_eq!(judged_file.quality.quality.id, 7);
    assert_eq!(judged_file.release_group.as_deref(), Some("GRP"));

    // The movie shows its file.
    let movie = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    spec.check("get", "/api/v3/movie/{id}", movie.status, &movie.body);
    assert_eq!(movie.body["hasFile"], true);
    assert_eq!(movie.body["movieFileId"], file_id);
    assert_eq!(movie.body["sizeOnDisk"], 5);
    assert_eq!(&movie.body["movieFile"], file);
    assert_eq!(
        movie.body["statistics"],
        json!({"movieFileCount": 1, "sizeOnDisk": 5, "releaseGroups": ["GRP"]})
    );

    // One file's edit: what Radarr sets, a scene name only when it is one.
    let mut edited = file.clone();
    edited["quality"] =
        json!({"quality": {"id": 4}, "revision": {"version": 2, "real": 0, "isRepack": false}});
    edited["edition"] = json!("Director's Cut");
    edited["sceneName"] = json!("not a scene name");
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v3/moviefile/{file_id}"),
        Some(edited),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v3/moviefile/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["quality"]["quality"]["name"], "HDTV-720p");
    assert_eq!(saved.body["quality"]["revision"]["version"], 2);
    assert_eq!(saved.body["edition"], "Director's Cut");
    assert_eq!(
        saved.body["sceneName"],
        "Possible.Heist.2021.1080p.BluRay.x264-GRP"
    );
    // HDTV-720p is below it: upgrades are off in Radarr's default
    // profiles, so the cutoff is the first allowed quality, HDTV-1080p.
    assert!(
        searched("CutoffUnmetMoviesSearch")
            .await
            .starts_with("Completed search for 1 movies."),
        "a file below the cutoff puts the movie in the cutoff search"
    );

    // The editors: only what is sent; never Any or Original.
    let editor = send(
        &app,
        "PUT",
        "/api/v3/moviefile/editor",
        Some(json!({"movieFileIds": [file_id], "releaseGroup": "OTHER",
                    "languages": [{"id": -2}, {"id": 4}]})),
    )
    .await;
    assert_eq!(editor.status, StatusCode::OK, "{}", editor.body);
    spec.check(
        "put",
        "/api/v3/moviefile/editor",
        editor.status,
        &editor.body,
    );
    assert_eq!(editor.body[0]["releaseGroup"], "OTHER");
    assert_eq!(
        editor.body[0]["languages"],
        json!([{"id": 4, "name": "German"}])
    );
    assert_eq!(editor.body[0]["edition"], "Director's Cut");
    let bulk = send(
        &app,
        "PUT",
        "/api/v3/moviefile/bulk",
        Some(json!([{"id": file_id, "indexerFlags": 0, "edition": "IMAX"}, {"id": 999}])),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v3/moviefile/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body.as_array().unwrap().len(), 1);
    assert_eq!(bulk.body[0]["indexerFlags"], 0);
    assert_eq!(bulk.body[0]["edition"], "IMAX");
    assert_eq!(bulk.body[0]["releaseGroup"], "OTHER");
    // An unknown language is refused, not stored as none.
    for (uri, body) in [
        (
            "/api/v3/moviefile/bulk",
            json!([{"id": file_id, "languages": [{"id": 9999}]}]),
        ),
        (
            "/api/v3/moviefile/editor",
            json!({"movieFileIds": [file_id], "languages": [{"id": 4}, {"id": 9999}]}),
        ),
    ] {
        let refused = send(&app, "PUT", uri, Some(body)).await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{uri}: {}",
            refused.body
        );
    }
    let mut unknown = bulk.body[0].clone();
    unknown["languages"] = json!([{"id": 9999, "name": "Klingon"}]);
    let refused = send(
        &app,
        "PUT",
        &format!("/api/v3/moviefile/{file_id}"),
        Some(unknown),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let kept = send(&app, "GET", &format!("/api/v3/moviefile/{file_id}"), None).await;
    assert_eq!(
        kept.body["languages"],
        json!([{"id": 4, "name": "German"}]),
        "{}",
        kept.body
    );

    // Deleting: refused with no ids; the file goes from disk and from the
    // movie, with Radarr's history row.
    let empty = send(
        &app,
        "DELETE",
        "/api/v3/moviefile/bulk",
        Some(json!({"movieFileIds": []})),
    )
    .await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    // Radarr's own "unmonitor deleted movies" (D171), not the shows'.
    let before = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(before.body["monitored"], true);
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"autoUnmonitorPreviouslyDownloadedMovies": true}),
    )
    .await
    .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/moviefile/{file_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert!(
        !std::path::Path::new(&format!("{movie_path}/{name}")).exists(),
        "deleting the movie file removes it from disk"
    );
    let movie = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(movie.body["hasFile"], false);
    assert_eq!(movie.body["monitored"], false, "unmonitored on delete");
    assert!(
        movie.body.get("movieFile").is_none(),
        "a movie without its file has no movieFile: {}",
        movie.body
    );
    let history = send(
        &app,
        "GET",
        &format!("/api/v3/history/movie?movieId={movie_id}"),
        None,
    )
    .await;
    assert_eq!(history.body[0]["eventType"], "movieFileDeleted");
    assert_eq!(
        history.body[0]["sourceTitle"],
        format!("{movie_path}/{name}").as_str()
    );
    assert_eq!(history.body[0]["data"]["reason"], "Manual");
    assert_eq!(history.body[0]["data"]["releaseGroup"], "OTHER");
    let again = send(
        &app,
        "DELETE",
        &format!("/api/v3/moviefile/{file_id}"),
        None,
    )
    .await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);

    // A record whose movie's root folder is gone stays.
    let mut connection = pool.acquire().await.unwrap();
    let second = denkeeper_db::movies::NewMovieFile {
        movie_id: i32::try_from(movie_id).unwrap(),
        relative_path: name.to_owned(),
        size: 5,
        scene_name: None,
        release_group: None,
        edition: None,
        original_file_path: None,
        indexer_flags: 0,
        indexer: None,
        quality_id: 7,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
        media_info: None,
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    drop(movies_folder);
    let refused = send(
        &app,
        "DELETE",
        "/api/v3/moviefile/bulk",
        Some(json!({"movieFileIds": [second]})),
    )
    .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    let kept = send(&app, "GET", &format!("/api/v3/moviefile/{second}"), None).await;
    assert_eq!(kept.status, StatusCode::OK);
}

/// Radarr's `DeleteMovieFile` then its `MovieFileDeletedEvent`: a movie
/// file's extras go only once the file has. A file that can't be removed
/// keeps them, with its record.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_file_not_deleted_keeps_its_extras(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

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
    // The file in the movie's folder, its subtitle in a folder of its own.
    let name = "Possible Heist (2021) Bluray-1080p.mkv";
    let subtitle = "Subs/Possible Heist (2021) Bluray-1080p.en.srt";
    std::fs::create_dir_all(movie_folder.join("Subs")).unwrap();
    std::fs::write(movie_folder.join(name), b"movie").unwrap();
    std::fs::write(movie_folder.join(subtitle), b"1").unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let file_id = denkeeper_db::movies::NewMovieFile {
        movie_id,
        relative_path: name.to_owned(),
        size: 5,
        scene_name: None,
        release_group: None,
        edition: None,
        original_file_path: None,
        indexer_flags: 0,
        indexer: None,
        quality_id: 7,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
        media_info: None,
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    denkeeper_db::movies::upsert_movie_extra_file(
        &pool,
        &denkeeper_db::movies::NewMovieExtraFile {
            movie_id,
            movie_file_id: Some(file_id),
            kind: "subtitle".to_owned(),
            relative_path: subtitle.to_owned(),
            extension: ".srt".to_owned(),
            language_id: Some(1),
            ..denkeeper_db::movies::NewMovieExtraFile::default()
        },
    )
    .await
    .unwrap();

    // The movie's folder read-only: its file can't go, the subtitle's
    // folder still lets the subtitle go.
    std::fs::set_permissions(&movie_folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    let blocked = std::fs::write(movie_folder.join("probe"), b"").is_err();
    let refused = send(
        &app,
        "DELETE",
        &format!("/api/v3/moviefile/{file_id}"),
        None,
    )
    .await;
    std::fs::set_permissions(&movie_folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        blocked,
        "the test needs file permissions to apply: run it as a user without CAP_DAC_OVERRIDE"
    );
    assert_eq!(
        refused.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}",
        refused.body
    );
    assert!(
        movie_folder.join(name).exists() && movie_folder.join(subtitle).exists(),
        "a file that stays keeps its extras"
    );
    let kept = send(&app, "GET", &format!("/api/v3/moviefile/{file_id}"), None).await;
    assert_eq!(kept.status, StatusCode::OK, "the record stays");

    // Once the file can go, its extras go after it.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/moviefile/{file_id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert!(
        !movie_folder.join(name).exists() && !movie_folder.join(subtitle).exists(),
        "the file and its extras are gone"
    );
}

/// Radarr's script import (D96): the media management settings' script
/// runs for an imported movie file with Radarr's environment; the file it
/// placed is renamed when it asks and recorded, the extra file it named
/// follows the file's name, `[PreventExtraImport]` keeps the download's
/// extras out, and a script that fails blocks the import.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_import_script_places_the_file_and_can_refuse(pool: PgPool) {
    let server_folders = TestFolders::new();

    use denkeeper_server::import::movie_import_download::process_movie_imports;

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
    sqlx::query(
        r#"UPDATE general_config SET settings = '{"applicationUrl": "https://movies.example"}'"#,
    )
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

    // The script refuses WEB-DLs; otherwise it copies the file in under
    // its own name with a subtitle, and asks for the naming settings'.
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("import.sh");
    let seen = scripts.path().join("seen.txt");
    stand_in_program(
        &script,
        &format!(
            "#!/bin/sh\ncase \"$1\" in *WEB-DL*) echo refused; exit 3;; esac\n\
             env | grep ^Radarr_ | sort > '{seen}'\n\
             folder=\"$(dirname \"$2\")\"\n\
             mkdir -p \"$folder\" && cp \"$1\" \"$folder/scripted.mkv\"\n\
             subtitle=\"$folder/$(basename \"$1\" .mkv).en.srt\"\n\
             echo subtitle > \"$subtitle\"\n\
             echo \"[MediaFile] $folder/scripted.mkv\"\n\
             echo \"[ExtraFile] $subtitle\"\n\
             echo '[PreventExtraImport]'\necho '[MoveStatus] RenameRequested'\n",
            seen = seen.display()
        ),
    );
    // Saved through Radarr's resource, which has the shared fields.
    let spec: &Spec = &SPEC;
    let mut media = send(&app, "GET", "/api/v3/config/mediamanagement", None)
        .await
        .body;
    assert_eq!(media["useScriptImport"], false, "off by default: {media}");
    media["useScriptImport"] = json!(true);
    media["scriptImportPath"] = json!(script.to_string_lossy());
    media["importExtraFiles"] = json!(true);
    media["extraFileExtensions"] = json!("srt, nfo");
    let saved = send(&app, "PUT", "/api/v3/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/mediamanagement/{id}",
        saved.status,
        &saved.body,
    );
    let again = send(&app, "GET", "/api/v3/config/mediamanagement", None).await;
    assert_eq!(again.body["useScriptImport"], true, "{}", again.body);
    assert_eq!(
        again.body["scriptImportPath"],
        script.to_string_lossy().as_ref(),
        "{}",
        again.body
    );

    let finish = |title: &'static str| {
        let pool = pool.clone();
        let server_folders = server_folders.cloned();
        let folder = watch_folder.path().join(title);
        async move {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(format!("{title}.mkv")), vec![7_u8; 2048]).unwrap();
            std::fs::write(folder.join(format!("{title}.nfo")), b"nfo").unwrap();
            denkeeper_server::downloads::monitor::refresh_monitored_downloads(
                &pool,
                &server_folders,
            )
            .await
            .unwrap();
            let tracked_id: i32 = sqlx::query_scalar(
                "UPDATE tracked_downloads SET state = 'importPending' WHERE title = $1
                 RETURNING id",
            )
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap();
            (tracked_id, folder)
        }
    };
    let state = |tracked_id: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, Value)>(
                "SELECT state, status_messages FROM tracked_downloads WHERE id = $1",
            )
            .bind(tracked_id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let import = || {
        let pool = pool.clone();
        let server_folders = server_folders.cloned();
        async move {
            process_movie_imports(&pool, &server_folders, client_id)
                .await
                .unwrap()
        }
    };

    // A script that fails blocks the import with its exit code.
    let web = "Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-GRP";
    let (tracked_id, folder) = finish(web).await;
    assert_eq!(import().await, 0, "nothing imported");
    let (blocked, messages) = state(tracked_id).await;
    assert_eq!(blocked, "importBlocked", "{messages}");
    assert!(
        messages
            .to_string()
            .contains("Script exited with non-zero exit code: 3"),
        "{messages}"
    );
    assert!(folder.join(format!("{web}.mkv")).exists(), "left in place");
    assert!(!seen.exists(), "the script stopped first");
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["hasFile"], false, "{}", shown.body);

    // The script's file, renamed by the naming settings and recorded.
    let bluray = "Possible.Heist.2021.1080p.BluRay.x264-GRP";
    let (tracked_id, folder) = finish(bluray).await;
    assert_eq!(import().await, 1, "the Bluray imported");
    let (imported, messages) = state(tracked_id).await;
    assert_eq!(imported, "imported", "{messages}");
    let named = "Possible Heist (2021) Bluray-1080p.mkv";
    assert!(movie_folder.join(named).is_file(), "named by the settings");
    assert!(
        !movie_folder.join("scripted.mkv").exists(),
        "the script's name is gone"
    );
    assert!(
        folder.join(format!("{bluray}.mkv")).exists(),
        "the script copied it; the source is the script's to remove"
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["hasFile"], true, "{}", shown.body);
    assert_eq!(
        shown.body["movieFile"]["relativePath"], named,
        "{}",
        shown.body
    );
    let seen = std::fs::read_to_string(&seen).unwrap();
    let source = folder.join(format!("{bluray}.mkv"));
    for line in [
        format!("Radarr_SourcePath={}", source.display()),
        format!(
            "Radarr_DestinationPath={}",
            movie_folder.join(named).display()
        ),
        format!("Radarr_Movie_Id={movie_id}"),
        format!("Radarr_Movie_TmdbId={MOVIE}"),
        format!("Radarr_MovieFile_RelativePath={named}"),
        "Radarr_InstanceName=Denkeeper".to_owned(),
        "Radarr_ApplicationUrl=https://movies.example".to_owned(),
        "Radarr_TransferMode=Move".to_owned(),
        "Radarr_Movie_Title=Possible Heist".to_owned(),
        "Radarr_Movie_Year=2021".to_owned(),
        "Radarr_Movie_ImdbId=tt9100010".to_owned(),
        "Radarr_Movie_OriginalLanguage=eng".to_owned(),
        "Radarr_Movie_Genres=Crime".to_owned(),
        "Radarr_MovieFile_Id=0".to_owned(),
        "Radarr_MovieFile_Quality=Bluray-1080p".to_owned(),
        "Radarr_MovieFile_ReleaseGroup=GRP".to_owned(),
        "Radarr_Download_Client=Film drop".to_owned(),
        "Radarr_Download_Client_Type=UsenetBlackhole".to_owned(),
    ] {
        assert!(seen.lines().any(|seen| seen == line), "{line} in {seen}");
    }
    assert!(
        !seen.contains("Radarr_DeletedPaths="),
        "no file replaced: {seen}"
    );

    // The script's subtitle follows the file's name; the download's .nfo
    // stays out.
    let extras = send(
        &app,
        "GET",
        &format!("/api/v3/extrafile?movieId={movie_id}"),
        None,
    )
    .await;
    spec.check("get", "/api/v3/extrafile", extras.status, &extras.body);
    let extras = extras.body.as_array().unwrap().clone();
    assert_eq!(extras.len(), 1, "{extras:?}");
    assert_eq!(extras[0]["type"], "subtitle", "{extras:?}");
    let subtitle = extras[0]["relativePath"].as_str().unwrap();
    assert!(
        subtitle.starts_with("Possible Heist (2021) Bluray-1080p.") && subtitle.ends_with(".srt"),
        "{subtitle}"
    );
    assert!(movie_folder.join(subtitle).is_file(), "{subtitle} on disk");
    assert!(
        !movie_folder.join(format!("{bluray}.en.srt")).exists(),
        "moved after the file"
    );
    assert!(
        !movie_folder
            .join("Possible Heist (2021) Bluray-1080p.nfo")
            .exists(),
        "[PreventExtraImport]"
    );
}

/// A movie file linked from a disk that went offline: Radarr's `GetFiles`
/// lists a broken link without reading it, so the scan keeps its record
/// rather than deleting it as missing from disk.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_scan_keeps_a_file_behind_a_broken_link(pool: PgPool) {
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
    std::fs::create_dir_all(&movie_folder).unwrap();
    let other_disk = tempfile::tempdir().unwrap();
    let name = "Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-GRP.mkv";
    let target = other_disk.path().join(name);
    std::fs::write(&target, vec![7_u8; 1024]).unwrap();
    std::os::unix::fs::symlink(&target, movie_folder.join(name)).unwrap();
    let scanned =
        denkeeper_server::import::movie_disk_scan::scan_movie(&pool, &server_folders, movie_id)
            .await
            .unwrap();
    assert_eq!(scanned.added, 1, "the linked file is the movie's");

    // The other disk goes offline.
    std::fs::remove_file(&target).unwrap();
    let scanned =
        denkeeper_server::import::movie_disk_scan::scan_movie(&pool, &server_folders, movie_id)
            .await
            .unwrap();
    assert_eq!(
        (scanned.added, scanned.removed),
        (0, 0),
        "nothing forgotten"
    );
    let files: Vec<(String, i64)> =
        sqlx::query_as("SELECT relative_path, size FROM movie_files WHERE movie_id = $1")
            .bind(movie_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        files,
        [(name.to_owned(), 1024)],
        "the record behind the broken link is kept at its size"
    );

    // The movie's folder itself a link pointing nowhere: not gone either.
    std::fs::remove_dir_all(&movie_folder).unwrap();
    std::os::unix::fs::symlink(other_disk.path().join("gone"), &movie_folder).unwrap();
    let scanned =
        denkeeper_server::import::movie_disk_scan::scan_movie(&pool, &server_folders, movie_id)
            .await
            .unwrap();
    assert_eq!(
        scanned.removed, 0,
        "a broken folder link isn't a gone folder"
    );
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM movie_files WHERE movie_id = $1")
        .bind(movie_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kept, 1, "the record is still there");
}

/// A movie folder's only video file whose name reads no movie (no
/// year), in a folder whose name doesn't either, is the movie's, read by
/// the movie's title and year; beside another such file neither is
/// taken, and the scan says why (D271).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_scan_takes_the_folders_only_file_without_a_year(pool: PgPool) {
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
            // A folder name without a year, which reads no movie either.
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "path": format!("{movies_path}/Possible Heist [tmdbid-{MOVIE}]"),
                    "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = i32::try_from(added.body["id"].as_i64().unwrap()).unwrap();
    let movie_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    std::fs::create_dir_all(&movie_folder).unwrap();
    let scan = || async {
        denkeeper_server::import::movie_disk_scan::scan_movie(&pool, &server_folders, movie_id)
            .await
            .unwrap()
    };

    // Two such files: neither is known to be the movie.
    let name = "Possible Heist [BD] [AV1] [MadeUpGroup].mkv";
    std::fs::write(movie_folder.join(name), vec![7_u8; 2048]).unwrap();
    std::fs::write(movie_folder.join("Bonus Reel.mkv"), vec![7_u8; 1024]).unwrap();
    let scanned = scan().await;
    assert_eq!(
        scanned.added, 0,
        "two unreadable files: neither taken: {scanned:?}"
    );
    assert_eq!(
        scanned.refused,
        [
            "Bonus Reel.mkv (Unable to parse file)".to_owned(),
            format!("{name} (Unable to parse file)")
        ],
        "the scan says what it passed over and why"
    );

    // The only one: the movie's.
    std::fs::remove_file(movie_folder.join("Bonus Reel.mkv")).unwrap();
    let scanned = scan().await;
    assert_eq!(
        (scanned.added, scanned.refused.len()),
        (1, 0),
        "the folder's only video file is the movie's: {:?}",
        scanned.refused
    );
    let files: Vec<String> =
        sqlx::query_scalar("SELECT relative_path FROM movie_files WHERE movie_id = $1")
            .bind(movie_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(files, [name], "recorded under its own name");
}

/// A movie PUT with `moveFiles` (D145): the path changes once `MoveMovie`
/// has moved the folder; a second move waits for the first.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_folder_is_moved(pool: PgPool) {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app_with_folders(pool.clone(), Some(tmdb_client(&tmdb)), &server_folders);
    let (old_root, new_root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for root in [&old_root, &new_root] {
        let added = send(
            &app,
            "POST",
            "/api/v3/rootfolder",
            Some(json!({"path": root.path().display().to_string()})),
        )
        .await;
        assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    }
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": old_root.path().display().to_string(),
                    "monitored": true, "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();
    let old_folder = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    std::fs::create_dir_all(&old_folder).unwrap();
    std::fs::write(old_folder.join("movie.mkv"), b"film").unwrap();
    let new_folder = new_root.path().join("Possible Heist (2021)");
    let mut edited = added.body.clone();
    edited["path"] = json!(new_folder.display().to_string());
    let put = send(
        &app,
        "PUT",
        &format!("/api/v3/movie/{movie_id}?moveFiles=true"),
        Some(edited.clone()),
    )
    .await;
    assert_eq!(put.status, StatusCode::ACCEPTED, "{}", put.body);
    assert_eq!(
        put.body["path"],
        old_folder.display().to_string(),
        "the path changes when the folder has moved"
    );
    let queued: (String, Value) =
        sqlx::query_as("SELECT name, body FROM commands WHERE name = 'MoveMovie'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        queued.1["destinationPath"],
        new_folder.display().to_string()
    );

    // A second move while the first is pending changes nothing.
    let mut elsewhere = edited.clone();
    elsewhere["path"] = json!(new_root.path().join("Elsewhere").display().to_string());
    let again = send(
        &app,
        "PUT",
        &format!("/api/v3/movie/{movie_id}?moveFiles=true"),
        Some(elsewhere),
    )
    .await;
    assert_eq!(again.body["path"], old_folder.display().to_string());

    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let message = registry
        .get("MoveMovie")
        .unwrap()
        .start(command("MoveMovie", queued.1))
        .await
        .unwrap();
    assert_eq!(message, Some(format!("Moved to {}", new_folder.display())));
    assert!(
        new_folder.join("movie.mkv").exists(),
        "the move carries the movie's file into the new folder"
    );
    assert!(
        !old_folder.exists(),
        "the move leaves nothing in the old folder"
    );
    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert_eq!(shown.body["path"], new_folder.display().to_string());
    let pending: Option<String> = sqlx::query_scalar("SELECT pending_path FROM movies")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(pending, None);

    // Without moveFiles the path changes at once.
    let mut plain = shown.body.clone();
    plain["path"] = json!(old_folder.display().to_string());
    let put = send(
        &app,
        "PUT",
        &format!("/api/v3/movie/{movie_id}"),
        Some(plain),
    )
    .await;
    assert_eq!(put.body["path"], old_folder.display().to_string());
}

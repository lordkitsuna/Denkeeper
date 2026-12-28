//! Radarr's settings routes: the shared ones, Radarr's own fields, indexer
//! options and naming.

use axum::http::StatusCode;
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::json;
use sqlx::PgPool;

use crate::{SPEC, app};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn radarrs_shared_settings_routes(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone(), None);

    // Radarr's languages and flags.
    let languages = send(&app, "GET", "/api/v3/language", None).await;
    spec.check("get", "/api/v3/language", languages.status, &languages.body);
    let names: Vec<&str> = languages.body.as_array().unwrap()[..3]
        .iter()
        .map(|language| language["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Any", "Original", "Unknown"]);
    let english = send(&app, "GET", "/api/v3/language/1", None).await;
    spec.check(
        "get",
        "/api/v3/language/{id}",
        english.status,
        &english.body,
    );
    assert_eq!(
        english.body,
        json!({"id": 1, "name": "English", "nameLower": "english"})
    );
    let flags = send(&app, "GET", "/api/v3/indexerflag", None).await;
    spec.check("get", "/api/v3/indexerflag", flags.status, &flags.body);
    assert_eq!(
        flags.body.as_array().unwrap().len(),
        10,
        "obsolete flags left out"
    );
    assert_eq!(
        flags.body[6],
        json!({"id": 128, "name": "G_Scene", "nameLower": "g_scene"})
    );

    // The filesystem as v5's.
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().display().to_string();
    let kind = send(
        &app,
        "GET",
        &format!("/api/v3/filesystem/type?path={path}"),
        None,
    )
    .await;
    spec.check("get", "/api/v3/filesystem/type", kind.status, &kind.body);
    let space = send(&app, "GET", "/api/v3/diskspace", None).await;
    spec.check("get", "/api/v3/diskspace", space.status, &space.body);

    // The download client settings: the shows' and the poll's interval.
    let config = send(&app, "GET", "/api/v3/config/downloadclient", None).await;
    spec.check(
        "get",
        "/api/v3/config/downloadclient",
        config.status,
        &config.body,
    );
    assert_eq!(config.body["checkForFinishedDownloadInterval"], 1);
    let mut changed = config.body.clone();
    changed["checkForFinishedDownloadInterval"] = json!(3);
    changed["autoRedownloadFailed"] = json!(false);
    let saved = send(
        &app,
        "PUT",
        "/api/v3/config/downloadclient/1",
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/downloadclient/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["checkForFinishedDownloadInterval"], 3);
    let shows = send(&app, "GET", "/api/v5/settings/downloadclient", None).await;
    assert_eq!(shows.body["autoRedownloadFailed"], false, "shared");
    let tasks = send(&app, "GET", "/api/v3/system/task", None).await;
    assert!(
        tasks
            .body
            .as_array()
            .unwrap()
            .iter()
            .any(|task| task["taskName"] == "RefreshMonitoredDownloads" && task["interval"] == 3),
        "{}",
        tasks.body
    );

    // Remote path mappings are both libraries'.
    let created = send(
        &app,
        "POST",
        "/api/v3/remotepathmapping",
        Some(json!({"host": "seedbox", "remotePath": "/downloads", "localPath": path})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check(
        "post",
        "/api/v3/remotepathmapping",
        created.status,
        &created.body,
    );
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        created.location.as_deref(),
        Some(format!("/api/v3/remotepathmapping/{id}").as_str())
    );
    let shows = send(&app, "GET", "/api/v5/remotepathmapping", None).await;
    assert_eq!(shows.body[0]["id"], id);
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v3/remotepathmapping/{id}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn radarrs_settings_keep_their_own_fields(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone(), None);

    // Media management: the shared fields, Radarr's own beside them.
    let media = send(&app, "GET", "/api/v3/config/mediamanagement", None).await;
    spec.check(
        "get",
        "/api/v3/config/mediamanagement",
        media.status,
        &media.body,
    );
    assert_eq!(media.body["fileDate"], "none");
    assert_eq!(media.body["autoUnmonitorPreviouslyDownloadedMovies"], false);
    assert!(
        media.body.get("episodeTitleRequired").is_none(),
        "Radarr's media settings leave out Sonarr's episode title setting: {}",
        media.body
    );
    let mut changed = media.body.clone();
    changed["fileDate"] = json!("cinemas");
    changed["createEmptyMovieFolders"] = json!(true);
    changed["autoUnmonitorPreviouslyDownloadedMovies"] = json!(true);
    changed["minimumFreeSpaceWhenImporting"] = json!(250);
    let saved = send(
        &app,
        "PUT",
        "/api/v3/config/mediamanagement/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/mediamanagement/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body["fileDate"], "cinemas");
    assert_eq!(saved.body["createEmptyMovieFolders"], true);
    let shows = send(&app, "GET", "/api/v5/settings/mediamanagement", None).await;
    assert_eq!(shows.body["minimumFreeSpaceWhenImporting"], 250, "shared");
    assert_eq!(shows.body["fileDate"], "none", "the shows' own");
    // The shows' save keeps Radarr's fields.
    let mut shows_changed = shows.body.clone();
    shows_changed["recycleBinCleanupDays"] = json!(3);
    let resaved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(shows_changed),
    )
    .await;
    assert_eq!(resaved.status, StatusCode::ACCEPTED, "{}", resaved.body);
    let again = send(&app, "GET", "/api/v3/config/mediamanagement", None).await;
    assert_eq!(again.body["fileDate"], "cinemas");
    assert_eq!(again.body["recycleBinCleanupDays"], 3);
    // The shows' rules apply to the shared fields.
    changed["minimumFreeSpaceWhenImporting"] = json!(5);
    let refused = send(
        &app,
        "PUT",
        "/api/v3/config/mediamanagement/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    changed["minimumFreeSpaceWhenImporting"] = json!(250);
    changed["fileDate"] = json!("localAirDate");
    let wrong = send(
        &app,
        "PUT",
        "/api/v3/config/mediamanagement/1",
        Some(changed),
    )
    .await;
    assert_eq!(
        wrong.status,
        StatusCode::BAD_REQUEST,
        "Sonarr's file dates aren't Radarr's"
    );

    // UI: Radarr's movie fields.
    let ui = send(&app, "GET", "/api/v3/config/ui", None).await;
    spec.check("get", "/api/v3/config/ui", ui.status, &ui.body);
    assert_eq!(ui.body["movieRuntimeFormat"], "hoursMinutes");
    assert_eq!(ui.body["movieInfoLanguage"], 1);
    assert!(
        ui.body.get("headerColor").is_none(),
        "Radarr's UI settings leave out the header color: {}",
        ui.body
    );
    let mut changed = ui.body.clone();
    changed["movieRuntimeFormat"] = json!("minutes");
    let saved = send(&app, "PUT", "/api/v3/config/ui/1", Some(changed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v3/config/ui/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["movieRuntimeFormat"], "minutes");

    // Host: Radarr's CGNAT trust.
    let host = send(&app, "GET", "/api/v3/config/host", None).await;
    spec.check("get", "/api/v3/config/host", host.status, &host.body);
    assert_eq!(host.body["trustCgnatIpAddresses"], false);
    let mut changed = host.body.clone();
    changed["trustCgnatIpAddresses"] = json!(true);
    let saved = send(&app, "PUT", "/api/v3/config/host/1", Some(changed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v3/config/host/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["trustCgnatIpAddresses"], true);
    let stored = denkeeper_db::client_settings::general_settings(&pool)
        .await
        .unwrap();
    assert_eq!(stored["trustCgnatIpAddresses"], true);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_indexer_options_share_the_shows_and_add_radarrs(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool, None);
    let config = send(&app, "GET", "/api/v3/config/indexer", None).await;
    spec.check("get", "/api/v3/config/indexer", config.status, &config.body);
    assert_eq!(
        config.body,
        json!({
            "id": 1, "minimumAge": 0, "maximumSize": 0, "retention": 0,
            "rssSyncInterval": 15, "preferIndexerFlags": false, "availabilityDelay": 0,
            "allowHardcodedSubs": false, "whitelistedHardcodedSubs": "",
        })
    );
    let mut changed = config.body.clone();
    changed["retention"] = json!(1500);
    changed["availabilityDelay"] = json!(-2);
    changed["allowHardcodedSubs"] = json!(true);
    changed["whitelistedHardcodedSubs"] = json!("eng,fr");
    let saved = send(
        &app,
        "PUT",
        "/api/v3/config/indexer/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED);
    spec.check(
        "put",
        "/api/v3/config/indexer/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body, changed);
    let again = send(&app, "GET", "/api/v3/config/indexer/1", None).await;
    assert_eq!(again.body, changed);
    let shows = send(&app, "GET", "/api/v5/settings/indexer", None).await;
    assert_eq!(shows.body["retention"], 1500, "the shows share it");

    let mut wrong = changed;
    wrong["rssSyncInterval"] = json!(5);
    wrong["minimumAge"] = json!(-1);
    let refused = send(&app, "PUT", "/api/v3/config/indexer/1", Some(wrong)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let properties: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(properties, ["MinimumAge", "RssSyncInterval"]);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_naming_is_radarrs(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool, None);

    let config = send(&app, "GET", "/api/v3/config/naming", None).await;
    spec.check("get", "/api/v3/config/naming", config.status, &config.body);
    assert_eq!(
        config.body,
        json!({"id": 1, "renameMovies": false, "replaceIllegalCharacters": true,
               "colonReplacementFormat": "smart",
               "standardMovieFormat": "{Movie Title} ({Release Year}) {Quality Full}",
               "movieFolderFormat": "{Movie Title} ({Release Year})"})
    );
    let by_id = send(&app, "GET", "/api/v3/config/naming/1", None).await;
    spec.check(
        "get",
        "/api/v3/config/naming/{id}",
        by_id.status,
        &by_id.body,
    );
    assert_eq!(by_id.body, config.body);

    // The saved settings' examples, from Radarr's sample movie: renaming is
    // off, so the file keeps its scene name.
    let examples = send(&app, "GET", "/api/v3/config/naming/examples", None).await;
    spec.check(
        "get",
        "/api/v3/config/naming/examples",
        examples.status,
        &examples.body,
    );
    assert_eq!(
        examples.body,
        json!({"movieExample": "The.Movie.Title.2010.1080p.BluRay.DTS.x264-EVOLVE",
               "movieFolderExample": "The Movie - Title (2010)"})
    );
    let asked = send(
        &app,
        "GET",
        "/api/v3/config/naming/examples?id=1&renameMovies=true&replaceIllegalCharacters=true\
         &colonReplacementFormat=dash&standardMovieFormat=%7BMovie.Title%7D.%7BRelease.Year%7D\
         %7B.Edition.Tags%7D.%7BQuality.Title%7D-%7BRelease%20Group%7D\
         &movieFolderFormat=%7BMovie%20CleanTitle%7D%20%7Bimdb-%7BImdbId%7D%7D",
        None,
    )
    .await;
    assert_eq!(
        asked.body,
        json!({"movieExample": "The.Movie-.Title.2010.Ultimate.Extended.Edition.Bluray-1080p-EVOLVE",
               "movieFolderExample": "The Movie Title {imdb-tt0066921}"})
    );

    let mut wanted = config.body.clone();
    wanted["renameMovies"] = json!(true);
    wanted["colonReplacementFormat"] = json!("spaceDashSpace");
    wanted["standardMovieFormat"] =
        json!("{Movie Title} ({Release Year}) {Edition Tags} {Quality Full}");
    let saved = send(&app, "PUT", "/api/v3/config/naming/1", Some(wanted.clone())).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v3/config/naming/{id}",
        saved.status,
        &saved.body,
    );
    assert_eq!(saved.body, wanted);
    let numbered = send(
        &app,
        "PUT",
        "/api/v3/config/naming/1",
        Some(
            json!({"renameMovies": true, "replaceIllegalCharacters": true,
                    "colonReplacementFormat": 1,
                    "standardMovieFormat": "{Movie Title} {Release Year}",
                    "movieFolderFormat": "{Movie Title}"}),
        ),
    )
    .await;
    assert_eq!(numbered.body["colonReplacementFormat"], "dash");

    // Radarr's rules: each property's, every one that fails.
    let refused = send(
        &app,
        "PUT",
        "/api/v3/config/naming/1",
        Some(
            json!({"renameMovies": true, "colonReplacementFormat": "smart",
                    "standardMovieFormat": "{Movie Title}",
                    "movieFolderFormat": "{Quality Full}"}),
        ),
    )
    .await;
    // Radarr's spec lists no 400 here; the body is its failure list.
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let failures: Vec<(&str, &str)> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| {
            (
                failure["propertyName"].as_str().unwrap(),
                failure["errorMessage"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        failures,
        [
            (
                "StandardMovieFormat",
                "Must contain either movie title and release year OR Original Title/Filename"
            ),
            (
                "MovieFolderFormat",
                "Must not contain deprecated tokens derived from file properties: {Quality Full}"
            ),
            ("MovieFolderFormat", "Must contain movie title"),
        ]
    );
    let unknown = send(
        &app,
        "PUT",
        "/api/v3/config/naming/1",
        Some(json!({"colonReplacementFormat": "custom",
                    "standardMovieFormat": "{Movie Title} {Release Year}",
                    "movieFolderFormat": "{Movie Title}"})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    let kept = send(&app, "GET", "/api/v3/config/naming", None).await;
    assert_eq!(kept.body["colonReplacementFormat"], "dash");
    assert_eq!(
        kept.body["standardMovieFormat"],
        "{Movie Title} {Release Year}"
    );

    // A partial body changes only what it sends (D212).
    let partial = send(
        &app,
        "PUT",
        "/api/v3/config/naming/1",
        Some(json!({"RENAMEMOVIES": false})),
    )
    .await;
    assert_eq!(partial.status, StatusCode::ACCEPTED, "{}", partial.body);
    let mut expected = kept.body.clone();
    expected["renameMovies"] = json!(false);
    assert_eq!(partial.body, expected, "the rest kept");
    let stored = send(&app, "GET", "/api/v3/config/naming", None).await;
    assert_eq!(stored.body, expected);
}

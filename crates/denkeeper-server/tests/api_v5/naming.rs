//! Naming settings, renames and how files and folders are shaped.

use axum::http::StatusCode;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::command;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app, app_with_folders, first_validation_failure, hear_everything, import_folders,
    library_with_show, queued_notices, send, write_file,
};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn files_are_previewed_and_renamed_to_the_naming_settings(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let _receiver = hear_everything(&app).await;
    let folders = import_folders(&pool, show.series).await;
    let old = "Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv";
    write_file(&folders.series.join(old), 1024);
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();

    // Renaming off: the scan's file keeps its own name, nothing to do.
    let none = send(
        &app,
        "GET",
        &format!("/api/v5/rename?seriesId={}", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/rename", none.status, &none.body);
    assert_eq!(none.body, json!([]));
    let missing = send(&app, "GET", "/api/v5/rename?seriesId=999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let empty = send(&app, "GET", "/api/v5/rename/bulk", None).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST);
    assert_eq!(empty.body["message"], "seriesIds must be provided");

    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] =
        json!("{Series Title} - S{season:00}E{episode:00}{ - Release Group}");
    naming["seasonFolderFormat"] = json!("S{season:00}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let new = "S01/Possible Agents - S01E03 - OLD.mkv";
    let previews = send(
        &app,
        "GET",
        &format!("/api/v5/rename?seriesId={}&seasonNumber=1", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/rename", previews.status, &previews.body);
    assert_eq!(previews.body[0]["existingPath"], old, "{}", previews.body);
    assert_eq!(previews.body[0]["newPath"], new);
    assert_eq!(previews.body[0]["episodeNumbers"], json!([3]));
    let bulk = send(
        &app,
        "GET",
        &format!(
            "/api/v5/rename/bulk?seriesIds={}&seriesIds=999",
            show.series
        ),
        None,
    )
    .await;
    spec.check("get", "/api/v5/rename/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body.as_array().unwrap().len(), 1);
    let other_season = send(
        &app,
        "GET",
        &format!("/api/v5/rename?seriesId={}&seasonNumber=2", show.series),
        None,
    )
    .await;
    assert_eq!(other_season.body, json!([]));

    let file_id = previews.body[0]["episodeFileId"].as_i64().unwrap();
    let result = denkeeper_server::import::rename::rename_series_files(
        &pool,
        show.series,
        Some(&[i32::try_from(file_id).unwrap()]),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result.renamed, 1);
    assert!(
        folders.series.join(new).exists(),
        "the renamed file is at its new path: {new}"
    );
    assert!(
        !folders.series.join("Season 1").exists(),
        "the emptied folder is removed"
    );
    let relative: String =
        sqlx::query_scalar("SELECT relative_path FROM episode_files WHERE id = $1")
            .bind(i32::try_from(file_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(relative, new);
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=episodeFileRenamed",
            show.series
        ),
        None,
    )
    .await;
    assert_eq!(
        history.body[0]["data"]["relativePath"], new,
        "{}",
        history.body
    );
    assert_eq!(history.body[0]["data"]["sourceRelativePath"], old);
    let events: Vec<(String, Value)> = queued_notices(&pool).await;
    let (event, notice) = events.last().unwrap();
    assert_eq!(event, "Rename");
    assert_eq!(notice["files"][0]["previousRelativePath"], old);
    let again = send(
        &app,
        "GET",
        &format!("/api/v5/rename?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(again.body, json!([]), "nothing left to rename");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn naming_settings_are_validated_and_give_examples(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool);
    let naming = send(&app, "GET", "/api/v5/settings/naming", None).await;
    spec.check(
        "get",
        "/api/v5/settings/naming",
        naming.status,
        &naming.body,
    );
    assert_eq!(naming.body["renameEpisodes"], false);
    assert_eq!(naming.body["multiEpisodeStyle"], 5);
    assert_eq!(naming.body["seasonFolderFormat"], "Season {season}");

    let examples = send(&app, "GET", "/api/v5/settings/naming/examples", None).await;
    spec.check(
        "get",
        "/api/v5/settings/naming/examples",
        examples.status,
        &examples.body,
    );
    assert_eq!(
        examples.body["singleEpisodeExample"], "The.Series.Title's!.S01E01.1080p.WEBDL.x264-EVOLVE",
        "renaming off keeps the scene name"
    );
    let asked = send(
        &app,
        "GET",
        "/api/v5/settings/naming/examples?id=1&renameEpisodes=true&multiEpisodeStyle=2&standardEpisodeFormat=%7BSeries.Title%7D.S%7Bseason%3A00%7DE%7Bepisode%3A00%7D&seriesFolderFormat=%7BSeries%20TitleYear%7D&seasonFolderFormat=S%7Bseason%3A00%7D&specialsFolderFormat=",
        None,
    )
    .await;
    assert_eq!(
        asked.body["singleEpisodeExample"],
        "The.Series.Title's!.S01E01"
    );
    assert_eq!(
        asked.body["multiEpisodeExample"],
        "The.Series.Title's!.S01E01E02E03"
    );
    assert_eq!(
        asked.body["dailyEpisodeExample"],
        Value::Null,
        "no daily format given"
    );
    assert_eq!(
        asked.body["seriesFolderExample"],
        "The Series Title's! (2010)"
    );
    assert_eq!(asked.body["seasonFolderExample"], "S01");
    assert_eq!(asked.body["specialsFolderExample"], Value::Null);

    let mut changed = naming.body.clone();
    changed["renameEpisodes"] = json!(true);
    changed["multiEpisodeStyle"] = json!(9);
    changed["standardEpisodeFormat"] = json!("{Series Title}");
    changed["seasonFolderFormat"] = json!("Season");
    let invalid = send(
        &app,
        "PUT",
        "/api/v5/settings/naming/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    first_validation_failure(spec, &invalid.body);
    let messages: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "'Multi Episode Style' must be between 0 and 5. You entered 9.",
            "Must contain season and episode numbers OR Original Title",
            "Must contain season number",
        ]
    );
    // Every token there, but the names don't parse back.
    changed["multiEpisodeStyle"] = json!(5);
    changed["seasonFolderFormat"] = json!("Season {season}");
    changed["standardEpisodeFormat"] = json!("{season}{episode}");
    let unparsable = send(
        &app,
        "PUT",
        "/api/v5/settings/naming/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(
        unparsable.status,
        StatusCode::BAD_REQUEST,
        "{}",
        unparsable.body
    );
    assert_eq!(unparsable.body[0]["propertyName"], "StandardEpisodeFormat");
    assert_eq!(
        unparsable.body[0]["errorMessage"],
        "Produces invalid file names"
    );

    changed["standardEpisodeFormat"] =
        json!("{Series Title} - S{season:00}E{episode:00} - {Episode Title}");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/naming/1",
        Some(changed.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v5/settings/naming/{id}",
        saved.status,
        &saved.body,
    );
    let again = send(&app, "GET", "/api/v5/settings/naming/1", None).await;
    spec.check(
        "get",
        "/api/v5/settings/naming/{id}",
        again.status,
        &again.body,
    );
    assert_eq!(again.body, changed);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn media_management_shapes_files_and_folders(pool: PgPool) {
    let server_folders = TestFolders::new();
    use chrono::TimeZone;
    use denkeeper_server::import::manual_import::run_manual_import;
    use std::os::unix::fs::PermissionsExt;
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("tv");
    let series = root.join("Possible Agents");
    std::fs::create_dir_all(root.join("Another Show")).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(series.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["createEmptySeriesFolders"] = json!(true);
    settings["setPermissionsLinux"] = json!(true);
    settings["chmodFolder"] = json!("750");
    settings["fileDate"] = json!("localAirDate");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    // A scan makes the missing series folder, with the permissions.
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert!(series.is_dir(), "Create Empty Series Folders");
    assert_eq!(
        std::fs::metadata(&series).unwrap().permissions().mode() & 0o777,
        0o750
    );

    // An import: the file dated from the air time, without execute bits.
    let aired = chrono::Utc.with_ymd_and_hms(2003, 1, 25, 20, 0, 0).unwrap();
    let episode: i32 = sqlx::query_scalar(
        "UPDATE episodes SET air_date_utc = $2 WHERE series_id = $1
           AND display_season_number = 1 AND display_episode_number = 3 RETURNING id",
    )
    .bind(show.series)
    .bind(aired)
    .fetch_one(&pool)
    .await
    .unwrap();
    let source = folder
        .path()
        .join("downloads/Possible.Agents.S01E03.720p.HDTV.x264-GRP.mkv");
    write_file(&source, 64);
    run_manual_import(
        &pool,
        &server_folders,
        &command(
            "ManualImport",
            json!({"importMode": "move", "files": [{
                "path": source.to_str().unwrap(), "seriesId": show.series, "episodeIds": [episode],
            }]}),
        ),
    )
    .await
    .unwrap();
    let relative: String = sqlx::query_scalar(
        "SELECT relative_path FROM episode_files WHERE relative_path LIKE '%S01E03%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let imported = series.join(&relative);
    let metadata = std::fs::metadata(&imported).unwrap();
    assert_eq!(
        metadata.permissions().mode() & 0o777,
        0o640,
        "the folder mask without x"
    );
    assert_eq!(
        chrono::DateTime::<chrono::Utc>::from(metadata.modified().unwrap()).timestamp(),
        aired.timestamp()
    );
    let season = imported.parent().unwrap().to_path_buf();
    assert_eq!(
        std::fs::metadata(&season).unwrap().permissions().mode() & 0o777,
        0o750
    );

    // Empty folders go after a scan, and after a delete the emptied season.
    settings["deleteEmptyFolders"] = json!(true);
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    std::fs::create_dir_all(series.join("Season 9/Empty")).unwrap();
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert!(
        !series.join("Season 9").exists(),
        "the scan removes the empty season folder"
    );
    let file_id: i64 =
        sqlx::query_scalar("SELECT id::bigint FROM episode_files WHERE relative_path = $1")
            .bind(&relative)
            .fetch_one(&pool)
            .await
            .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/episodefile/{file_id}"),
        None,
    )
    .await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    assert!(
        !season.exists(),
        "the season folder emptied by the delete goes"
    );
}

//! Disk scans, downloads folder scans and extra files.

use axum::http::StatusCode;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::command;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::{
    app, app_with_folders, automatic_setup, episode_has_file, finished_torrent, hear_everything,
    import_folders, library_with_show, magnet_item, queued_notices, send, torznab_feed, write_file,
};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_disk_scan_finds_files_and_an_import_upgrades_them(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let _receiver = hear_everything(&app).await;
    let folders = import_folders(&pool, show.series).await;
    // Upgrades on, up to Bluray-1080p.
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let old = folders
        .series
        .join("Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv");
    write_file(&old, 1024);
    // S01E01 and S01E02 swap places in the DVD order, so a file for either
    // is left for review (D14); the scan test uses an episode every order
    // agrees on.
    write_file(
        &folders
            .series
            .join("Season 2/Possible.Agents.S02E01.720p.HDTV.x264-OLD.mkv"),
        1024,
    );
    write_file(&folders.series.join("Season 1/notes.mkv"), 10);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(
        (scanned.added, scanned.removed, scanned.unmatched),
        (2, 0, 1)
    );
    assert!(
        episode_has_file(&app, show.series, 1, 3).await,
        "the scan links the new file to S01E03"
    );

    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "an upgrade over HDTV"
    );
    write_file(&folders.downloads.join(format!("{name}.mkv")), 2048);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 6),
            &format!("{name}.mkv"),
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    assert!(!old.exists(), "the replaced file is deleted");
    assert!(
        folders.series.join(format!("Season 1/{name}.mkv")).exists(),
        "{:?}",
        std::fs::read_dir(folders.series.join("Season 1"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>()
    );
    let deleted = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=episodeFileDeleted",
            show.series
        ),
        None,
    )
    .await;
    assert_eq!(
        deleted.body[0]["data"]["reason"], "Upgrade",
        "{}",
        deleted.body
    );

    // A file removed by hand is found missing by the next scan.
    std::fs::remove_file(
        folders
            .series
            .join("Season 2/Possible.Agents.S02E01.720p.HDTV.x264-OLD.mkv"),
    )
    .unwrap();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!((scanned.added, scanned.removed), (0, 1));
    assert!(
        !episode_has_file(&app, show.series, 2, 1).await,
        "the scan unlinks the missing file from S02E01"
    );
    // Sonarr's `HistoryService` writes its `episodeFileDeleted` row.
    let deleted = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=episodeFileDeleted",
            show.series
        ),
        None,
    )
    .await;
    let missing: Vec<&Value> = deleted
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["data"]["reason"] == "MissingFromDisk")
        .collect();
    assert_eq!(missing.len(), 1, "one row for S02E01: {}", deleted.body);
    assert!(
        missing[0]["sourceTitle"]
            .as_str()
            .unwrap()
            .ends_with("Season 2/Possible.Agents.S02E01.720p.HDTV.x264-OLD.mkv"),
        "the full path: {}",
        missing[0]
    );

    let notices = queued_notices(&pool).await;
    let deletes: Vec<(String, Value, Value)> = notices
        .iter()
        .filter(|(event, _)| event.starts_with("EpisodeFileDelete"))
        .map(|(event, notice)| {
            (
                event.clone(),
                notice["deleteReason"].clone(),
                notice["file"]["relativePath"].clone(),
            )
        })
        .collect();
    assert_eq!(
        deletes,
        [
            (
                "EpisodeFileDeleteForUpgrade".to_owned(),
                json!("Upgrade"),
                json!("Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv")
            ),
            (
                "EpisodeFileDelete".to_owned(),
                json!("MissingFromDisk"),
                json!("Season 2/Possible.Agents.S02E01.720p.HDTV.x264-OLD.mkv")
            ),
        ]
    );
    let upgrade = notices
        .iter()
        .find(|(event, _)| event == "Download")
        .unwrap();
    assert_eq!(upgrade.1["replacedFiles"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_downloads_folder_scan_imports_what_it_can(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_downloaded_episodes_scan;
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    std::fs::create_dir_all(format!("{root}/downloads/{release}")).unwrap();
    let file = format!("{root}/downloads/{release}/{release}.mkv");
    std::fs::write(&file, b"video").unwrap();
    std::fs::write(
        format!("{root}/downloads/Unknown.Show.S01E01.mkv"),
        b"video",
    )
    .unwrap();

    let message = run_downloaded_episodes_scan(
        &pool,
        &server_folders,
        &command(
            "DownloadedEpisodesScan",
            json!({"path": format!("{root}/downloads")}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        message.starts_with("Manually imported 1 files"),
        "{message}"
    );
    assert!(
        message.contains("Unknown.Show.S01E01.mkv: Unknown Series"),
        "{message}"
    );
    assert!(
        !std::path::Path::new(&file).exists(),
        "moved: no download holds it"
    );
    let files = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(files.body.as_array().unwrap().len(), 2, "{}", files.body);

    // Again: nothing left to import, and the reason is given.
    let nothing = run_downloaded_episodes_scan(
        &pool,
        &server_folders,
        &command(
            "DownloadedEpisodesScan",
            json!({"path": format!("{root}/downloads")}),
        ),
    )
    .await
    .unwrap_err();
    assert!(
        nothing.message.starts_with("Nothing imported"),
        "{nothing:?}"
    );
    let missing = run_downloaded_episodes_scan(
        &pool,
        &server_folders,
        &command(
            "DownloadedEpisodesScan",
            json!({"path": format!("{root}/gone")}),
        ),
    )
    .await
    .unwrap_err();
    assert!(missing.message.contains("doesn't exist"), "{missing:?}");
    let no_path = run_downloaded_episodes_scan(
        &pool,
        &server_folders,
        &command("DownloadedEpisodesScan", json!({})),
    )
    .await
    .unwrap_err();
    assert_eq!(no_path.message, "A path must be provided");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn extra_files_come_with_their_episode_and_go_with_it(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_manual_import;
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(format!("{library_folder}/Season 1")).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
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
    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    let source = format!("{root}/downloads/{release}");
    std::fs::create_dir_all(format!("{source}/Subs")).unwrap();
    std::fs::write(format!("{source}/{release}.mkv"), b"video").unwrap();
    std::fs::write(format!("{source}/Subs/{release}.en.srt"), b"subtitle").unwrap();
    std::fs::write(format!("{source}/{release}.nfo"), b"info").unwrap();
    std::fs::write(format!("{source}/readme.txt"), b"not wanted").unwrap();
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    let episode = episodes
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|episode| episode["seasonNumber"] == 1 && episode["episodeNumber"] == 3)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    run_manual_import(
        &pool,
        &server_folders,
        &command(
            "ManualImport",
            json!({"importMode": "move", "files": [{
                "path": format!("{source}/{release}.mkv"),
                "folderName": release,
                "seriesId": show.series,
                "episodeIds": [episode],
            }]}),
        ),
    )
    .await
    .unwrap();
    let extras: Vec<(String, String, Option<i32>)> = sqlx::query_as(
        "SELECT kind, relative_path, language_id FROM extra_files ORDER BY kind, relative_path",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(extras.len(), 2, "{extras:?}");
    let (kind, subtitle, language) = &extras[1];
    assert_eq!(kind, "subtitle");
    assert_eq!(*language, Some(1), "English");
    assert!(
        subtitle.starts_with("Season 1/") && subtitle.ends_with(".en.srt"),
        "{subtitle}"
    );
    assert_eq!(
        std::fs::read(format!("{library_folder}/{subtitle}")).unwrap(),
        b"subtitle"
    );
    assert!(extras[0].1.ends_with(".nfo"), "{extras:?}");
    assert!(
        !std::path::Path::new(&format!("{source}/Subs/{release}.en.srt")).exists(),
        "moved with the episode"
    );
    assert!(
        std::path::Path::new(&format!("{source}/readme.txt")).exists(),
        "not wanted"
    );

    // The episode file deleted: its extras go too.
    let file_id: i32 =
        sqlx::query_scalar("SELECT episode_file_id FROM extra_files WHERE kind = 'subtitle'")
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
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    assert!(
        !std::path::Path::new(&format!("{library_folder}/{subtitle}")).exists(),
        "deleting an episode file deletes its subtitle"
    );
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM extra_files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_disk_scan_takes_in_the_extras_already_there(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let series = folder.path().join("Possible Agents");
    sqlx::query("UPDATE series SET path = $1")
        .bind(series.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let video = "Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD";
    write_file(&series.join(format!("{video}.mkv")), 1024);
    std::fs::write(series.join(format!("{video}.en.forced.srt")), "1\n").unwrap();
    std::fs::write(series.join(format!("{video}.sfv")), "x").unwrap();
    std::fs::write(
        series.join(format!("{video}.nfo")),
        "<episodedetails><title>Three</title></episodedetails>",
    )
    .unwrap();
    std::fs::write(series.join(format!("{video}-thumb.jpg")), "jpg").unwrap();
    std::fs::write(series.join("tvshow.nfo"), "<tvshow></tvshow>").unwrap();
    std::fs::write(series.join("season01-poster.jpg"), "jpg").unwrap();
    std::fs::write(series.join("readme.md"), "about").unwrap();
    std::fs::write(
        series.join("Season 1/Possible.Agents.S01E05.sfv"),
        "no file",
    )
    .unwrap();

    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the video");
    // path | kind | metadata type | has an episode file | language | tags
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT concat_ws(' | ', relative_path, kind, coalesce(metadata_type, '-'),
                (episode_file_id IS NOT NULL)::text, coalesce(language_id::text, '-'),
                array_to_string(language_tags, ','))
         FROM extra_files ORDER BY relative_path",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [
            format!("{video}-thumb.jpg | metadata | EpisodeImage | true | - | "),
            format!("{video}.en.forced.srt | subtitle | - | true | 1 | forced"),
            format!("{video}.nfo | metadata | EpisodeMetadata | true | - | "),
            format!("{video}.sfv | other | - | true | - | "),
            "season01-poster.jpg | metadata | SeasonImage | false | - | ".to_owned(),
            "tvshow.nfo | metadata | SeriesMetadata | false | - | ".to_owned(),
        ],
        "readme.md and the S01E05 file (no episode file) are left out"
    );

    std::fs::remove_file(series.join(format!("{video}.sfv"))).unwrap();
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM extra_files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 5, "the gone file's row is forgotten, nothing doubled");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn extras_of_a_vanished_episode_file_go_to_the_recycle_bin(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let series = folder.path().join("Possible Agents");
    let bin = folder.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(series.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["recycleBin"] = json!(bin.to_str().unwrap());
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let video = "Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD";
    write_file(&series.join(format!("{video}.mkv")), 1024);
    std::fs::write(series.join(format!("{video}.en.srt")), "1\n").unwrap();
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    let count = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM extra_files")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert_eq!(count().await, 1, "the subtitle is known");

    std::fs::remove_file(series.join(format!("{video}.mkv"))).unwrap();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.removed, 1);
    assert!(
        !series.join(format!("{video}.en.srt")).exists(),
        "the subtitle leaves the series folder"
    );
    assert!(
        bin.join("Possible Agents/Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.en.srt")
            .exists(),
        "into the recycle bin"
    );
    assert_eq!(count().await, 0);
}

/// A library made of links whose disk is offline: upstream's `GetFiles`
/// lists a broken link without reading it, so the scan keeps the file's
/// record, writes no `episodeFileDeleted` history and leaves its episode
/// monitored; a broken link without a record isn't taken in.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_disk_scan_keeps_a_file_behind_a_broken_link(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    sqlx::query("UPDATE episodes SET monitored = true WHERE series_id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"autoUnmonitorPreviouslyDownloadedEpisodes": true}),
    )
    .await
    .unwrap();
    let other_disk = tempfile::tempdir().unwrap();
    let target = other_disk
        .path()
        .join("Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv");
    write_file(&target, 1024);
    let season = folders.series.join("Season 1");
    std::fs::create_dir_all(&season).unwrap();
    std::os::unix::fs::symlink(
        &target,
        season.join("Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv"),
    )
    .unwrap();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the linked file is the episode's");

    // The other disk goes offline.
    std::fs::remove_file(&target).unwrap();
    let second_season = folders.series.join("Season 2");
    std::fs::create_dir_all(&second_season).unwrap();
    std::os::unix::fs::symlink(
        "/missing/s02e01.mkv",
        second_season.join("Possible.Agents.S02E01.720p.HDTV.x264-OLD.mkv"),
    )
    .unwrap();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(
        (scanned.added, scanned.removed),
        (0, 0),
        "nothing taken in, nothing forgotten"
    );
    let files: Vec<String> = sqlx::query_scalar(
        "SELECT relative_path FROM episode_files WHERE series_id = $1 ORDER BY relative_path",
    )
    .bind(show.series)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        files,
        ["Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv"],
        "the record behind the broken link is kept"
    );
    let deleted: i64 =
        sqlx::query_scalar("SELECT count(*) FROM history WHERE event_type = 'episodeFileDeleted'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(deleted, 0, "no deletion in the history");
    let monitored: bool = sqlx::query_scalar(
        "SELECT monitored FROM episodes WHERE series_id = $1
         AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(monitored, "the episode stays monitored");
}

/// A season folder the scan can list but not enter (its permissions
/// changed, say): the file in it is out of reach, not gone, so its record
/// stays, with no `episodeFileDeleted` history and its episode monitored.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_disk_scan_keeps_a_file_it_cant_read(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;
    let show = library_with_show(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    sqlx::query("UPDATE episodes SET monitored = true WHERE series_id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"autoUnmonitorPreviouslyDownloadedEpisodes": true}),
    )
    .await
    .unwrap();
    let season = folders.series.join("Season 1");
    std::fs::create_dir_all(&season).unwrap();
    let file = season.join("Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv");
    write_file(&file, 1024);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the file is the episode's");

    std::fs::set_permissions(&season, std::fs::Permissions::from_mode(0o600)).unwrap();
    let blocked = std::fs::metadata(&file).is_err();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series).await;
    std::fs::set_permissions(&season, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        blocked,
        "the test needs file permissions to apply: run it as a user without CAP_DAC_OVERRIDE"
    );
    let scanned = scanned.unwrap();
    assert_eq!(
        (scanned.added, scanned.removed),
        (0, 0),
        "nothing taken in, nothing forgotten"
    );
    let files: Vec<String> = sqlx::query_scalar(
        "SELECT relative_path FROM episode_files WHERE series_id = $1 ORDER BY relative_path",
    )
    .bind(show.series)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        files,
        ["Season 1/Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv"],
        "the record of the file out of reach is kept"
    );
    let deleted: i64 =
        sqlx::query_scalar("SELECT count(*) FROM history WHERE event_type = 'episodeFileDeleted'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(deleted, 0, "no deletion in the history");
    let monitored: bool = sqlx::query_scalar(
        "SELECT monitored FROM episodes WHERE series_id = $1
         AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(monitored, "the episode stays monitored");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_scanned_folder_goes_once_only_samples_are_left(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_downloaded_episodes_scan;
    library_with_show(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let scan = |path: String, mode: &str| {
        let pool = pool.clone();
        let server_folders = server_folders.cloned();
        let mode = mode.to_owned();
        async move {
            run_downloaded_episodes_scan(
                &pool,
                &server_folders,
                &command(
                    "DownloadedEpisodesScan",
                    json!({"path": path, "importMode": mode}),
                ),
            )
            .await
            .unwrap()
        }
    };

    let copied = "Possible.Agents.S02E01.720p.HDTV.x264-GRP";
    let copied_folder = format!("{root}/downloads/{copied}");
    std::fs::create_dir_all(&copied_folder).unwrap();
    std::fs::write(format!("{copied_folder}/{copied}.mkv"), b"video").unwrap();
    scan(copied_folder.clone(), "copy").await;
    assert!(
        std::path::Path::new(&copied_folder).is_dir(),
        "a copy leaves the folder"
    );

    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    let source = format!("{root}/downloads/{release}");
    std::fs::create_dir_all(format!("{source}/Sample")).unwrap();
    std::fs::write(format!("{source}/{release}.mkv"), b"video").unwrap();
    std::fs::write(format!("{source}/Sample/{release}.sample.mkv"), b"x").unwrap();
    std::fs::write(format!("{source}/{release}.nfo"), b"info").unwrap();
    scan(source.clone(), "auto").await;
    assert!(
        !std::path::Path::new(&source).exists(),
        "moved, with only a sample and an nfo left: the folder goes"
    );
    assert!(
        std::path::Path::new(&format!("{root}/downloads")).is_dir(),
        "the downloads root itself stays"
    );
}

/// A folder many releases share stays after a scan that moved files out
/// of it: only a release's own folder goes, one whose name gives the
/// series or the output folder of the download the scan names (upstream's
/// `ProcessFolder` imports nothing from a folder whose name gives no
/// series); never a download client's own folder.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_shared_downloads_folder_stays_after_a_scan(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_downloaded_episodes_scan;
    let show = library_with_show(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let scan = |body: Value| {
        let pool = pool.clone();
        let server_folders = server_folders.cloned();
        async move {
            run_downloaded_episodes_scan(
                &pool,
                &server_folders,
                &command("DownloadedEpisodesScan", body),
            )
            .await
            .unwrap()
            .unwrap()
        }
    };
    let is_file = |path: String| std::path::Path::new(&path).is_file();

    // No download named: each release's files are matched alone.
    let downloads = format!("{root}/downloads");
    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    std::fs::create_dir_all(format!("{downloads}/{release}")).unwrap();
    std::fs::write(format!("{downloads}/{release}/{release}.mkv"), b"video").unwrap();
    std::fs::write(format!("{downloads}/notes.txt"), b"mine").unwrap();
    std::fs::create_dir_all(format!("{downloads}/Some.Other.Release")).unwrap();
    std::fs::write(
        format!("{downloads}/Some.Other.Release/readme.txt"),
        b"theirs",
    )
    .unwrap();
    let message = scan(json!({"path": downloads, "importMode": "move"})).await;
    assert!(
        message.starts_with("Manually imported 1 files"),
        "{message}"
    );
    assert!(
        !is_file(format!("{downloads}/{release}/{release}.mkv")),
        "the release's file is moved"
    );
    for kept in ["notes.txt", "Some.Other.Release/readme.txt"] {
        assert!(
            is_file(format!("{downloads}/{kept}")),
            "{kept} stays: the folder isn't the release's"
        );
    }

    // A known download: its output folder goes, whatever it is called;
    // the folder holding it, scanned for it, doesn't.
    let blackhole = json!({"nzbFolder": format!("{root}/nzb"), "watchFolder": downloads});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Show drop".to_owned(),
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
    let series_id = show.series;
    let job = |id: &'static str, title: &'static str| {
        let pool = pool.clone();
        let output = format!("{downloads}/{id}");
        async move {
            std::fs::create_dir_all(&output).unwrap();
            std::fs::write(format!("{output}/{title}.mkv"), b"video").unwrap();
            std::fs::write(format!("{output}/{title}.nfo"), b"info").unwrap();
            sqlx::query(
                "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
                     output_path, total_size, remaining_size, client_status, state, series_id,
                     can_move_files)
                 VALUES ($1, $2, 'usenet', $3, $4, 5, 0, 'completed', 'importPending', $5, true)",
            )
            .bind(client_id)
            .bind(id)
            .bind(title)
            .bind(&output)
            .bind(series_id)
            .execute(&pool)
            .await
            .unwrap();
            output
        }
    };
    let own = job("job-2", "Possible.Agents.S02E02.720p.HDTV.x264-GRP").await;
    let message = scan(json!({"path": own, "downloadClientId": "job-2"})).await;
    assert!(
        message.starts_with("Manually imported 1 files"),
        "{message}"
    );
    assert!(
        !std::path::Path::new(&own).exists(),
        "the download's output folder goes, with only an nfo left"
    );
    let other = job("job-1", "Possible.Agents.S02E01.720p.HDTV.x264-GRP").await;
    let message = scan(json!({"path": downloads, "downloadClientId": "job-1"})).await;
    assert!(
        message.starts_with("Manually imported 1 files"),
        "{message}"
    );
    assert!(
        !is_file(format!(
            "{other}/Possible.Agents.S02E01.720p.HDTV.x264-GRP.mkv"
        )),
        "the download's file is moved"
    );
    for kept in ["notes.txt", "Some.Other.Release/readme.txt"] {
        assert!(
            is_file(format!("{downloads}/{kept}")),
            "{kept} stays: the folder scanned isn't the download's"
        );
    }
    // The download's own output folder goes, as after any import of it.
    assert!(
        !std::path::Path::new(&other).exists(),
        "the named download's own output folder goes"
    );

    // A client's category folder named after the series is the client's,
    // not a release's: it stays.
    let category = format!("{root}/categories/Possible Agents");
    // S01E03 again, better: the clean numbering the earlier parts left.
    let in_category = "Possible.Agents.S01E03.1080p.WEB-DL.x264-GRP";
    std::fs::create_dir_all(format!("{category}/{in_category}")).unwrap();
    std::fs::write(
        format!("{category}/{in_category}/{in_category}.mkv"),
        b"video",
    )
    .unwrap();
    std::fs::write(format!("{category}/other-app.txt"), b"theirs").unwrap();
    denkeeper_db::downloads::record_folders(
        &pool,
        client_id,
        &json!({"completed": category, "incomplete": null, "foreign": []}),
    )
    .await
    .unwrap();
    let message = scan(json!({"path": category, "importMode": "move"})).await;
    assert!(
        message.starts_with("Manually imported 1 files"),
        "{message}"
    );
    assert!(
        is_file(format!("{category}/other-app.txt")),
        "the client's own folder stays, with what else is in it"
    );
}

/// D262, upstream's `ImportApprovedEpisodes`: two files of one episode in
/// a scanned folder; the larger is imported, the other skipped, not one
/// replacing the other in path order.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_scan_imports_one_file_per_episode(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_downloaded_episodes_scan;
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let source = format!("{root}/downloads/Possible.Agents.S01E03.720p.HDTV.x264-GRP");
    std::fs::create_dir_all(&source).unwrap();
    // The larger sorts first by path: path order would let the smaller
    // replace it.
    std::fs::write(
        format!("{source}/Possible.Agents.S01E03.720p.HDTV.x264-AAA.mkv"),
        vec![b'x'; 50],
    )
    .unwrap();
    std::fs::write(
        format!("{source}/Possible.Agents.S01E03.720p.HDTV.x264-BBB.mkv"),
        b"video",
    )
    .unwrap();
    let message = run_downloaded_episodes_scan(
        &pool,
        &server_folders,
        &command(
            "DownloadedEpisodesScan",
            json!({"path": source, "importMode": "copy"}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        message.starts_with("Manually imported 1 files")
            && message
                .contains("BBB.mkv: Episode already imported from another file of this download"),
        "{message}"
    );
    let files = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    let imported: Vec<&serde_json::Value> = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|file| file["size"] == 50)
        .collect();
    assert_eq!(imported.len(), 1, "the larger stays: {}", files.body);
}

/// D262: a posted path with `..` is refused, though its components would
/// pass for a file in the series' folder.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_refuses_a_path_through_a_parent(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_manual_import;
    let show = library_with_show(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    std::fs::create_dir_all(&library_folder).unwrap();
    std::fs::create_dir_all(format!("{root}/tv/Other")).unwrap();
    std::fs::write(format!("{root}/tv/Other/e.mkv"), b"video").unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let episode: i32 = sqlx::query_scalar("SELECT id FROM episodes WHERE series_id = $1 LIMIT 1")
        .bind(show.series)
        .fetch_one(&pool)
        .await
        .unwrap();
    let outcome = run_manual_import(
        &pool,
        &server_folders,
        &command(
            "ManualImport",
            json!({"importMode": "move", "files": [{
                "path": format!("{library_folder}/../Other/e.mkv"),
                "seriesId": show.series,
                "episodeIds": [episode],
            }]}),
        ),
    )
    .await;
    assert!(
        format!("{outcome:?}").contains("Not a plain path"),
        "{outcome:?}"
    );
    assert!(std::path::Path::new(&format!("{root}/tv/Other/e.mkv")).exists());
}

//! Completed download handling: imports, upgrades, scripts and rejections.

use axum::http::StatusCode;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::program::stand_in_program;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app, automatic_setup, episode_has_file, episode_id, finished_torrent, hear_everything,
    import_folders, library_with_show, magnet_item, queued_notices, send, torznab_feed, ui_page,
    write_file,
};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_finished_torrent_is_hardlinked_into_the_series_folder(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let receiver = hear_everything(&app).await;
    let folders = import_folders(&pool, show.series).await;
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 5)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let source = folders.downloads.join(name).join(format!("{name}.mkv"));
    write_file(&source, 2048);
    write_file(
        &folders
            .downloads
            .join(name)
            .join("Sample")
            .join("sample.mkv"),
        10,
    );
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 5),
            name,
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();

    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
    let destination = folders.series.join("Season 1").join(format!("{name}.mkv"));
    assert!(destination.exists(), "{}", destination.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            std::fs::metadata(&source).unwrap().ino(),
            std::fs::metadata(&destination).unwrap().ino(),
            "hardlinked: the torrent keeps seeding the same file"
        );
    }
    assert!(
        episode_has_file(&app, show.series, 1, 3).await,
        "the import links the file to S01E03"
    );
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=downloadFolderImported",
            show.series
        ),
        None,
    )
    .await;
    let imported = &history.body[0];
    assert_eq!(imported["sourceTitle"], name, "{}", history.body);
    assert_eq!(
        imported["data"]["importedPath"],
        destination.to_string_lossy().as_ref()
    );
    assert_eq!(imported["quality"]["quality"]["name"], "WEBDL-1080p");
    let states: Vec<(String, String)> =
        sqlx::query_as("SELECT relative_path, state FROM download_files ORDER BY relative_path")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        states,
        [(format!("{name}.mkv"), "imported".to_owned())],
        "the sample isn't listed: its folder is skipped"
    );
    let events: Vec<String> = queued_notices(&pool)
        .await
        .into_iter()
        .map(|(e, _)| e)
        .collect();
    assert_eq!(events, ["Grab", "Download", "ImportComplete"]);
    let complete = queued_notices(&pool).await[2].1.clone();
    assert_eq!(
        complete["destinationPath"],
        folders.series.join("Season 1").to_string_lossy().as_ref()
    );
    assert_eq!(complete["release"]["quality"], "WEBDL-1080p", "{complete}");
    denkeeper_server::notifications::delivery::deliver_due(&pool)
        .await
        .unwrap();
    let payload = receiver.received().last().unwrap().body.clone();
    assert_eq!(
        payload["eventType"], "Download",
        "import complete, as upstream"
    );
    assert_eq!(
        payload["episodeFiles"][0]["relativePath"],
        format!("Season 1/{name}.mkv")
    );
    assert_eq!(payload["downloadClientType"], "Transmission", "{payload}");

    // Another poll changes nothing (D8): the download stays imported.
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "imported");
}

/// D216: with Use Reflinks on, a torrent's file placed by a reflink is
/// recorded with its source's device, inode and size, which the download
/// keeps, so Activity > Cleanup keeps the download; placed by a hard link
/// (a filesystem without reflinks), nothing is recorded. The folders are
/// in the build's target folder, whose filesystem may make reflinks.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_reflinked_import_records_its_source(pool: PgPool) {
    use std::os::unix::fs::MetadataExt;
    let server_folders = TestFolders::new();
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"useReflinks": true}),
    )
    .await
    .unwrap();
    let root = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let supported = denkeeper_test_support::fixtures::reflinks_in(root.path());
    let series_folder = root.path().join("tv/Possible Agents");
    let downloads = root.path().join("downloads");
    std::fs::create_dir_all(root.path().join("tv")).unwrap();
    std::fs::create_dir_all(&downloads).unwrap();
    sqlx::query("UPDATE series SET path = $2, season_folder = true WHERE id = $1")
        .bind(show.series)
        .bind(series_folder.to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM episode_files WHERE series_id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 5)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let source = downloads.join(name).join(format!("{name}.mkv"));
    write_file(&source, 2048);
    let before = std::fs::metadata(&source).unwrap();
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(&format!("{:040x}", 5), name, &downloads)];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();

    let destination = series_folder.join("Season 1").join(format!("{name}.mkv"));
    let placed = std::fs::metadata(&destination).unwrap();
    let recorded = denkeeper_db::downloads::reflinked_sources(&pool)
        .await
        .unwrap();
    if !supported {
        assert_eq!(placed.ino(), before.ino(), "no reflinks here: hardlinked");
        assert!(
            recorded.is_empty(),
            "hardlinked: nothing recorded: {recorded:?}"
        );
    } else {
        assert_eq!(placed.nlink(), 1, "a reflink: a file of its own");
        assert_eq!(
            recorded,
            [denkeeper_db::downloads::ReflinkedSource {
                library_path: destination.to_string_lossy().into_owned(),
                source_dev: before.dev(),
                source_ino: before.ino(),
                source_size: 2048,
                library_dev: placed.dev(),
                library_ino: placed.ino(),
            }],
            "the reflink's source, the download's file"
        );
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_imported_download_moves_to_the_post_import_category_once(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let clients = send(&app, "GET", "/api/v5/downloadclient", None).await;
    let mut client = clients.body[0].clone();
    for field in client["fields"].as_array_mut().unwrap() {
        if field["name"] == "tvImportedCategory" {
            field["value"] = json!("tv-imported");
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/downloadclient/{}?skipTesting=true", client["id"]),
        Some(client),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let folders = import_folders(&pool, show.series).await;
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 5)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    write_file(
        &folders.downloads.join(name).join(format!("{name}.mkv")),
        2048,
    );
    let hash = format!("{:040x}", 5);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(&hash, name, &folders.downloads)];
    });
    let marks = || {
        transmission
            .calls("torrent-set")
            .into_iter()
            .filter(|arguments| arguments.get("labels").is_some())
            .collect::<Vec<Value>>()
    };
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "imported", "the poll imports the download");
    assert_eq!(
        marks(),
        [json!({"ids": [hash], "labels": ["tv-imported"]})],
        "the import moves the torrent to the post-import category"
    );

    // The fake keeps listing it in its category: the next poll doesn't
    // mark it again.
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    assert_eq!(marks().len(), 1, "marked once: {:?}", marks());
}

/// A download grabbed again after its library file was deleted is a new
/// grab of it (upstream's latest history event is the grab): imported
/// again and marked in the client again, not left settled by the first
/// import (D8) while the episode stays missing.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_download_grabbed_again_is_imported_again(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let clients = send(&app, "GET", "/api/v5/downloadclient", None).await;
    let mut client = clients.body[0].clone();
    for field in client["fields"].as_array_mut().unwrap() {
        if field["name"] == "tvImportedCategory" {
            field["value"] = json!("tv-imported");
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v5/downloadclient/{}?skipTesting=true", client["id"]),
        Some(client),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let folders = import_folders(&pool, show.series).await;
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 5)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    write_file(
        &folders.downloads.join(name).join(format!("{name}.mkv")),
        2048,
    );
    let hash = format!("{:040x}", 5);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(&hash, name, &folders.downloads)];
    });
    let marks = || {
        transmission
            .calls("torrent-set")
            .into_iter()
            .filter(|arguments| arguments.get("labels").is_some())
            .collect::<Vec<Value>>()
    };
    let state = || async {
        sqlx::query_scalar::<_, String>("SELECT state FROM tracked_downloads")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let destination = folders.series.join("Season 1").join(format!("{name}.mkv"));
    assert!(destination.exists(), "imported: {}", destination.display());
    assert_eq!(state().await, "imported", "the first import");
    assert_eq!(marks().len(), 1, "marked once: {:?}", marks());

    // The library's file is deleted; the torrent keeps seeding its own.
    std::fs::remove_file(&destination).unwrap();
    sqlx::query("DELETE FROM episode_files WHERE series_id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    assert!(
        !destination.exists(),
        "a poll alone leaves the download settled"
    );

    // Grabbed again: the client answers with the download it holds.
    let indexer = send(&app, "GET", "/api/v5/indexer", None).await.body[0]["id"].clone();
    let episode = episode_id(&app, show.series, 1, 3).await;
    let search = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    let grabbed = send(
        &app,
        "POST",
        "/api/v5/release",
        Some(json!({"guid": "web", "indexerId": indexer})),
    )
    .await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(
        state().await,
        "downloading",
        "the grab starts the download over"
    );
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    assert!(
        destination.exists(),
        "imported again: {}",
        destination.display()
    );
    assert!(
        episode_has_file(&app, show.series, 1, 3).await,
        "the episode has its file again"
    );
    assert_eq!(state().await, "imported", "the second import");
    assert_eq!(
        marks().len(),
        2,
        "marked again after the new import: {:?}",
        marks()
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn imports_are_named_by_the_naming_settings(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] = json!(
        "{Series Title} - S{season:00}E{episode:00} - {Episode Title} [{Quality Full}]{-Release Group}"
    );
    naming["seasonFolderFormat"] = json!("S{season:00}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 7)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    write_file(&folders.downloads.join(name).join("abc.mkv"), 2048);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 7),
            name,
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let placed: Vec<String> = std::fs::read_dir(folders.series.join("S01"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(placed.len(), 1, "{placed:?}");
    assert!(
        placed[0].starts_with("Possible Agents - S01E03 - ")
            && placed[0].ends_with(" [WEBDL-1080p]-GRP.mkv"),
        "{placed:?}"
    );
    assert!(
        episode_has_file(&app, show.series, 1, 3).await,
        "the import links the renamed file to S01E03"
    );
    let (relative, scene): (String, Option<String>) =
        sqlx::query_as("SELECT relative_path, scene_name FROM episode_files WHERE series_id = $1")
            .bind(show.series)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(relative, format!("S01/{}", placed[0]));
    assert_eq!(scene.as_deref(), Some(name), "the download's title");
    // The grab's indexer is kept on the file (D191).
    let indexer: Option<String> =
        sqlx::query_scalar("SELECT indexer FROM episode_files WHERE series_id = $1")
            .bind(show.series)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(indexer.as_deref(), Some("Jackett tracker"));
}

/// An upgrade named as the file it replaces: the old one goes to the
/// recycle bin rather than being overwritten (D179).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_upgrade_of_the_same_name_recycles_the_old_file(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] = json!("{Series Title} - S{season:00}E{episode:00}");
    naming["seasonFolderFormat"] = json!("Season {season}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let bin = folders.downloads.parent().unwrap().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let mut media = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    media["recycleBin"] = json!(bin.to_string_lossy());
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(media),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let named = folders.series.join("Season 1/Possible Agents - S01E03.mkv");
    write_file(&named, 1024);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1);

    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1, "an upgrade");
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
    assert_eq!(
        std::fs::metadata(&named).unwrap().len(),
        2048,
        "the new file is in place"
    );
    let recycled = bin.join("Possible Agents/Season 1/Possible Agents - S01E03.mkv");
    assert_eq!(
        std::fs::metadata(&recycled).map(|file| file.len()).ok(),
        Some(1024),
        "the old file is in the recycle bin"
    );
}

/// An import script asking for its file to be named (`RenameRequested`)
/// onto the file it upgrades: the old one is set aside and recycled, as
/// in any import (D181), not overwritten.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_scripts_rename_onto_the_upgraded_file_recycles_it(pool: PgPool) {
    let server_folders = TestFolders::new();

    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] = json!("{Series Title} - S{season:00}E{episode:00}");
    naming["seasonFolderFormat"] = json!("Season {season}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("import.sh");
    stand_in_program(
        &script,
        "#!/bin/sh\nplaced=\"$(dirname \"$2\")/scripted.mkv\"\n\
         mkdir -p \"$(dirname \"$2\")\" && cp \"$1\" \"$placed\"\n\
         echo \"[MediaFile] $placed\"\necho '[MoveStatus] RenameRequested'\n",
    );
    let bin = folders.downloads.parent().unwrap().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let mut media = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    media["recycleBin"] = json!(bin.to_string_lossy());
    media["useScriptImport"] = json!(true);
    media["scriptImportPath"] = json!(script.to_string_lossy());
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(media),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let named = folders.series.join("Season 1/Possible Agents - S01E03.mkv");
    write_file(&named, 1024);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1);

    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1, "an upgrade");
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
    assert_eq!(
        std::fs::metadata(&named).unwrap().len(),
        2048,
        "the script's file took the name"
    );
    assert!(
        !folders.series.join("Season 1/scripted.mkv").exists(),
        "the script's name goes"
    );
    let recycled = bin.join("Possible Agents/Season 1/Possible Agents - S01E03.mkv");
    assert_eq!(
        std::fs::metadata(&recycled).map(|file| file.len()).ok(),
        Some(1024),
        "the old file is in the recycle bin"
    );
}

/// Upstream's `MediaFileDeletionService` on an upgrade's
/// `EpisodeFileDeletedEvent` (D93): with "Delete Empty Folders" on, the
/// season folder the replaced file leaves empty goes as the import
/// finishes, not at the next scan.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_upgrade_removes_the_folder_its_old_file_left_empty(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    // The old file sits in a season folder named otherwise than the
    // naming settings name it ("Season {season}").
    let old_folder = folders.series.join("Season 01");
    let old = old_folder.join("Possible.Agents.S01E03.720p.HDTV.x264-OLD.mkv");
    write_file(&old, 1024);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the old file is the episode's");
    let mut media = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    media["deleteEmptyFolders"] = json!(true);
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(media),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1, "an upgrade");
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
    assert!(
        folders.series.join(format!("Season 1/{name}.mkv")).exists(),
        "the new file is in its season folder"
    );
    assert!(!old.exists(), "the replaced file is gone");
    assert!(
        !old_folder.exists(),
        "the season folder the replaced file left empty goes with it"
    );
    assert!(folders.series.is_dir(), "the series folder stays");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_pack_missing_an_episode_leaves_the_queue_once_nothing_needs_the_user(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let _receiver = hear_everything(&app).await;
    let folders = import_folders(&pool, show.series).await;
    let name = "Possible.Agents.S02.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("pack", name, 7)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "the pack is grabbed"
    );
    let pack = folders.downloads.join(name);
    write_file(
        &pack.join("Possible.Agents.S02E01.1080p.WEB-DL-GRP.mkv"),
        2048,
    );
    write_file(&pack.join("bonus.mkv"), 2048);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 7),
            name,
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    assert_eq!(item["trackedDownloadState"], "importBlocked", "{item}");
    assert_eq!(item["statusMessages"][0]["title"], "bonus.mkv");
    assert_eq!(
        item["statusMessages"][0]["messages"][0],
        "Single episode file contains all episodes in seasons. Review file name or manually import",
        "an unparseable file takes the pack's title, as upstream"
    );
    assert!(
        episode_has_file(&app, show.series, 2, 1).await,
        "the good file is in"
    );
    // Blocked: connections hear it once, however many polls follow.
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let manual: Vec<Value> = queued_notices(&pool)
        .await
        .into_iter()
        .filter(|(event, _)| event == "ManualInteractionRequired")
        .map(|(_, notice)| notice)
        .collect();
    assert_eq!(manual.len(), 1);
    assert_eq!(manual[0]["downloadTitle"], name);
    assert_eq!(manual[0]["downloadStatus"], "Warning");
    assert_eq!(manual[0]["statusMessages"][0]["title"], "bonus.mkv");
    assert_eq!(manual[0]["series"]["title"], "Possible Agents");

    // The user deals with the odd file; S02E02 was never in the pack, which
    // doesn't keep the download in the queue (D8).
    std::fs::remove_file(pack.join("bonus.mkv")).unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
    assert!(
        !episode_has_file(&app, show.series, 2, 2).await,
        "S02E02 stays missing"
    );
    let imports: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history WHERE event_type = 'downloadFolderImported'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(imports, 1, "nothing imported twice");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_tba_episode_title_holds_the_import_while_the_name_needs_it(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    sqlx::query("UPDATE series SET path = $1")
        .bind(format!("{root}/tv/Possible Agents"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE episodes SET title = 'TBA', air_date_utc = now() - interval '1 hour'
         WHERE series_id = $1 AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .execute(&pool)
    .await
    .unwrap();
    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    std::fs::create_dir_all(format!("{root}/downloads/{release}")).unwrap();
    std::fs::write(
        format!("{root}/downloads/{release}/{release}.mkv"),
        b"video",
    )
    .unwrap();
    let rejections = || async {
        send(
            &app,
            "GET",
            &format!("/api/v5/manualimport?folder={root}/downloads"),
            None,
        )
        .await
        .body[0]["rejections"]
            .clone()
    };
    assert_eq!(
        rejections().await,
        json!([]),
        "the name doesn't use the title yet"
    );

    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] =
        json!("{Series Title} - S{season:00}E{episode:00} - {Episode Title}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let held = rejections().await;
    assert_eq!(held[0]["reason"], "titleTba", "{held}");
    assert_eq!(
        held[0]["message"],
        "Episode has a TBA title and recently aired"
    );
    assert_eq!(held[0]["type"], "temporary");

    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["episodeTitleRequired"] = json!("bulkSeasonReleases");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(
        rejections().await,
        json!([]),
        "one episode airing alone isn't a bulk release"
    );

    // An untitled episode that aired long ago by its date alone (TMDB gives
    // no time, D25) isn't held.
    settings["episodeTitleRequired"] = json!("always");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    sqlx::query(
        "UPDATE episodes SET title = NULL, air_date_utc = NULL, air_date = '2001-01-01'
         WHERE series_id = $1 AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(rejections().await, json!([]), "aired in 2001 by its date");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn rejected_files_fail_or_block_a_download_with_nothing_to_import(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None).await;
    let mut settings = settings.body;
    settings["userRejectedExtensions"] = json!("txt");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let executable = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    let notes = "Possible.Agents.S02E01.720p.HDTV.x264-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("exe", executable, 7),
            magnet_item("txt", notes, 8),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 2);
    write_file(&folders.downloads.join(executable).join("setup.exe"), 10);
    write_file(&folders.downloads.join(notes).join("notes.txt"), 10);
    transmission.with(|state| {
        state.torrents = vec![
            finished_torrent(&format!("{:040x}", 7), executable, &folders.downloads),
            finished_torrent(&format!("{:040x}", 8), notes, &folders.downloads),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let states: Vec<(String, String, Value)> = sqlx::query_as(
        "SELECT title, state, status_messages FROM tracked_downloads ORDER BY title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let message = |messages: &Value| messages[0]["messages"][0].as_str().unwrap_or("").to_owned();
    // Torznab fails executables and dangerous files by default, not the
    // user's extensions.
    assert_eq!(states[1].0, notes);
    assert_eq!(states[1].1, "importBlocked");
    assert_eq!(
        message(&states[1].2),
        "Caution: Found file with user defined rejected extension: .txt"
    );
    assert_eq!(states[0].0, executable);
    assert!(
        ["failedPending", "failed"].contains(&states[0].1.as_str()),
        "{states:?}"
    );
    assert_eq!(
        message(&states[0].2),
        "Caution: Found executable file with extension: .exe"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_import_script_places_the_file_and_can_refuse(pool: PgPool) {
    let server_folders = TestFolders::new();

    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("import.sh");
    let seen = scripts.path().join("seen.txt");
    stand_in_program(
        &script,
        &format!(
            "#!/bin/sh\ncase \"$1\" in *S02E01*) echo refused; exit 3;; \
             *S02E02*) exit 0;; esac\n\
             env | grep ^Sonarr_ | sort > '{seen}'\n\
             placed=\"$(dirname \"$2\")/scripted.mkv\"\n\
             mkdir -p \"$(dirname \"$2\")\" && cp \"$1\" \"$placed\"\n\
             echo \"[MediaFile] $placed\"\necho '[MoveStatus] RenameRequested'\n",
            seen = seen.display()
        ),
    );
    let settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None).await;
    let mut settings = settings.body;
    settings["useScriptImport"] = json!(true);
    settings["scriptImportPath"] = json!(script.to_string_lossy());
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    sqlx::query(
        r#"UPDATE general_config SET settings = '{"applicationUrl": "https://tv.example"}'"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let scripted = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    let refused = "Possible.Agents.S02E01.720p.HDTV.x264-GRP";
    let unplaced = "Possible.Agents.S02E02.720p.HDTV.x264-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("one", scripted, 7),
            magnet_item("two", refused, 8),
            magnet_item("three", unplaced, 9),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 3);
    for name in [scripted, refused, unplaced] {
        write_file(
            &folders.downloads.join(name).join(format!("{name}.mkv")),
            2048,
        );
    }
    transmission.with(|state| {
        state.torrents = vec![
            finished_torrent(&format!("{:040x}", 7), scripted, &folders.downloads),
            finished_torrent(&format!("{:040x}", 8), refused, &folders.downloads),
            finished_torrent(&format!("{:040x}", 9), unplaced, &folders.downloads),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();

    // The script's file was renamed to the naming settings' path.
    assert!(
        episode_has_file(&app, show.series, 1, 3).await,
        "the script's renamed file is linked to S01E03"
    );
    let season = folders.series.join("Season 1");
    let names: Vec<String> = std::fs::read_dir(&season)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(
        names[0] != "scripted.mkv" && names[0].ends_with(".mkv"),
        "{names:?}"
    );
    let seen = std::fs::read_to_string(&seen).unwrap();
    for line in [
        "Sonarr_Series_Title=Possible Agents",
        "Sonarr_TransferMode=HardLinkOrCopy",
        "Sonarr_EpisodeFile_SeasonNumber=1",
        "Sonarr_EpisodeFile_EpisodeNumbers=3",
        "Sonarr_Download_Client_Type=Transmission",
        "Sonarr_ApplicationUrl=https://tv.example",
    ] {
        assert!(seen.lines().any(|seen| seen == line), "{line} in {seen}");
    }

    // A script that fails blocks the import.
    assert!(
        !episode_has_file(&app, show.series, 2, 1).await,
        "a failed script leaves S02E01 without a file"
    );
    let (state, messages): (String, Value) =
        sqlx::query_as("SELECT state, status_messages FROM tracked_downloads WHERE title = $1")
            .bind(refused)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "importBlocked");
    assert!(
        messages
            .to_string()
            .contains("Script exited with non-zero exit code: 3"),
        "{messages}"
    );

    // A script that says it placed the file (MoveComplete by default) but
    // left none at the destination: nothing is recorded, as for movies.
    assert!(
        !episode_has_file(&app, show.series, 2, 2).await,
        "a script that placed no file records none"
    );
    let (state, messages): (String, Value) =
        sqlx::query_as("SELECT state, status_messages FROM tracked_downloads WHERE title = $1")
            .bind(unplaced)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "importBlocked", "{messages}");
    assert!(
        messages
            .to_string()
            .contains("Script output media file doesn't exist: "),
        "{messages}"
    );
}

/// The release grabbed for S01E03 before a better file reached the
/// library: its download is no upgrade when it finishes.
const WORSE: &str = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";

/// A download waiting for removal, and what the tests act on it with.
struct Waiting {
    show: crate::common::Library,
    app: axum::Router,
    transmission: FakeTransmission,
    folders: crate::common::ImportFolders,
    server_folders: TestFolders,
    /// The tracked download's id.
    id: i32,
    hash: String,
    /// The library's better file of S01E03.
    library_file: std::path::PathBuf,
}

impl Waiting {
    async fn poll(&self, pool: &PgPool) {
        denkeeper_server::downloads::monitor::refresh_monitored_downloads(
            pool,
            &self.server_folders,
        )
        .await
        .unwrap();
    }

    /// The client holds the download whole, its seed goal met
    /// (Transmission's global idle limit on a stopped torrent).
    fn seed_goal_met(&self) {
        let mut stopped =
            finished_torrent(&self.hash, &format!("{WORSE}.mkv"), &self.folders.downloads);
        stopped["status"] = json!(0);
        self.transmission.with(|state| {
            state
                .config
                .insert("idle-seeding-limit-enabled".to_owned(), json!(true));
            state.torrents = vec![stopped];
        });
    }

    fn removals(&self) -> Vec<Value> {
        self.transmission.calls("torrent-remove")
    }

    /// Its state, its later removal and whether it is still tracked.
    async fn row(&self, pool: &PgPool) -> (String, Option<String>, bool) {
        sqlx::query_as(
            "SELECT state, remove_when, gone_at IS NOT NULL FROM tracked_downloads WHERE id = $1",
        )
        .bind(self.id)
        .fetch_one(pool)
        .await
        .unwrap()
    }
}

/// [`WORSE`] grabbed, a WEB-DL of S01E03 put in the library meanwhile,
/// then the torrent finished (its seed goal met when `seed_goal_met`) and
/// polled: nothing imported, it waits for removal.
async fn waiting_download(pool: &PgPool, seed_goal_met: bool) -> Waiting {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(pool).await;
    let folders = import_folders(pool, show.series).await;
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(pool)
        .await
        .unwrap();
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("hdtv", WORSE, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(pool)
        .await
        .unwrap();
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "grabbed while the episode had no file"
    );
    let library_file = folders
        .series
        .join("Season 1/Possible.Agents.S01E03.1080p.WEB-DL-GRP.mkv");
    write_file(&library_file, 1024);
    let scanned = denkeeper_server::series_commands::rescan_series(pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the scan records the library file");
    write_file(&folders.downloads.join(format!("{WORSE}.mkv")), 2048);
    let mut waiting = Waiting {
        show,
        app,
        transmission,
        folders,
        server_folders,
        id: 0,
        hash: format!("{:040x}", 6),
        library_file,
    };
    if seed_goal_met {
        waiting.seed_goal_met();
    } else {
        let seeding = finished_torrent(
            &waiting.hash,
            &format!("{WORSE}.mkv"),
            &waiting.folders.downloads,
        );
        waiting
            .transmission
            .with(|state| state.torrents = vec![seeding]);
    }
    waiting.poll(pool).await;
    waiting.id = sqlx::query_scalar("SELECT id FROM tracked_downloads")
        .fetch_one(pool)
        .await
        .unwrap();
    waiting
}

/// The external sign-in the UI forms of these tests go through.
async fn ui_sign_in(pool: &PgPool) {
    denkeeper_db::host_settings::api_key(pool).await.unwrap();
    denkeeper_db::auth::set_auth_settings(
        pool,
        &denkeeper_db::auth::AuthSettings {
            method: "external".to_owned(),
            required: "enabled".to_owned(),
        },
    )
    .await
    .unwrap();
}

/// Denkeeper's own: a download nothing of which was imported because no
/// file is an upgrade waits for removal. It isn't removed, though the
/// client removes completed downloads and calls it removable, and the API
/// shows it blocked, with the reasons (upstream marks it imported and the
/// client removes it with its data).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_download_of_no_upgrade_waits_for_removal(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let waiting = waiting_download(&pool, true).await;
    let (state, remove_when, gone) = waiting.row(&pool).await;
    assert_eq!(
        (state.as_str(), remove_when, gone),
        ("awaitingRemoval", None, false),
        "it waits, with no removal chosen (the default)"
    );
    let removable: bool = sqlx::query_scalar("SELECT can_be_removed FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(removable, "the client calls it removable");
    waiting.poll(&pool).await;
    assert!(
        waiting.removals().is_empty(),
        "never removed on its own: {:?}",
        waiting.removals()
    );
    assert_eq!(
        std::fs::metadata(&waiting.library_file).unwrap().len(),
        1024,
        "the library's file stays"
    );

    let queue = send(&waiting.app, "GET", "/api/v5/queue", None).await;
    spec.check("get", "/api/v5/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    let item = &queue.body["records"][0];
    assert_eq!(item["trackedDownloadState"], "importBlocked", "{item}");
    assert_eq!(item["trackedDownloadStatus"], "warning", "{item}");
    assert!(
        item["statusMessages"][0]["title"]
            .as_str()
            .unwrap()
            .starts_with("Not imported: no file is an upgrade"),
        "{item}"
    );
    assert_eq!(item["statusMessages"][1]["title"], format!("{WORSE}.mkv"));
    assert_eq!(
        item["statusMessages"][1]["messages"],
        json!([
            "Not an upgrade for existing episode file(s). Existing quality: WEBDL-1080p. New Quality HDTV-720p."
        ])
    );

    // Activity > Queue lists it with its actions.
    ui_sign_in(&pool).await;
    let (_, page) = ui_page(&waiting.app, "GET", "/activity/queue", None).await;
    let import_anyway = format!("/activity/queue/{}/importanyway", waiting.id);
    for text in [
        "Waiting for removal",
        WORSE,
        "Import anyway",
        "Remove now",
        "Remove later",
        "Waits until you act",
        import_anyway.as_str(),
    ] {
        assert!(page.contains(text), "{text}: {page}");
    }
    assert!(
        episode_has_file(&waiting.app, waiting.show.series, 1, 3).await,
        "S01E03 keeps the library's file"
    );
}

/// Import anyway: the not-an-upgrade checks passed over, the download's
/// file replaces the library's as an upgrade would, the old one in the
/// recycle bin.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_waiting_download_imported_anyway_replaces_the_library_file(pool: PgPool) {
    let waiting = waiting_download(&pool, false).await;
    let bin = waiting.folders.downloads.parent().unwrap().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let mut media = send(
        &waiting.app,
        "GET",
        "/api/v5/settings/mediamanagement",
        None,
    )
    .await
    .body;
    media["recycleBin"] = json!(bin.to_string_lossy());
    let saved = send(
        &waiting.app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(media),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    ui_sign_in(&pool).await;
    let (status, _) = ui_page(
        &waiting.app,
        "POST",
        &format!("/activity/queue/{}/importanyway", waiting.id),
        Some(""),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(waiting.row(&pool).await.0, "imported");
    assert!(!waiting.library_file.exists(), "the old file is replaced");
    assert_eq!(
        std::fs::metadata(
            bin.join("Possible Agents/Season 1/Possible.Agents.S01E03.1080p.WEB-DL-GRP.mkv")
        )
        .map(|file| file.len())
        .ok(),
        Some(1024),
        "the old file is in the recycle bin"
    );
    let files = send(
        &waiting.app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", waiting.show.series),
        None,
    )
    .await;
    let files = files.body.as_array().unwrap();
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0]["quality"]["quality"]["name"], "HDTV-720p");
    let reason: String = sqlx::query_scalar(
        "SELECT data->>'reason' FROM history WHERE event_type = 'episodeFileDeleted'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(reason, "Upgrade");

    // It no longer waits: the form goes back to the queue, saying so.
    let (status, _) = ui_page(
        &waiting.app,
        "POST",
        &format!("/activity/queue/{}/importanyway", waiting.id),
        Some(""),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER, "back to the queue");
}

/// Remove now: from the client, keeping its data or not, and no longer
/// tracked.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_waiting_download_removed_now_leaves_the_client(pool: PgPool) {
    let waiting = waiting_download(&pool, false).await;
    ui_sign_in(&pool).await;
    let uri = format!("/activity/queue/{}/removenow", waiting.id);
    let (status, _) = ui_page(&waiting.app, "POST", &uri, Some("data=sometimes")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "only the two choices");
    assert!(waiting.removals().is_empty(), "{:?}", waiting.removals());
    let (status, _) = ui_page(&waiting.app, "POST", &uri, Some("data=keep")).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let removals = waiting.removals();
    assert_eq!(removals.len(), 1, "{removals:?}");
    assert_eq!(removals[0]["ids"][0], waiting.hash);
    assert_eq!(removals[0]["delete-local-data"], false, "its data kept");
    assert!(waiting.row(&pool).await.2, "no longer tracked");
    let queue = send(&waiting.app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
}

/// Remove later: on the client's seed goal, or after a number of days;
/// carried out by the poll.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_later_removal_goes_on_the_seed_goal_or_the_date(pool: PgPool) {
    let waiting = waiting_download(&pool, false).await;
    ui_sign_in(&pool).await;
    let uri = format!("/activity/queue/{}/removelater", waiting.id);
    let remove_later = |form: &'static str| {
        let app = waiting.app.clone();
        let uri = uri.clone();
        async move { ui_page(&app, "POST", &uri, Some(form)).await.0 }
    };
    assert_eq!(
        remove_later("when=days&days=0").await,
        StatusCode::BAD_REQUEST,
        "at least a day"
    );

    // After a number of days: not before.
    assert_eq!(
        remove_later("when=days&days=3").await,
        StatusCode::SEE_OTHER
    );
    let after: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT remove_after FROM tracked_downloads WHERE id = $1")
            .bind(waiting.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        after > chrono::Utc::now() + chrono::Duration::days(2),
        "three days from now: {after}"
    );
    waiting.poll(&pool).await;
    assert!(waiting.removals().is_empty(), "{:?}", waiting.removals());
    // The date passed: removed with its data, though still seeding.
    sqlx::query("UPDATE tracked_downloads SET remove_after = now() - interval '1 day'")
        .execute(&pool)
        .await
        .unwrap();
    waiting.poll(&pool).await;
    let removals = waiting.removals();
    assert_eq!(removals.len(), 1, "{removals:?}");
    assert_eq!(removals[0]["ids"][0], waiting.hash);
    assert_eq!(removals[0]["delete-local-data"], true, "with its data");

    // Back to waiting until the user acts: nothing more.
    assert_eq!(remove_later("when=never").await, StatusCode::SEE_OTHER);
    assert_eq!(waiting.row(&pool).await.1, None);
    waiting.poll(&pool).await;
    assert_eq!(waiting.removals().len(), 1, "kept waiting");

    // On the seed goal: not while seeding, then once it is met.
    assert_eq!(remove_later("when=seedGoal").await, StatusCode::SEE_OTHER);
    assert_eq!(waiting.row(&pool).await.1.as_deref(), Some("seedGoal"));
    waiting.poll(&pool).await;
    assert_eq!(waiting.removals().len(), 1, "still seeding");
    waiting.seed_goal_met();
    waiting.poll(&pool).await;
    let removals = waiting.removals();
    assert_eq!(removals.len(), 2, "{removals:?}");
    assert_eq!(removals[1]["delete-local-data"], true, "with its data");
}

/// Settings > Download Clients: with the seed goal removal on, a new
/// waiting download is removed once its seed goal is met.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_setting_removes_new_waiting_downloads_on_the_seed_goal(pool: PgPool) {
    denkeeper_db::downloads::save_remove_awaiting_on_seed_goal(&pool, true)
        .await
        .unwrap();
    let waiting = waiting_download(&pool, false).await;
    assert_eq!(
        waiting.row(&pool).await,
        (
            "awaitingRemoval".to_owned(),
            Some("seedGoal".to_owned()),
            false
        )
    );
    waiting.poll(&pool).await;
    assert!(waiting.removals().is_empty(), "still seeding");
    waiting.seed_goal_met();
    waiting.poll(&pool).await;
    assert_eq!(waiting.removals().len(), 1, "{:?}", waiting.removals());
}

/// D8 kept: a pack that imported some files, the others no upgrade, is
/// done (imported), not waiting.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_pack_partly_imported_with_the_rest_no_upgrade_is_done(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let name = "Possible.Agents.S02.720p.HDTV.x264-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("pack", name, 7)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1, "the pack");
    let library_file = folders
        .series
        .join("Season 2/Possible.Agents.S02E02.1080p.WEB-DL-GRP.mkv");
    write_file(&library_file, 1024);
    denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    let pack = folders.downloads.join(name);
    write_file(
        &pack.join("Possible.Agents.S02E01.720p.HDTV.x264-GRP.mkv"),
        2048,
    );
    write_file(
        &pack.join("Possible.Agents.S02E02.720p.HDTV.x264-GRP.mkv"),
        2048,
    );
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 7),
            name,
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "imported");
    assert!(
        episode_has_file(&app, show.series, 2, 1).await,
        "S02E01 is imported"
    );
    assert_eq!(
        std::fs::metadata(&library_file).unwrap().len(),
        1024,
        "S02E02's better file stays"
    );
    let skipped: Vec<String> = sqlx::query_scalar(
        "SELECT relative_path FROM download_files WHERE state = 'skipped' ORDER BY relative_path",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(skipped, ["Possible.Agents.S02E02.720p.HDTV.x264-GRP.mkv"]);
}

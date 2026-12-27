//! Completed download handling: imports, upgrades, scripts and rejections.

use axum::http::StatusCode;
use denkeeper_test_support::app::TestFolders;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::{
    app, automatic_setup, episode_has_file, episode_id, finished_torrent, hear_everything,
    import_folders, library_with_show, magnet_item, queued_notices, send, torznab_feed, write_file,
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
    use std::os::unix::fs::PermissionsExt;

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
    std::fs::write(
        &script,
        "#!/bin/sh\nplaced=\"$(dirname \"$2\")/scripted.mkv\"\n\
         mkdir -p \"$(dirname \"$2\")\" && cp \"$1\" \"$placed\"\n\
         echo \"[MediaFile] $placed\"\necho '[MoveStatus] RenameRequested'\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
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
    use std::os::unix::fs::PermissionsExt;

    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("import.sh");
    let seen = scripts.path().join("seen.txt");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$1\" in *S02E01*) echo refused; exit 3;; \
             *S02E02*) exit 0;; esac\n\
             env | grep ^Sonarr_ | sort > '{seen}'\n\
             placed=\"$(dirname \"$2\")/scripted.mkv\"\n\
             mkdir -p \"$(dirname \"$2\")\" && cp \"$1\" \"$placed\"\n\
             echo \"[MediaFile] $placed\"\necho '[MoveStatus] RenameRequested'\n",
            seen = seen.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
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

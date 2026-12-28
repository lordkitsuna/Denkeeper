//! Series versions: their files kept apart.

use axum::http::StatusCode;
use denkeeper_db::history::HistoryEventType;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::command;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::{
    automatic_setup, episode_has_file, finished_torrent, import_folders, magnet_item, send,
    torznab_feed, write_file,
};

/// D186 (20e): a series' extra versions keep their files apart: a scan
/// leaves a file named for a version out of the main version's, and
/// forgets a version's file gone from disk, its history linked; an
/// episode a version's file holds isn't deleted by a refresh.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn series_versions_keep_their_files_apart(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let version = denkeeper_db::library::add_series_version(&pool, show.series, "2160p", 1, true)
        .await
        .unwrap();
    assert!(
        matches!(
            denkeeper_db::library::add_series_version(&pool, show.series, "2160P", 1, true).await,
            Err(denkeeper_db::library::SaveSeriesVersionError::NameTaken)
        ),
        "version names are unique regardless of case"
    );
    assert!(
        matches!(
            denkeeper_db::library::add_series_version(&pool, show.series, " bad", 1, true).await,
            Err(denkeeper_db::library::SaveSeriesVersionError::BadName)
        ),
        "a version name with a leading space is refused"
    );
    let versioned = folders
        .series
        .join("Season 1/Possible Agents - S01E03 - 2160p.mkv");
    write_file(&versioned, 2048);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(
        (scanned.added, scanned.unmatched),
        (1, 0),
        "the version's, not the main's (20e4)"
    );

    let episode: i32 = sqlx::query_scalar(
        "SELECT id FROM episodes WHERE series_id = $1
         AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let kept = denkeeper_db::library::delete_episodes_without_files(&mut connection, &[episode])
        .await
        .unwrap();
    assert!(kept.is_empty(), "held by the version's file");
    drop(connection);
    let files = denkeeper_db::library::episode_version_files(&pool, show.series, None)
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].episode_ids, [episode]);
    assert!(
        !episode_has_file(&app, show.series, 1, 3).await,
        "the main version still misses it"
    );

    std::fs::remove_file(&versioned).unwrap();
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.removed, 1);
    assert!(
        denkeeper_db::library::episode_version_files(&pool, show.series, None)
            .await
            .unwrap()
            .is_empty(),
        "the scan forgets the version's deleted file"
    );
    let linked: Vec<(String, String)> = sqlx::query_as(
        "SELECT h.event_type::text, h.data ->> 'reason' FROM history h
         JOIN history_series_versions v ON v.history_id = h.id WHERE v.version_id = $1",
    )
    .bind(version)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        linked,
        [(
            "episodeFileDeleted".to_owned(),
            "MissingFromDisk".to_owned()
        )]
    );

    // 20e2: the version's own search and grab; its download and history
    // are the version's, left out of the main judge.
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-VER";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("ver", name, 9)]));
    let row = denkeeper_db::library::series_version(&pool, show.series, version)
        .await
        .unwrap()
        .unwrap();
    let decisions = denkeeper_server::search::release_search::interactive_search_for(
        &pool,
        denkeeper_server::search::release_search::SearchTarget::Episode(episode),
        Some(row.clone()),
    )
    .await
    .unwrap();
    let approved = decisions
        .iter()
        .find(|decision| decision.release.title == name)
        .unwrap();
    assert!(approved.approved(), "{:?}", approved.rejections);
    denkeeper_server::search::grab::grab(
        &pool,
        &denkeeper_server::search::grab::GrabRequest {
            decision: approved.clone(),
            series_id: show.series,
            episode_ids: vec![episode],
            declared: false,
            download_client_id: None,
            series_tags: Vec::new(),
            recent: false,
            source: denkeeper_server::search::grab::ReleaseSource::InteractiveSearch,
            version_id: Some(version),
        },
    )
    .await
    .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    let linked_downloads: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tracked_download_series_versions WHERE version_id = $1",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(linked_downloads, 1);
    let queue = denkeeper_db::downloads::queue_downloads(&pool)
        .await
        .unwrap();
    let main =
        denkeeper_server::search::series_judge::SeriesJudge::load(&pool, show.series, &queue)
            .await
            .unwrap()
            .unwrap();
    let extra = denkeeper_server::search::series_judge::SeriesJudge::load_for(
        &pool,
        show.series,
        &queue,
        Some(row),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!main.is_queued(episode), "not the main's download");
    assert!(extra.is_queued(episode), "the version's");
    // D192: the release is taken for the main judge, and grabbing it
    // again for the main version (the client answers with the download
    // it has) leaves the download the version's.
    assert!(
        main.queued_elsewhere(&approved.release),
        "the main judge sees the release as another version's download"
    );
    assert!(
        !extra.queued_elsewhere(&approved.release),
        "the version's judge sees the release as its own"
    );
    let again = denkeeper_server::search::grab::grab(
        &pool,
        &denkeeper_server::search::grab::GrabRequest {
            decision: approved.clone(),
            series_id: show.series,
            episode_ids: vec![episode],
            declared: false,
            download_client_id: None,
            series_tags: Vec::new(),
            recent: false,
            source: denkeeper_server::search::grab::ReleaseSource::InteractiveSearch,
            version_id: None,
        },
    )
    .await;
    // Refused before it is sent, and not as a client failure (which would
    // hold it as downloadClientUnavailable and send it again each pass).
    assert!(
        matches!(
            again,
            Err(denkeeper_server::search::grab::GrabError::Release(_))
        ),
        "{again:?}"
    );
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "not sent to the client again"
    );
    // The same release by its title alone (another torrent of it), and the
    // same torrent by its hash alone under another title: both are the
    // version's, refused for the main version as movies refuse them.
    let mut same_title = approved.clone();
    let other_magnet = format!("magnet:?xt=urn:btih:{:040x}&dn=x", 10);
    same_title.release.guid = "ver-again".to_owned();
    same_title.release.info_hash = None;
    same_title.release.download_url = Some(other_magnet.clone());
    same_title.release.magnet_url = Some(other_magnet);
    let mut same_hash = approved.clone();
    same_hash.release.guid = "ver-renamed".to_owned();
    same_hash.release.title = "Possible.Agents.S01E03.1080p.WEB-DL-OTHER".to_owned();
    for (decision, by) in [(same_title, "title"), (same_hash, "hash")] {
        assert!(main.queued_elsewhere(&decision.release), "by its {by}");
        assert!(!extra.queued_elsewhere(&decision.release), "by its {by}");
        let again = denkeeper_server::search::grab::grab(
            &pool,
            &denkeeper_server::search::grab::GrabRequest {
                decision,
                series_id: show.series,
                episode_ids: vec![episode],
                declared: false,
                download_client_id: None,
                series_tags: Vec::new(),
                recent: false,
                source: denkeeper_server::search::grab::ReleaseSource::InteractiveSearch,
                version_id: None,
            },
        )
        .await;
        assert!(
            matches!(
                again,
                Err(denkeeper_server::search::grab::GrabError::Release(_))
            ),
            "by its {by}: {again:?}"
        );
    }
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "neither sent to the client"
    );
    let still_linked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tracked_download_series_versions WHERE version_id = $1",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(still_linked, 1, "still the version's");
    assert!(
        denkeeper_db::history::latest_events(&pool, show.series)
            .await
            .unwrap()
            .iter()
            .all(|event| event.source_title != name),
        "nor the main's history"
    );
    assert_eq!(
        denkeeper_db::history::latest_events_for(&pool, show.series, Some(version))
            .await
            .unwrap()
            .iter()
            .filter(|event| event.event_type == HistoryEventType::Grabbed)
            .count(),
        1
    );
    let refused = denkeeper_db::library::series_version_downloads_in_queue(&pool, version)
        .await
        .unwrap();
    assert_eq!(refused, 1, "the version is refused deletion meanwhile");

    // 20e3: the finished download is imported into the version's file,
    // named as the main one with the version's ending.
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["renameEpisodes"] = json!(true);
    naming["standardEpisodeFormat"] = json!("{Series Title} - S{season:00}E{episode:00}");
    naming["seasonFolderFormat"] = json!("Season {season}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    write_file(&folders.downloads.join(format!("{name}.mkv")), 4096);
    transmission.with(|state| {
        state.torrents = vec![finished_torrent(
            &format!("{:040x}", 9),
            &format!("{name}.mkv"),
            &folders.downloads,
        )];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let imported = denkeeper_db::library::episode_version_files(&pool, show.series, Some(version))
        .await
        .unwrap();
    assert_eq!(imported.len(), 1, "the version's file");
    assert_eq!(
        imported[0].relative_path,
        "Season 1/Possible Agents - S01E03 - 2160p.mkv"
    );
    assert_eq!(imported[0].episode_ids, [episode]);
    assert!(
        versioned.exists(),
        "the import places the version's file: {:?}",
        versioned
    );
    assert!(
        !episode_has_file(&app, show.series, 1, 3).await,
        "the main version still misses it"
    );
    let imported_history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history h JOIN history_series_versions v ON v.history_id = h.id
         WHERE v.version_id = $1 AND h.event_type = 'downloadFolderImported'",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(imported_history, 1);
    assert_eq!(
        denkeeper_db::library::series_version_downloads_in_queue(&pool, version)
            .await
            .unwrap(),
        0,
        "imported"
    );
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!((scanned.added, scanned.removed), (0, 0), "settled");

    // 20e4: renaming the series renames the version's file with the
    // main's format and its ending, its history linked.
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .body;
    naming["standardEpisodeFormat"] = json!("{Series Title} {season:0}x{episode:00}");
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    // With permissions on, the renamed version file gets them as the
    // main's does (D93).
    let mut media = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    media["setPermissionsLinux"] = json!(true);
    media["chmodFolder"] = json!("750");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(media),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    denkeeper_server::import::rename::rename_series_files(&pool, show.series, None)
        .await
        .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(
            folders
                .series
                .join("Season 1/Possible Agents 1x03 - 2160p.mkv"),
        )
        .unwrap()
        .permissions()
        .mode();
        assert_eq!(
            mode & 0o777,
            0o640,
            "the renamed version file's permissions"
        );
    }
    let renamed = denkeeper_db::library::episode_version_files(&pool, show.series, Some(version))
        .await
        .unwrap();
    assert_eq!(
        renamed[0].relative_path,
        "Season 1/Possible Agents 1x03 - 2160p.mkv"
    );
    assert!(
        folders
            .series
            .join("Season 1/Possible Agents 1x03 - 2160p.mkv")
            .exists(),
        "the renamed version file is on disk"
    );
    let renamed_history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history h JOIN history_series_versions v ON v.history_id = h.id
         WHERE v.version_id = $1 AND h.event_type = 'episodeFileRenamed'",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(renamed_history, 1);
    // D192: renaming the version renames its file to the new ending.
    denkeeper_db::library::update_series_version(&pool, show.series, version, "UHD", 1, true)
        .await
        .unwrap();
    // Not beside a scan or an import of the same files: it waits for
    // the disk-access lock, as a movie version's rename does (D181).
    let disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    let renaming = tokio::spawn({
        let (pool, series) = (pool.clone(), show.series);
        async move {
            denkeeper_server::import::episode_version_files::rename_version_files(
                &pool, series, version, "2160p", "UHD",
            )
            .await
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(
        !renaming.is_finished()
            && folders
                .series
                .join("Season 1/Possible Agents 1x03 - 2160p.mkv")
                .exists(),
        "the version's rename waits while another holds the disk"
    );
    drop(disk);
    let moved = renaming.await.unwrap().unwrap();
    assert_eq!(moved, 1);
    let renamed = denkeeper_db::library::episode_version_files(&pool, show.series, Some(version))
        .await
        .unwrap();
    assert_eq!(
        renamed[0].relative_path,
        "Season 1/Possible Agents 1x03 - UHD.mkv"
    );
    assert!(
        folders
            .series
            .join("Season 1/Possible Agents 1x03 - UHD.mkv")
            .exists(),
        "renaming the version renames its file on disk"
    );
    assert!(
        !folders
            .series
            .join("Season 1/Possible Agents 1x03 - 2160p.mkv")
            .exists(),
        "the old name is gone after the rename"
    );

    // A failed grab of the version fails as the version's, with no
    // search for the main one.
    let grab = denkeeper_db::history::grabbed_history(&pool, &format!("{:040x}", 9))
        .await
        .unwrap();
    assert_eq!(grab.len(), 1, "the version's grab");
    let searches_before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name IN ('EpisodeSearch', 'SeasonSearch')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    denkeeper_server::downloads::failed::mark_failed(
        &pool,
        &denkeeper_server::downloads::failed::FailedDownload {
            grabbed: &grab,
            tracked: None,
            message: "Failed download detected".to_owned(),
            source: None,
            skip_redownload: false,
            remove_from_client: false,
        },
    )
    .await
    .unwrap();
    let searches_after: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name IN ('EpisodeSearch', 'SeasonSearch')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(searches_after, searches_before, "not the main's search");
    let failed_linked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history h JOIN history_series_versions v ON v.history_id = h.id
         WHERE v.version_id = $1 AND h.event_type = 'downloadFailed'",
    )
    .bind(version)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(failed_linked, 1);
    let redownload: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'SeriesVersionsSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        redownload["versionIds"],
        json!([version]),
        "the version's own search"
    );
    assert_eq!(redownload["episodeIds"], json!([episode]));

    // 20e5: the version's own search grabs for it.
    let episode_of = |number: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i32>(
                "SELECT id FROM episodes WHERE series_id = $1
                 AND display_season_number = 1 AND display_episode_number = $2",
            )
            .bind(show.series)
            .bind(number)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let first = episode_of(1).await;
    let adds = || transmission.calls("torrent-add").len();
    let before = adds();
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "v1",
            "Possible.Agents.S01E01.1080p.WEB-DL-VER",
            11,
        )]);
    });
    let message = denkeeper_server::search::series_version_search::series_versions_search(
        &pool,
        &command(
            "SeriesVersionsSearch",
            json!({"versionIds": [version], "episodeIds": [first]}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        message,
        "Completed search for 1 versions. 1 reports downloaded."
    );
    assert_eq!(adds(), before + 1);
    let version_grabs = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM history h JOIN history_series_versions v ON v.history_id = h.id
                 WHERE v.version_id = $1 AND h.event_type = 'grabbed'",
            )
            .bind(version)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(version_grabs().await, 2);

    // An episode search serves the main version and the version: the
    // best release goes to the main one, the next to the version.
    let second = episode_of(2).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("a2", "Possible.Agents.S01E02.1080p.WEB-DL-AAA", 12),
            magnet_item("b2", "Possible.Agents.S01E02.720p.HDTV-BBB", 13),
        ]);
    });
    let before = adds();
    denkeeper_server::search::search_commands::episode_search(
        &pool,
        &command("EpisodeSearch", json!({"episodeIds": [second]})),
    )
    .await
    .unwrap();
    assert_eq!(adds(), before + 2, "one each");
    assert_eq!(version_grabs().await, 3);

    // RSS: the feed's releases for the version too.
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("a4", "Possible.Agents.S01E04.1080p.WEB-DL-AAA", 14),
            magnet_item("b4", "Possible.Agents.S01E04.720p.HDTV-BBB", 15),
        ]);
    });
    let before = adds();
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(adds(), before + 2, "one each");
    assert_eq!(version_grabs().await, 4);
    // D192: refused while its grabs are in the queue, counted under the
    // delete's lock; once they're gone it goes.
    assert_eq!(
        denkeeper_db::library::delete_series_version(&pool, show.series, version)
            .await
            .unwrap(),
        denkeeper_db::library::SeriesVersionDeletion::DownloadsInQueue
    );
    sqlx::query(
        "UPDATE tracked_downloads SET gone_at = now()
         WHERE id IN (SELECT tracked_download_id FROM tracked_download_series_versions
                      WHERE version_id = $1)",
    )
    .bind(version)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        denkeeper_db::library::delete_series_version(&pool, show.series, version)
            .await
            .unwrap(),
        denkeeper_db::library::SeriesVersionDeletion::Deleted
    );
    let left: Vec<String> =
        sqlx::query_scalar("SELECT source_title FROM history WHERE series_id = $1 ORDER BY id")
            .bind(show.series)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        left,
        [
            "Possible.Agents.S01E02.1080p.WEB-DL-AAA",
            "Possible.Agents.S01E04.1080p.WEB-DL-AAA"
        ],
        "the main version's grabs stay; the version's history went with it"
    );
}

/// A version's delete re-checks the queue under its lock before any of
/// its files goes (D181's order): a download of the version in the queue
/// keeps the version with its files; once it is done, the version goes,
/// then its files.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_version_kept_for_its_download_keeps_its_files(pool: PgPool) {
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    let folders = import_folders(&pool, show.series).await;
    let version = denkeeper_db::library::add_series_version(&pool, show.series, "2160p", 1, true)
        .await
        .unwrap();
    let versioned = folders
        .series
        .join("Season 2/Possible Agents - S02E01 - 2160p.mkv");
    write_file(&versioned, 2048);
    let scanned = denkeeper_server::series_commands::rescan_series(&pool, show.series)
        .await
        .unwrap();
    assert_eq!(scanned.added, 1, "the version's file");

    let episode: i32 = sqlx::query_scalar(
        "SELECT id FROM episodes WHERE series_id = $1
         AND display_season_number = 1 AND display_episode_number = 3",
    )
    .bind(show.series)
    .fetch_one(&pool)
    .await
    .unwrap();
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-VER";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("ver", name, 9)]));
    let row = denkeeper_db::library::series_version(&pool, show.series, version)
        .await
        .unwrap()
        .unwrap();
    let decisions = denkeeper_server::search::release_search::interactive_search_for(
        &pool,
        denkeeper_server::search::release_search::SearchTarget::Episode(episode),
        Some(row),
    )
    .await
    .unwrap();
    let approved = decisions
        .iter()
        .find(|decision| decision.release.title == name)
        .unwrap();
    assert!(approved.approved(), "{:?}", approved.rejections);
    denkeeper_server::search::grab::grab(
        &pool,
        &denkeeper_server::search::grab::GrabRequest {
            decision: approved.clone(),
            series_id: show.series,
            episode_ids: vec![episode],
            declared: false,
            download_client_id: None,
            series_tags: Vec::new(),
            recent: false,
            source: denkeeper_server::search::grab::ReleaseSource::InteractiveSearch,
            version_id: Some(version),
        },
    )
    .await
    .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1);

    let kept = denkeeper_server::import::episode_version_files::delete_version(
        &pool,
        show.series,
        version,
    )
    .await
    .unwrap();
    assert_eq!(
        kept,
        denkeeper_db::library::SeriesVersionDeletion::DownloadsInQueue
    );
    assert!(versioned.is_file(), "the version keeps its file");
    assert_eq!(
        denkeeper_db::library::episode_version_files(&pool, show.series, Some(version))
            .await
            .unwrap()
            .len(),
        1,
        "and its record"
    );

    sqlx::query("UPDATE tracked_downloads SET state = 'imported'")
        .execute(&pool)
        .await
        .unwrap();
    let deleted = denkeeper_server::import::episode_version_files::delete_version(
        &pool,
        show.series,
        version,
    )
    .await
    .unwrap();
    assert_eq!(
        deleted,
        denkeeper_db::library::SeriesVersionDeletion::Deleted
    );
    assert!(!versioned.exists(), "its file went after the version");
    assert!(
        denkeeper_db::library::series_versions(&pool, Some(&[show.series]))
            .await
            .unwrap()
            .is_empty(),
        "the version is gone"
    );
}

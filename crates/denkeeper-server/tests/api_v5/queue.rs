//! The queue, the blocklist, failed and stalled downloads, and the activity
//! pages.

use axum::http::StatusCode;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::command;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app_with_folders, automatic_setup, episode_id, library_with_show, magnet_item, send, torrent,
    torznab_feed, transmission_client, ui_page,
};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_queue_shows_what_the_client_holds(pool: PgPool) {
    let server_folders = TestFolders::new();
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let fake = FakeTransmission::start().await;
    fake.with(|fake| {
        fake.torrents = vec![
            torrent(
                "aaa",
                "Possible.Agents.S01E03.720p.HDTV.x264-GRP",
                "tv-sonarr",
                0,
            ),
            torrent(
                "bbb",
                "Unknown.Show.S01E01.1080p.WEB-DL-GRP",
                "tv-sonarr",
                400,
            ),
            torrent("ccc", "Some.Movie.2020.1080p", "movies", 0),
        ];
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(fake.port, "")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let client = created.body["id"].as_i64().unwrap() as i32;

    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let queue = send(
        &app,
        "GET",
        "/api/v5/queue?includeSubresources=series",
        None,
    )
    .await;
    assert_eq!(queue.status, StatusCode::OK, "{}", queue.body);
    spec.check("get", "/api/v5/queue", queue.status, &queue.body);
    assert_eq!(
        queue.body["totalRecords"], 2,
        "the movie isn't ours: {}",
        queue.body
    );
    let records = queue.body["records"].as_array().unwrap();
    // By time left: the downloading item (10 minutes) before the finished one.
    assert_eq!(records[0]["downloadId"], "BBB");
    assert_eq!(records[0]["timeLeft"], "00:10:00");
    assert_eq!(records[0]["status"], "downloading");
    assert!(records[0].get("seriesId").is_none(), "{}", records[0]);
    let done = &records[1];
    assert_eq!(done["downloadId"], "AAA");
    assert_eq!(done["seriesId"], show.series);
    assert_eq!(done["series"]["id"], show.series, "series embedded");
    assert_eq!(done["episodeIds"].as_array().unwrap().len(), 1);
    assert_eq!(
        done["seasons"],
        json!([{"seasonNumber": 1, "episodeCount": 1, "episodesWithFilesCount": 0}])
    );
    assert_eq!(done["status"], "completed");
    // Finished, but its files aren't on this machine: the import is
    // blocked with the reason (D28).
    assert_eq!(done["trackedDownloadState"], "importBlocked");
    assert_eq!(done["trackedDownloadStatus"], "warning");
    assert!(
        done["statusMessages"][0]["messages"][0]
            .as_str()
            .unwrap()
            .starts_with("Import failed, path does not exist"),
        "{done}"
    );
    assert_eq!(done["quality"]["quality"]["name"], "HDTV-720p");
    assert_eq!(done["downloadClient"], "Transmission");
    assert_eq!(
        done["outputPath"],
        "/downloads/Possible.Agents.S01E03.720p.HDTV.x264-GRP"
    );

    let known_only = send(
        &app,
        "GET",
        "/api/v5/queue?includeUnknownSeriesItems=false",
        None,
    )
    .await;
    assert_eq!(known_only.body["totalRecords"], 1);
    let page_two = send(
        &app,
        "GET",
        "/api/v5/queue?page=2&pageSize=1&sortKey=title&sortDirection=descending",
        None,
    )
    .await;
    assert_eq!(
        page_two.body["records"][0]["downloadId"], "AAA",
        "{}",
        page_two.body
    );
    assert_eq!(page_two.body["sortKey"], "title");
    // The largest page size neither overflows nor loses records (D179).
    let all = send(
        &app,
        "GET",
        "/api/v5/queue?page=3&pageSize=2147483647&includeUnknownSeriesItems=true",
        None,
    )
    .await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.body);
    assert_eq!(all.body["page"], 1, "{}", all.body);
    assert_eq!(all.body["records"].as_array().map(Vec::len), Some(2));

    let status = send(&app, "GET", "/api/v5/queue/status", None).await;
    spec.check("get", "/api/v5/queue/status", status.status, &status.body);
    assert_eq!(status.body["totalCount"], 2);
    assert_eq!(status.body["count"], 1);
    assert_eq!(status.body["unknownCount"], 1);

    let details = send(
        &app,
        "GET",
        &format!(
            "/api/v5/queue/details?seriesId={}&includeSubresources=episodes",
            show.series
        ),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/queue/details",
        details.status,
        &details.body,
    );
    assert_eq!(details.body.as_array().unwrap().len(), 1);
    assert_eq!(details.body[0]["episodes"][0]["seasonNumber"], 1);

    // Removal needs both methods; blocklisting needs a grab to fail.
    let id = done["id"].as_i64().unwrap();
    let missing = send(&app, "DELETE", &format!("/api/v5/queue/{id}"), None).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    let blocklist = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=removeFromClient&blocklistMethod=blocklistOnly"),
        None,
    )
    .await;
    assert_eq!(blocklist.status, StatusCode::BAD_REQUEST);
    let removed = send(
        &app,
        "DELETE",
        &format!(
            "/api/v5/queue/{id}?removalMethod=removeFromClient&blocklistMethod=doNotBlocklist"
        ),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(
        fake.calls("torrent-remove"),
        vec![json!({"ids": ["aaa"], "delete-local-data": true})]
    );
    let unknown_id = records[0]["id"].as_i64().unwrap();
    let ignored = send(
        &app,
        "DELETE",
        "/api/v5/queue/bulk?removalMethod=ignore&blocklistMethod=doNotBlocklist",
        Some(json!({"ids": [unknown_id]})),
    )
    .await;
    assert_eq!(ignored.status, StatusCode::NO_CONTENT, "{}", ignored.body);
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
    let not_found = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=ignore&blocklistMethod=doNotBlocklist"),
        None,
    )
    .await;
    assert_eq!(not_found.status, StatusCode::NOT_FOUND);

    // The client still lists both: the removed one comes back (the fake
    // didn't drop it), the ignored one stays out.
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let ids: Vec<&str> = queue.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["downloadId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["AAA"], "{}", queue.body);

    // A client that can't be reached keeps its rows and records why.
    sqlx::query!(
        "UPDATE download_clients SET settings = jsonb_set(settings, '{port}', '1') WHERE id = $1",
        client
    )
    .execute(&pool)
    .await
    .unwrap();
    let message =
        denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
            .await
            .unwrap();
    assert_eq!(message.as_deref(), Some("Unable to reach: Transmission"));
    let error = sqlx::query_scalar!(
        "SELECT poll_error FROM download_clients WHERE id = $1",
        client
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        error.is_some_and(|error| error.contains("Unable to connect")),
        "poll error recorded"
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 1, "rows kept: {}", queue.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_ignored_queue_item_is_recorded_in_history(pool: PgPool) {
    let server_folders = TestFolders::new();
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let fake = FakeTransmission::start().await;
    fake.with(|fake| {
        fake.torrents = vec![torrent(
            "aaa",
            "Possible.Agents.S01E03.720p.HDTV.x264-GRP",
            "tv-sonarr",
            0,
        )];
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(fake.port, "")),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    assert_eq!(item["seriesId"], show.series, "{}", queue.body);
    let id = item["id"].as_i64().unwrap();

    let ignored = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=ignore&blocklistMethod=doNotBlocklist"),
        None,
    )
    .await;
    assert_eq!(ignored.status, StatusCode::NO_CONTENT, "{}", ignored.body);
    assert!(
        fake.calls("torrent-remove").is_empty(),
        "an ignored download stays in the client"
    );
    // Sonarr's `HistoryService.Handle(DownloadIgnoredEvent)`.
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=downloadIgnored",
            show.series
        ),
        None,
    )
    .await;
    let rows = history.body.as_array().unwrap();
    assert_eq!(rows.len(), 1, "one episode, one row: {}", history.body);
    assert_eq!(
        rows[0]["sourceTitle"], "Possible.Agents.S01E03.720p.HDTV.x264-GRP",
        "{}",
        rows[0]
    );
    assert_eq!(rows[0]["downloadId"], "AAA", "{}", rows[0]);
    assert_eq!(
        rows[0]["data"]["message"], "Manually ignored",
        "{}",
        rows[0]
    );
    assert_eq!(
        rows[0]["quality"]["quality"]["name"], "HDTV-720p",
        "{}",
        rows[0]
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
}

/// The commands waiting in the queue, by name and body.
async fn queued_commands(pool: &PgPool) -> Vec<(String, Value)> {
    sqlx::query_as("SELECT name, body FROM commands WHERE status = 'queued' ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn blocklisting_from_the_queue_fails_and_replaces_the_release(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 1),
            magnet_item("web", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 2),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    assert!(item["title"].as_str().unwrap().contains("WEB-DL"), "{item}");
    let id = item["id"].as_i64().unwrap();

    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=removeFromClient&blocklistMethod=blocklistAndSearch&message=Bad%20audio"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(
        transmission.calls("torrent-remove").len(),
        1,
        "removed once, by the queue"
    );

    let listed = send(&app, "GET", "/api/v5/blocklist", None).await;
    assert_eq!(listed.status, StatusCode::OK);
    spec.check("get", "/api/v5/blocklist", listed.status, &listed.body);
    assert_eq!(listed.body["totalRecords"], 1);
    let entry = &listed.body["records"][0];
    assert_eq!(
        entry["sourceTitle"],
        "Possible.Agents.S01E03.1080p.WEB-DL-GRP"
    );
    assert_eq!(entry["message"], "Bad audio");
    assert_eq!(entry["protocol"], "torrent");
    assert_eq!(entry["series"]["id"], show.series);

    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=downloadFailed",
            show.series
        ),
        None,
    )
    .await;
    assert_eq!(
        history.body.as_array().unwrap().len(),
        1,
        "{}",
        history.body
    );
    assert_eq!(history.body[0]["data"]["message"], "Bad audio");
    let episode = i32::try_from(episode_id(&app, show.series, 1, 3).await).unwrap();
    assert_eq!(
        queued_commands(&pool).await,
        [("EpisodeSearch".to_owned(), json!({"episodeIds": [episode]}))],
        "the replacement search"
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);

    // The blocklisted release is skipped; the HDTV one replaces it.
    let message = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("RSS Sync Completed. Reports found: 2, Reports grabbed: 1")
    );
    let added = transmission.calls("torrent-add");
    assert!(
        added.last().unwrap()["filename"]
            .as_str()
            .unwrap()
            .contains(&format!("{:040x}", 1)),
        "{added:?}"
    );

    // Deleting from the blocklist, one and many.
    let blocked = listed.body["records"][0]["id"].as_i64().unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/blocklist/{blocked}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    spec.check(
        "delete",
        "/api/v5/blocklist/{id}",
        deleted.status,
        &deleted.body,
    );
    let bulk = send(
        &app,
        "DELETE",
        "/api/v5/blocklist/bulk",
        Some(json!({"ids": [blocked, 99]})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::NO_CONTENT);
    spec.check("delete", "/api/v5/blocklist/bulk", bulk.status, &bulk.body);
    let listed = send(&app, "GET", "/api/v5/blocklist?protocols=torrent", None).await;
    assert_eq!(listed.body["totalRecords"], 0);
}

/// An imported download goes from the client only once the client holds
/// it whole: a manual import can finish a download mid-way, and a stopped,
/// partly downloaded torrent reads removable under Transmission's global
/// idle limit.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_imported_download_still_downloading_stays_in_the_client(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (_show, _app, transmission, fake) = automatic_setup(&pool).await;
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = format!("{:040x}", 6);
    let mut stopped = torrent(&hash, name, "tv-sonarr", 400);
    stopped["status"] = json!(0);
    transmission.with(|state| {
        state
            .config
            .insert("idle-seeding-limit-enabled".to_owned(), json!(true));
        state.torrents = vec![stopped];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    // As a manual import of all its episodes leaves it.
    sqlx::query("UPDATE tracked_downloads SET state = 'imported'")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let removable: bool = sqlx::query_scalar("SELECT can_be_removed FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(removable, "the client calls the stopped torrent removable");
    assert!(
        transmission.calls("torrent-remove").is_empty(),
        "a partly downloaded torrent isn't removed: {:?}",
        transmission.calls("torrent-remove")
    );

    // Finished, it goes.
    let mut finished = torrent(&hash, name, "tv-sonarr", 0);
    finished["status"] = json!(0);
    transmission.with(|state| state.torrents = vec![finished]);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    assert_eq!(
        transmission.calls("torrent-remove").len(),
        1,
        "the finished download is removed"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn failed_downloads_from_the_client_and_from_history(pool: PgPool) {
    let server_folders = TestFolders::new();
    let spec: &Spec = &SPEC;
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("two", "Possible.Agents.S01E02.1080p.WEB-DL-GRP", 3),
            magnet_item("three", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 4),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = |n: u128| format!("{n:040x}");
    transmission.with(|state| {
        state.torrents = vec![
            torrent(
                &hash(3),
                "Possible.Agents.S01E02.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
            torrent(
                &hash(4),
                "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();

    // The client failed E02's download: the next poll fails it here too.
    sqlx::query(
        "UPDATE tracked_downloads SET state = 'failedPending' WHERE upper(download_id) = upper($1)",
    )
    .bind(hash(3))
    .execute(&pool)
    .await
    .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar(
        "SELECT state FROM tracked_downloads WHERE upper(download_id) = upper($1)",
    )
    .bind(hash(3))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "failed");
    // Upstream removes a failed download only once the client allows it
    // (Transmission: seed goal reached), which this one hasn't.
    assert!(
        transmission.calls("torrent-remove").is_empty(),
        "a failed download stays in a client that has not reached its seed goal: {:?}",
        transmission.calls("torrent-remove")
    );
    let listed = send(&app, "GET", "/api/v5/blocklist", None).await;
    assert_eq!(
        listed.body["records"][0]["source"],
        "Denkeeper Failed Download Handling"
    );

    // E03 failed by hand from its grab in history: it leaves the queue but
    // stays in the client.
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=grabbed",
            show.series
        ),
        None,
    )
    .await;
    let grab = history
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["sourceTitle"] == "Possible.Agents.S01E03.1080p.WEB-DL-GRP")
        .unwrap();
    let failed = send(
        &app,
        "POST",
        &format!("/api/v5/history/failed/{}", grab["id"]),
        None,
    )
    .await;
    assert_eq!(failed.status, StatusCode::NO_CONTENT, "{}", failed.body);
    spec.check(
        "post",
        "/api/v5/history/failed/{id}",
        failed.status,
        &failed.body,
    );
    assert!(
        transmission.calls("torrent-remove").is_empty(),
        "left in the client"
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0, "{}", queue.body);
    let listed = send(
        &app,
        "GET",
        "/api/v5/blocklist?sortKey=sourceTitle&sortDirection=ascending",
        None,
    )
    .await;
    assert_eq!(listed.body["totalRecords"], 2);
    assert_eq!(
        listed.body["records"][1]["sourceTitle"],
        "Possible.Agents.S01E03.1080p.WEB-DL-GRP"
    );
    assert_eq!(queued_commands(&pool).await.len(), 2, "a search for each");
    assert_eq!(
        send(&app, "POST", "/api/v5/history/failed/9999", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_client_added_again_takes_its_downloads_grabs_from_history(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let version = denkeeper_db::library::add_series_version(&pool, show.series, "2160p", 1, true)
        .await
        .unwrap();
    let version_row = denkeeper_db::library::series_version(&pool, show.series, version)
        .await
        .unwrap()
        .unwrap();
    let first = episode_id(&app, show.series, 1, 1).await as i32;
    let second = episode_id(&app, show.series, 1, 2).await as i32;
    let third = episode_id(&app, show.series, 1, 3).await as i32;
    let pack = "Possible.Agents.S01E01.1080p.WEB-DL-GRP";
    let versioned = "Possible.Agents.S01E03.1080p.WEB-DL-VER";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("pack", pack, 21),
            magnet_item("ver", versioned, 22),
        ]);
    });
    // S01E01 and S01E02 declared by the user (D14), and S01E03 for the
    // version (D186).
    let grabs = [
        (first, vec![first, second], true, pack, None),
        (third, vec![third], false, versioned, Some(version_row)),
    ];
    for (episode, episode_ids, declared, title, version_row) in grabs {
        let version_id = version_row.as_ref().map(|row| row.id);
        let decisions = denkeeper_server::search::release_search::interactive_search_for(
            &pool,
            denkeeper_server::search::release_search::SearchTarget::Episode(episode),
            version_row,
        )
        .await
        .unwrap();
        let decision = decisions
            .iter()
            .find(|decision| decision.release.title == title)
            .unwrap();
        denkeeper_server::search::grab::grab(
            &pool,
            &denkeeper_server::search::grab::GrabRequest {
                decision: decision.clone(),
                series_id: show.series,
                episode_ids,
                declared,
                download_client_id: None,
                series_tags: Vec::new(),
                recent: false,
                source: denkeeper_server::search::grab::ReleaseSource::InteractiveSearch,
                version_id,
            },
        )
        .await
        .unwrap();
    }
    // The client names them so that no title matches the show.
    transmission.with(|state| {
        state.torrents = vec![
            torrent(&format!("{:040x}", 21), "Some.Name", "tv-sonarr", 500),
            torrent(&format!("{:040x}", 22), "Another.Name", "tv-sonarr", 500),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();

    // The client deleted and added again with the same settings: its rows
    // went with it.
    let clients = send(&app, "GET", "/api/v5/downloadclient", None).await;
    let client = clients.body[0]["id"].as_i64().unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/downloadclient/{client}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0, "the client's rows went with it");
    let added = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(transmission.port, "")),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();

    // Each download takes its grab again: the series, the declared
    // episodes, the grab's time and indexer, and the version.
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.status, StatusCode::OK, "{}", queue.body);
    let records = queue.body["records"].as_array().unwrap();
    let record = |n: u8| {
        records
            .iter()
            .find(|record| record["downloadId"] == format!("{n:040X}"))
            .unwrap_or_else(|| panic!("download {n} in the queue: {}", queue.body))
    };
    let declared = record(21);
    assert_eq!(declared["seriesId"], show.series, "{declared}");
    assert_eq!(
        declared["episodeIds"],
        json!([first, second]),
        "the declared episodes: {declared}"
    );
    assert!(
        declared.get("added").is_some(),
        "the grab's time, so it counts as grabbed: {declared}"
    );
    assert_eq!(declared["indexer"], "Jackett tracker", "{declared}");
    assert_eq!(declared["trackedDownloadStatus"], "ok", "{declared}");
    let for_version = record(22);
    assert_eq!(for_version["seriesId"], show.series, "{for_version}");
    assert_eq!(for_version["episodeIds"], json!([third]), "{for_version}");
    assert_eq!(
        denkeeper_db::library::series_version_downloads_in_queue(&pool, version)
            .await
            .unwrap(),
        1,
        "the version's download is the version's again"
    );
    let linked: Vec<String> = sqlx::query_scalar(
        "SELECT d.download_id FROM tracked_downloads d
         JOIN tracked_download_series_versions v ON v.tracked_download_id = d.id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(linked, [format!("{:040x}", 22)], "the version's only");
}

/// A download that lost its row comes back as its history left it
/// (upstream's `GetStateFromHistory`): imported, it isn't imported again.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_client_added_again_leaves_an_imported_download_imported(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 7)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    transmission.with(|state| {
        state.torrents = vec![torrent(&format!("{:040x}", 7), name, "tv-sonarr", 0)];
    });
    // Imported from the download: its history says so.
    let imported = sqlx::query(
        "INSERT INTO history (series_id, episode_id, event_type, quality_id, source_title,
                              download_id)
         SELECT series_id, episode_id, 'downloadFolderImported'::history_event_type,
                quality_id, source_title, download_id
         FROM history WHERE event_type = 'grabbed'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(imported.rows_affected(), 1, "one episode imported");

    // The client deleted and added again: its rows went with it.
    let clients = send(&app, "GET", "/api/v5/downloadclient", None).await;
    let client = clients.body[0]["id"].as_i64().unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/downloadclient/{client}"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let added = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(transmission.port, "")),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();

    let states: Vec<String> = sqlx::query_scalar("SELECT state FROM tracked_downloads")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(states, ["imported"], "back as its history left it");
    let imports: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history WHERE event_type = 'downloadFolderImported'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(imports, 1, "not imported again");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn stalled_downloads_are_failed_once_the_setting_allows(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("two", "Possible.Agents.S01E02.1080p.WEB-DL-GRP", 3),
            magnet_item("three", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 4),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = |n: u128| format!("{n:040x}");
    let mut paused = torrent(
        &hash(4),
        "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
        "tv-sonarr",
        500,
    );
    // Transmission's queued status (a stopped torrent with data left is
    // still downloading, as upstream reads it).
    paused["status"] = json!(3);
    transmission.with(|state| {
        state.torrents = vec![
            torrent(
                &hash(3),
                "Possible.Agents.S01E02.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
            paused,
        ];
    });
    let poll = || {
        denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
    };
    poll().await.unwrap();
    let state_of = |n: u128| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT state FROM tracked_downloads WHERE upper(download_id) = upper($1)",
            )
            .bind(hash(n))
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    // Neither has moved for two hours.
    let stand_still = || {
        sqlx::query("UPDATE tracked_downloads SET progress_at = now() - interval '2 hours'")
            .execute(&pool)
    };
    stand_still().await.unwrap();

    // Off by default: nothing is failed.
    assert_eq!(
        denkeeper_db::downloads::stalled_download_minutes(&pool)
            .await
            .unwrap(),
        0
    );
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "downloading");

    // A poll with the same values leaves the time alone; a change moves it.
    let moved: bool = sqlx::query_scalar(
        "SELECT progress_at < now() - interval '1 hour' FROM tracked_downloads
         WHERE upper(download_id) = upper($1)",
    )
    .bind(hash(3))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(moved, "unchanged values keep the clock running");

    denkeeper_db::downloads::save_stalled_download_minutes(&pool, 60)
        .await
        .unwrap();
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "failed", "stalled for two hours");
    assert_eq!(state_of(4).await, "downloading", "queued ones don't count");
    let listed = send(&app, "GET", "/api/v5/blocklist", None).await;
    assert_eq!(listed.body["totalRecords"], 1, "{}", listed.body);
    assert_eq!(
        listed.body["records"][0]["message"],
        "Download stalled: no progress for 60 minutes"
    );
    assert_eq!(queued_commands(&pool).await.len(), 1, "searched for again");

    // A download that moves again starts over.
    transmission.with(|state| {
        state.torrents[1]["status"] = json!(4);
    });
    poll().await.unwrap();
    assert_eq!(state_of(4).await, "downloading", "it just started");
}

/// D192: only time a client was watched counts. A poll error, a long
/// pause between polls (a restart, a paused queue) and a disabled
/// client restart the clock or leave the downloads alone; a torrent
/// Transmission holds (stopped, as `addPaused` leaves a grab) never
/// stalls, and still shows as downloading, as upstream shows it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn only_watched_time_stalls_a_download(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("two", "Possible.Agents.S01E02.1080p.WEB-DL-GRP", 3),
            magnet_item("three", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 4),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = |n: u128| format!("{n:040x}");
    let mut stopped = torrent(
        &hash(4),
        "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
        "tv-sonarr",
        500,
    );
    stopped["status"] = json!(0);
    stopped["eta"] = json!(-1);
    transmission.with(|state| {
        state.torrents = vec![
            torrent(
                &hash(3),
                "Possible.Agents.S01E02.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
            stopped,
        ];
    });
    denkeeper_db::downloads::save_stalled_download_minutes(&pool, 60)
        .await
        .unwrap();
    let poll = || {
        denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
    };
    poll().await.unwrap();
    let state_of = |n: u128| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT state FROM tracked_downloads WHERE upper(download_id) = upper($1)",
            )
            .bind(hash(n))
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let stand_still = || {
        sqlx::query("UPDATE tracked_downloads SET progress_at = now() - interval '2 hours'")
            .execute(&pool)
    };
    let set_client = |statement: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
    };

    // The first good poll after an error starts the clock over.
    stand_still().await.unwrap();
    set_client("UPDATE download_clients SET poll_error = 'Unable to connect'").await;
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "downloading", "after a poll error");
    let restarted: bool = sqlx::query_scalar(
        "SELECT progress_at > now() - interval '1 minute' FROM tracked_downloads
         WHERE upper(download_id) = upper($1)",
    )
    .bind(hash(3))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(restarted, "the clock started over");

    // So does the first poll after hours without one.
    stand_still().await.unwrap();
    set_client("UPDATE download_clients SET polled_at = now() - interval '3 hours'").await;
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "downloading", "after a long pause");

    // A disabled client isn't read, so its downloads aren't judged.
    stand_still().await.unwrap();
    set_client("UPDATE download_clients SET enable = false").await;
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "downloading", "a disabled client");

    // Watched for two hours without moving: failed; the stopped one stays.
    set_client("UPDATE download_clients SET enable = true").await;
    poll().await.unwrap();
    assert_eq!(state_of(3).await, "failed", "stalled while watched");
    assert_eq!(state_of(4).await, "downloading", "held by the client");
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let held = queue.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["title"] == "Possible.Agents.S01E03.1080p.WEB-DL-GRP")
        .cloned()
        .expect("the held download is queued");
    assert_eq!(held["status"], "downloading", "as upstream shows it");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_deleted_series_downloads_leave_the_client(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("two", "Possible.Agents.S01E02.1080p.WEB-DL-GRP", 3),
            magnet_item("three", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 4),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = |n: u128| format!("{n:040x}");
    transmission.with(|state| {
        state.torrents = vec![
            // Still downloading, and finished but blocked from importing.
            torrent(
                &hash(3),
                "Possible.Agents.S01E02.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
            torrent(
                &hash(4),
                "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
                "tv-sonarr",
                0,
            ),
            // Not Denkeeper's: left alone.
            torrent(&hash(9), "Someone.Elses.Download", "tv-sonarr", 500),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let queued = queued_commands(&pool).await;
    let (_, body) = queued
        .iter()
        .find(|(name, _)| name == "RemoveDeletedDownloads")
        .expect("queued with the delete");
    // Each download with its client, and the series' files (D192).
    assert!(
        body["downloads"].as_array().is_some_and(|listed| {
            listed.len() == 2 && listed.iter().all(|entry| entry["clientId"].is_i64())
        }) && body["files"].is_array(),
        "{body}"
    );
    let message = denkeeper_server::downloads::cleanup::remove_deleted_downloads(
        &pool,
        &command("RemoveDeletedDownloads", body.clone()),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("Removed 2 download(s)"));
    let removed: Vec<Value> = transmission
        .calls("torrent-remove")
        .iter()
        .map(|call| call["ids"][0].clone())
        .collect();
    assert_eq!(removed.len(), 2, "{removed:?}");
    for call in transmission.calls("torrent-remove") {
        assert_eq!(call["delete-local-data"], true, "with their data");
    }
    let stranger = hash(9).to_uppercase();
    assert!(
        !removed.iter().any(|id| id
            .as_str()
            .is_some_and(|id| id.eq_ignore_ascii_case(&stranger))),
        "{removed:?}"
    );

    // Off: a delete queues nothing.
    denkeeper_db::downloads::save_remove_deleted_downloads(&pool, false)
        .await
        .unwrap();
    sqlx::query("DELETE FROM commands")
        .execute(&pool)
        .await
        .unwrap();
    let other = library_with_show(&pool).await;
    // The stranger, as if it were the other series'.
    sqlx::query("UPDATE tracked_downloads SET series_id = $1 WHERE upper(download_id) = $2")
        .bind(other.series)
        .bind(&stranger)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        denkeeper_db::downloads::item_download_ids(&pool, "series", other.series)
            .await
            .unwrap()
            .len(),
        1
    );
    send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", other.series),
        None,
    )
    .await;
    assert!(
        queued_commands(&pool)
            .await
            .iter()
            .all(|(name, _)| name != "RemoveDeletedDownloads"),
        "with the setting off a delete queues no download removal: {:?}",
        queued_commands(&pool).await
    );
}

/// D188: a download in the client's category that Denkeeper never grabbed,
/// but whose title the poll matched to the series, stays in the client
/// when the series is deleted; the series' own grab goes.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_deleted_series_keeps_downloads_it_never_grabbed(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "two",
            "Possible.Agents.S01E02.1080p.WEB-DL-GRP",
            3,
        )]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = |n: u128| format!("{n:040x}");
    transmission.with(|state| {
        state.torrents = vec![
            torrent(
                &hash(3),
                "Possible.Agents.S01E02.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
            // Someone else's, in the same category, named for the series.
            torrent(
                &hash(7),
                "Possible.Agents.S02E01.1080p.WEB-DL-GRP",
                "tv-sonarr",
                500,
            ),
        ];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let stranger = hash(7).to_uppercase();
    let (matched, grabbed): (Option<i32>, bool) = sqlx::query_as(
        "SELECT series_id, added IS NOT NULL FROM tracked_downloads WHERE upper(download_id) = $1",
    )
    .bind(&stranger)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (matched, grabbed),
        (Some(show.series), false),
        "the poll matched the stranger to the series by its title"
    );

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let queued = queued_commands(&pool).await;
    let (_, body) = queued
        .iter()
        .find(|(name, _)| name == "RemoveDeletedDownloads")
        .expect("queued with the delete");
    let listed: Vec<String> = body["downloads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["downloadId"].as_str().unwrap().to_uppercase())
        .collect();
    assert_eq!(listed, [hash(3).to_uppercase()], "only the grab: {body}");
    let message = denkeeper_server::downloads::cleanup::remove_deleted_downloads(
        &pool,
        &command("RemoveDeletedDownloads", body.clone()),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("Removed 1 download(s)"));
    let removed: Vec<String> = transmission
        .calls("torrent-remove")
        .iter()
        .map(|call| call["ids"][0].as_str().unwrap_or_default().to_uppercase())
        .collect();
    assert_eq!(removed, [hash(3).to_uppercase()], "the stranger stays");

    // A command naming the stranger (queued before this fix) removes
    // nothing of it either.
    let forged = json!({
        "downloads": [{"clientId": body["downloads"][0]["clientId"], "downloadId": stranger}],
        "files": [],
    });
    let message = denkeeper_server::downloads::cleanup::remove_deleted_downloads(
        &pool,
        &command("RemoveDeletedDownloads", forged),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("Removed 0 download(s)"));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_activity_pages_show_and_act_on_downloads(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    denkeeper_db::host_settings::api_key(&pool).await.unwrap();
    denkeeper_db::auth::set_auth_settings(
        &pool,
        &denkeeper_db::auth::AuthSettings {
            method: "external".to_owned(),
            required: "enabled".to_owned(),
        },
    )
    .await
    .unwrap();
    let (status, page) = ui_page(&app, "GET", "/activity/queue", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("Queue is empty"), "{page}");

    let name = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", name, 5)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    transmission.with(|state| {
        state.torrents = vec![torrent(&format!("{:040x}", 5), name, "tv-sonarr", 400)];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();

    let (_, page) = ui_page(&app, "GET", "/activity/queue", None).await;
    for text in [
        name,
        r#"href="/series/possible-agents""#,
        "1x03",
        "WEBDL-1080p",
        "Downloading",
        "60%",
        r#"data-live="queue""#,
    ] {
        assert!(page.contains(text), "{text}: {page}");
    }
    let (_, page) = ui_page(&app, "GET", "/activity/history", None).await;
    assert!(page.contains("Grabbed") && page.contains(name), "{page}");

    // Remove and blocklist from the queue's menu.
    let id: i32 = sqlx::query_scalar("SELECT id FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, _) = ui_page(
        &app,
        "POST",
        &format!("/activity/queue/{id}/remove"),
        Some("removalMethod=removeFromClient&blocklistMethod=blocklistOnly"),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (status, _) = ui_page(
        &app,
        "POST",
        &format!("/activity/queue/{id}/remove"),
        Some("removalMethod=removeFromClient&blocklistMethod=sometimes"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "only upstream's choices");
    assert_eq!(
        transmission.calls("torrent-remove").len(),
        1,
        "removed from the client"
    );
    let (_, page) = ui_page(&app, "GET", "/activity/queue", None).await;
    assert!(page.contains("Queue is empty"), "{page}");
    let (_, page) = ui_page(&app, "GET", "/activity/blocklist", None).await;
    assert!(page.contains(name) && page.contains("/clear"), "{page}");
    let blocked: i32 = sqlx::query_scalar("SELECT id FROM blocklist")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, _) = ui_page(
        &app,
        "POST",
        &format!("/activity/blocklist/{blocked}/remove"),
        Some(""),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let (_, page) = ui_page(&app, "GET", "/activity/blocklist", None).await;
    assert!(page.contains("Blocklist is empty"), "{page}");
}

/// D4: a blocklisting removal that leaves the download in the client
/// (`ignore` here) still removes it as the failed download handling does
/// (Sonarr's `DownloadFailedEvent` handler: when the client removes
/// failed downloads and the item can be removed).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn blocklisting_without_removing_still_removes_a_failed_download(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", title, 5)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = format!("{:040x}", 5);
    transmission.with(|state| state.torrents = vec![torrent(&hash, title, "tv-sonarr", 0)]);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    // Held by the import as it was left (no files), and removable.
    sqlx::query("UPDATE tracked_downloads SET state = 'importBlocked', can_be_removed = true")
        .execute(&pool)
        .await
        .unwrap();
    let removals_before = transmission.calls("torrent-remove").len();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let id = queue.body["records"][0]["id"].as_i64().unwrap();
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=ignore&blocklistMethod=blocklistOnly"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(
        transmission.calls("torrent-remove").len(),
        removals_before + 1,
        "the failed download leaves the client"
    );
    let listed = send(&app, "GET", "/api/v5/blocklist", None).await;
    assert_eq!(listed.body["totalRecords"], 1, "{}", listed.body);
}

/// D9: a `failedPending` download whose grab history is gone can't be
/// failed; it says so in the queue (upstream's words) instead of
/// waiting silently.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failed_download_without_its_grab_says_so(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| state.feed = torznab_feed(&[magnet_item("web", title, 6)]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let hash = format!("{:040x}", 6);
    transmission.with(|state| state.torrents = vec![torrent(&hash, title, "tv-sonarr", 500)]);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    // The history cleared since the grab, then the client failed it.
    sqlx::query("DELETE FROM history")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tracked_downloads SET state = 'failedPending'")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    assert_eq!(item["trackedDownloadStatus"], "warning", "{item}");
    assert_eq!(
        item["statusMessages"][0]["messages"][0],
        "Unable to mark download as failed, no grabbed history available",
        "{item}"
    );
    // Said once: another poll keeps the one message.
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    assert_eq!(item["trackedDownloadState"], "failedPending", "{item}");
    assert_eq!(
        item["statusMessages"].as_array().map(Vec::len),
        Some(1),
        "{item}"
    );
}

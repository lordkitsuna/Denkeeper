//! Manual import.

use axum::http::StatusCode;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::command;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app, app_with_folders, hear_everything, library_with_show, queued_notices, send, torrent,
    transmission_client, write_file,
};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_lists_and_reprocesses_files(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    // S01E03: the orderings agree on it.
    let release = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    std::fs::create_dir_all(format!("{root}/{release}")).unwrap();
    std::fs::write(format!("{root}/{release}/{release}.mkv"), b"video").unwrap();
    std::fs::write(
        format!("{root}/Unknown.Show.S01E01.720p.HDTV.x264-X.mkv"),
        b"video",
    )
    .unwrap();
    std::fs::write(format!("{root}/notes.txt"), b"not a video").unwrap();

    let listed = send(
        &app,
        "GET",
        &format!("/api/v5/manualimport?folder={root}"),
        None,
    )
    .await;
    spec.check("get", "/api/v5/manualimport", listed.status, &listed.body);
    let items = listed.body.as_array().unwrap();
    assert_eq!(items.len(), 2, "{}", listed.body);
    let known = items
        .iter()
        .find(|item| item["relativePath"] == format!("{release}/{release}.mkv"))
        .unwrap();
    assert_eq!(known["series"]["id"], show.series);
    assert_eq!(known["folderName"], release);
    assert_eq!(known["name"], release);
    assert_eq!(known["seasonNumber"], 1, "{known}");
    assert_eq!(known["episodes"][0]["episodeNumber"], 3);
    assert_eq!(known["quality"]["quality"]["name"], "HDTV-720p");
    assert_eq!(known["releaseGroup"], "GRP");
    assert_eq!(known["rejections"], json!([]), "{known}");
    assert!(
        known["qualityWeight"].as_i64().unwrap() > 0,
        "a known release gets a quality weight: {known}"
    );
    let unknown = items
        .iter()
        .find(|item| item["relativePath"] == "Unknown.Show.S01E01.720p.HDTV.x264-X.mkv")
        .unwrap();
    assert!(
        unknown.get("series").is_none() || unknown["series"].is_null(),
        "an unknown show matches no series: {unknown}"
    );
    assert_eq!(
        unknown["rejections"],
        json!([{"reason": "unknownSeries", "message": "Unknown Series", "type": "permanent"}])
    );
    assert_eq!(unknown["quality"]["quality"]["name"], "HDTV-720p");

    // A series' own listing: its file.
    let series_files = send(
        &app,
        "GET",
        &format!("/api/v5/manualimport?seriesId={}", show.series),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/manualimport",
        series_files.status,
        &series_files.body,
    );
    assert_eq!(series_files.body[0]["episodeFileId"], show.file);
    assert_eq!(series_files.body[0]["episodes"][0]["id"], show.first);
    assert_eq!(
        series_files.body[0]["path"],
        "/tv/Possible Agents/Season 1/s01e01.mkv"
    );

    // Reprocessing: the unknown file, now for the series and S01E01.
    let unknown_path = format!("{root}/Unknown.Show.S01E01.720p.HDTV.x264-X.mkv");
    let chosen = send(
        &app,
        "POST",
        "/api/v5/manualimport",
        Some(json!([{
            "path": unknown_path,
            "seriesId": show.series,
            "episodeIds": [show.first],
            "quality": {"quality": {"id": 0}, "revision": {"version": 1, "real": 0}},
            "languages": [{"id": 0}],
        }])),
    )
    .await;
    spec.check("post", "/api/v5/manualimport", chosen.status, &chosen.body);
    let item = &chosen.body[0];
    assert_eq!(item["series"]["id"], show.series);
    assert_eq!(item["episodes"][0]["id"], show.first);
    assert_eq!(
        item["quality"]["quality"]["name"], "HDTV-720p",
        "parsed when unknown"
    );
    assert_eq!(item["releaseGroup"], "X");
    // Only a season: rejected until episodes are picked.
    let season_only = send(
        &app,
        "POST",
        "/api/v5/manualimport",
        Some(json!([{"path": unknown_path, "seriesId": show.series, "seasonNumber": 1}])),
    )
    .await;
    assert_eq!(season_only.body[0]["seasonNumber"], 1);
    assert_eq!(season_only.body[0]["rejections"][0]["reason"], "noEpisodes");
    let none = send(&app, "POST", "/api/v5/manualimport", Some(json!([]))).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let gone = send(
        &app,
        "POST",
        "/api/v5/manualimport",
        Some(json!([{"path": unknown_path, "seriesId": 9999}])),
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_lists_a_downloads_files(pool: PgPool) {
    let server_folders = TestFolders::new();
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let release = "Possible.Agents.S01E02.720p.HDTV.x264-GRP";
    // A file whose numbering the orderings disagree on: the import blocks.
    std::fs::create_dir_all(format!("{root}/{release}")).unwrap();
    std::fs::write(format!("{root}/{release}/episode.two.mkv"), b"video").unwrap();
    let fake = FakeTransmission::start().await;
    fake.with(|fake| {
        let mut item = torrent("aaa", release, "tv-sonarr", 0);
        item["downloadDir"] = json!(root);
        fake.torrents = vec![item];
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

    let listed = send(
        &app,
        "GET",
        "/api/v5/manualimport?downloadIds=AAA&downloadIds=AAA&downloadIds=NOPE",
        None,
    )
    .await;
    spec.check("get", "/api/v5/manualimport", listed.status, &listed.body);
    let items = listed.body.as_array().unwrap();
    assert_eq!(items.len(), 1, "{}", listed.body);
    let item = &items[0];
    assert_eq!(item["downloadId"], "AAA");
    assert_eq!(item["relativePath"], "episode.two.mkv");
    assert_eq!(item["folderName"], release);
    assert_eq!(item["series"]["id"], show.series, "from the folder's name");
    assert_eq!(
        item["quality"]["quality"]["name"], "HDTV-720p",
        "from the download"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_places_what_was_picked(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_manual_import;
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
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    let episode_id = |season: i64, number: i64| {
        episodes
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|episode| episode["seasonNumber"] == season && episode["episodeNumber"] == number)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    std::fs::create_dir_all(format!("{root}/downloads")).unwrap();
    let copied = format!("{root}/downloads/oddly.named.file.mkv");
    let moved = format!("{root}/downloads/another.one.mkv");
    std::fs::write(&copied, b"video two").unwrap();
    std::fs::write(&moved, b"video three").unwrap();

    // Copy: the chosen episode, quality and group; the source stays.
    let message = run_manual_import(
        &pool,
        &server_folders,
        &command(
            "ManualImport",
            json!({"importMode": "copy", "files": [{
                "path": copied,
                "seriesId": show.series,
                "episodeIds": [episode_id(2, 1)],
                "quality": {"quality": {"id": 6}, "revision": {"version": 1, "real": 0}},
                "languages": [{"id": 1}],
                "releaseGroup": "PICKED",
            }]}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(message, "Manually imported 1 files");
    assert!(
        std::path::Path::new(&copied).exists(),
        "a copy keeps the source"
    );
    // Auto with no download: a move.
    run_manual_import(
        &pool, &server_folders,
        &command(
            "ManualImport",
            json!({"files": [{"path": moved, "seriesId": show.series, "episodeIds": [episode_id(2, 2)]}]}),
        ),
    )
    .await
    .unwrap();
    assert!(!std::path::Path::new(&moved).exists(), "moved");

    let files = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    let files = files.body.as_array().unwrap();
    assert_eq!(files.len(), 3, "{files:?}");
    let picked = files
        .iter()
        .find(|file| file["releaseGroup"] == "PICKED")
        .unwrap();
    assert_eq!(picked["quality"]["quality"]["id"], 6);
    assert_eq!(picked["languages"][0]["id"], 1);
    assert!(
        picked["relativePath"]
            .as_str()
            .unwrap()
            .starts_with("Season 2/"),
        "{picked}"
    );
    let on_disk = format!(
        "{library_folder}/{}",
        picked["relativePath"].as_str().unwrap()
    );
    assert_eq!(std::fs::read(&on_disk).unwrap(), b"video two");
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/episode?episodeId={}&eventType=downloadFolderImported",
            episode_id(2, 1)
        ),
        None,
    )
    .await;
    assert_eq!(history.body[0]["sourceTitle"], "oddly.named.file");
    assert!(history.body[0]["downloadId"].is_null(), "{}", history.body);

    // Nothing chosen, or a file that isn't there: the command fails.
    let failed = run_manual_import(
        &pool, &server_folders,
        &command(
            "ManualImport",
            json!({"files": [
                {"path": format!("{root}/gone.mkv"), "seriesId": show.series, "episodeIds": [episode_id(1, 3)]},
                {"path": copied, "seriesId": show.series, "episodeIds": []},
            ]}),
        ),
    )
    .await
    .unwrap_err();
    assert!(failed.message.contains("File not found"), "{failed:?}");
    assert!(failed.message.contains("No episodes chosen"), "{failed:?}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_stores_the_chosen_release_type(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_manual_import;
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
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    let episode_id = |season: i64, number: i64| {
        episodes
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|episode| episode["seasonNumber"] == season && episode["episodeNumber"] == number)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    std::fs::create_dir_all(format!("{root}/downloads")).unwrap();
    let chosen = format!("{root}/downloads/Possible.Agents.S02E01.720p.HDTV.x264-GRP.mkv");
    let parsed = format!("{root}/downloads/Possible.Agents.S02E02.720p.HDTV.x264-GRP.mkv");
    std::fs::write(&chosen, b"video one").unwrap();
    std::fs::write(&parsed, b"another video").unwrap();

    // Upstream's `ManualImportFile.ReleaseType`: the chosen one is stored;
    // `unknown` keeps the parsed one.
    run_manual_import(
        &pool,
        &server_folders,
        &command(
            "ManualImport",
            json!({"files": [
                {
                    "path": chosen,
                    "seriesId": show.series,
                    "episodeIds": [episode_id(2, 1)],
                    "releaseType": "seasonPack",
                },
                {
                    "path": parsed,
                    "seriesId": show.series,
                    "episodeIds": [episode_id(2, 2)],
                    "releaseType": "unknown",
                },
            ]}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    let files = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    let release_type_of = |size: usize| {
        files
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["size"] == size)
            .unwrap_or_else(|| panic!("no file of {size} bytes: {}", files.body))["releaseType"]
            .clone()
    };
    assert_eq!(
        release_type_of(b"video one".len()),
        "seasonPack",
        "the chosen release type is stored"
    );
    assert_eq!(
        release_type_of(b"another video".len()),
        "singleEpisode",
        "unknown keeps the parsed release type"
    );
    let history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/episode?episodeId={}&eventType=downloadFolderImported",
            episode_id(2, 1)
        ),
        None,
    )
    .await;
    assert_eq!(
        history.body[0]["data"]["releaseType"], "seasonPack",
        "{}",
        history.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_records_a_file_in_the_series_folder_in_place(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_manual_import;
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let _receiver = hear_everything(&app).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let library_folder = format!("{root}/tv/Possible Agents");
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    let second_season_first = episodes
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|episode| episode["seasonNumber"] == 2 && episode["episodeNumber"] == 1)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    // The recorded S01E01 file, and one in the folder nothing records.
    let recorded = format!("{library_folder}/Season 1/s01e01.mkv");
    let unrecorded = format!("{library_folder}/Season 2/mine.mkv");
    write_file(std::path::Path::new(&recorded), 32);
    write_file(std::path::Path::new(&unrecorded), 64);

    // Upstream's `newDownload = !existingFile`: recorded where they are.
    run_manual_import(
        &pool,
        &server_folders,
        &command(
            "ManualImport",
            json!({"files": [
                {
                    "path": recorded,
                    "seriesId": show.series,
                    "episodeIds": [show.first],
                    "quality": {"quality": {"id": 6}, "revision": {"version": 1, "real": 0}},
                },
                {
                    "path": unrecorded,
                    "seriesId": show.series,
                    "episodeIds": [second_season_first],
                },
            ]}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    let files = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    let mut paths: Vec<&str> = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["relativePath"].as_str().unwrap())
        .collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        ["Season 1/s01e01.mkv", "Season 2/mine.mkv"],
        "recorded at their paths, not renamed: {}",
        files.body
    );
    let first = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["relativePath"] == "Season 1/s01e01.mkv")
        .unwrap();
    assert_ne!(first["id"], show.file, "the old row is replaced: {first}");
    assert_eq!(
        first["quality"]["quality"]["id"], 6,
        "the chosen quality: {first}"
    );
    assert!(
        std::path::Path::new(&recorded).exists() && std::path::Path::new(&unrecorded).exists(),
        "the files stay where they are"
    );
    // No import history (upstream's `HistoryService` skips what isn't a
    // new download) and none for the `ManualOverride` delete.
    for episode in [i64::from(show.first), second_season_first] {
        let history = send(
            &app,
            "GET",
            &format!("/api/v5/history/episode?episodeId={episode}"),
            None,
        )
        .await;
        let events: Vec<&Value> = history
            .body
            .as_array()
            .unwrap()
            .iter()
            .map(|event| &event["eventType"])
            .collect();
        assert!(
            events
                .iter()
                .all(|event| *event != "downloadFolderImported" && *event != "episodeFileDeleted"),
            "episode {episode}: {}",
            history.body
        );
    }
    // No Download notice; the replaced row's delete, as `ManualOverride`.
    let notices = queued_notices(&pool).await;
    assert!(
        notices.iter().all(|(event, _)| event != "Download"),
        "{notices:?}"
    );
    let deletes: Vec<(&str, &Value, &Value)> = notices
        .iter()
        .filter(|(event, _)| event.starts_with("EpisodeFileDelete"))
        .map(|(event, notice)| {
            (
                event.as_str(),
                &notice["deleteReason"],
                &notice["file"]["relativePath"],
            )
        })
        .collect();
    assert_eq!(
        deletes,
        [(
            "EpisodeFileDelete",
            &json!("ManualOverride"),
            &json!("Season 1/s01e01.mkv")
        )],
        "{notices:?}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_finishes_a_blocked_download(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::import::manual_import::run_manual_import;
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
    let release = "Possible.Agents.S01E02.720p.HDTV.x264-GRP";
    std::fs::create_dir_all(format!("{root}/downloads/{release}")).unwrap();
    let file = format!("{root}/downloads/{release}/episode.two.mkv");
    std::fs::write(&file, b"video").unwrap();
    let fake = FakeTransmission::start().await;
    fake.with(|fake| {
        let mut item = torrent("aaa", release, "tv-sonarr", 0);
        item["downloadDir"] = json!(format!("{root}/downloads"));
        fake.torrents = vec![item];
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
    let record = &queue.body["records"][0];
    assert_eq!(record["trackedDownloadState"], "importBlocked", "{record}");
    let episode = record["episodeIds"][0].as_i64().unwrap();

    run_manual_import(
        &pool,
        &server_folders,
        &command(
            "ManualImport",
            json!({"files": [{
                "path": file,
                "folderName": release,
                "seriesId": show.series,
                "episodeIds": [episode],
                "downloadId": "AAA",
            }]}),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    // A torrent: copied (or hardlinked), so it keeps seeding.
    assert!(
        std::path::Path::new(&file).exists(),
        "a torrent's source file stays for seeding: {file}"
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let state: Vec<&Value> = queue.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| &record["trackedDownloadState"])
        .collect();
    assert!(
        state.iter().all(|state| *state == "imported"),
        "{}",
        queue.body
    );
    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/episode?episodeId={episode}&eventType=downloadFolderImported"),
        None,
    )
    .await;
    assert_eq!(history.body[0]["downloadId"], "AAA");
    assert_eq!(history.body[0]["sourceTitle"], release);
    assert_eq!(
        history.body[0]["data"]["downloadClientName"],
        "Transmission"
    );
}

/// D186, D192: a series version's files, recorded or named so, are left
/// out of Manual Import's listings and refused as main files, so the main
/// file's row stays; one path is never both (migration 139).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_leaves_a_versions_files_alone(pool: PgPool) {
    use denkeeper_db::library::{Coverage, ImportedFile};
    use denkeeper_server::import::manual_import::run_manual_import;
    let server_folders = TestFolders::new();
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let folder = tempfile::tempdir().unwrap();
    let library_folder = format!("{}/tv/Possible Agents", folder.path().to_str().unwrap());
    sqlx::query("UPDATE series SET path = $1")
        .bind(&library_folder)
        .execute(&pool)
        .await
        .unwrap();
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    let third = episodes
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|episode| episode["seasonNumber"] == 1 && episode["episodeNumber"] == 3)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let version = denkeeper_db::library::add_series_version(&pool, show.series, "2160p", 1, true)
        .await
        .unwrap();
    let main = "Season 1/s01e01.mkv";
    let recorded = "Season 1/Possible Agents - S01E01 - 2160p.mkv";
    let named = "Season 1/Possible Agents - S01E03 - 2160p.mkv";
    let other = "Season 2/mine.mkv";
    for (relative, size) in [(main, 32), (recorded, 48), (named, 56), (other, 64)] {
        write_file(
            std::path::Path::new(&format!("{library_folder}/{relative}")),
            size,
        );
    }
    let version_file = |relative_path: &str| ImportedFile {
        series_id: show.series,
        relative_path: relative_path.to_owned(),
        size: 48,
        scene_name: None,
        release_group: None,
        original_file_path: None,
        release_type: "singleEpisode".to_owned(),
        indexer_flags: 0,
        indexer: None,
        quality: json!({}),
        languages: json!([]),
        coverage: vec![Coverage {
            episode_id: show.first,
            part: 0,
        }],
        media_info: None,
    };
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::replace_episode_version_files(
        &mut connection,
        version,
        &[],
        &version_file(recorded),
    )
    .await
    .unwrap();
    drop(connection);

    // The series' own listing: the main file and the other video, not
    // the version's files.
    let listed = send(
        &app,
        "GET",
        &format!("/api/v5/manualimport?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    let mut paths: Vec<&str> = listed
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["relativePath"].as_str().unwrap())
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, [main, other], "{}", listed.body);
    // The folder's listing leaves them out with the existing files.
    let encoded: String = url::form_urlencoded::byte_serialize(library_folder.as_bytes()).collect();
    let in_folder = send(
        &app,
        "GET",
        &format!("/api/v5/manualimport?folder={encoded}&filterExistingFiles=true"),
        None,
    )
    .await;
    assert_eq!(in_folder.status, StatusCode::OK, "{}", in_folder.body);
    let folder_paths: Vec<&str> = in_folder
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["relativePath"].as_str().unwrap())
        .collect();
    assert_eq!(folder_paths, [other], "{}", in_folder.body);

    // Picked anyway, neither becomes a main file.
    let refused = run_manual_import(
        &pool,
        &server_folders,
        &command(
            "ManualImport",
            json!({"files": [
                {
                    "path": format!("{library_folder}/{recorded}"),
                    "seriesId": show.series,
                    "episodeIds": [show.first],
                },
                {
                    "path": format!("{library_folder}/{named}"),
                    "seriesId": show.series,
                    "episodeIds": [third],
                },
            ]}),
        ),
    )
    .await;
    let error = refused.expect_err("a version's file isn't imported as a main one");
    assert_eq!(
        error.message.matches("extra version's file").count(),
        2,
        "both refused as a version's: {}",
        error.message
    );
    let files = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    let rows: Vec<(&Value, &str)> = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|file| (&file["id"], file["relativePath"].as_str().unwrap()))
        .collect();
    assert_eq!(
        rows,
        [(&json!(show.file), main)],
        "the main file's row stays: {}",
        files.body
    );
    assert_eq!(
        denkeeper_db::library::episode_version_files(&pool, show.series, None)
            .await
            .unwrap()
            .len(),
        1,
        "the version's row stays"
    );

    // One path is one table's: the main file can't take the version's
    // path, nor a version the main's.
    let doubled = sqlx::query("UPDATE episode_files SET relative_path = $1 WHERE id = $2")
        .bind(recorded)
        .bind(show.file)
        .execute(&pool)
        .await;
    assert!(doubled.is_err(), "{doubled:?}");
    let mut connection = pool.acquire().await.unwrap();
    let doubled = denkeeper_db::library::replace_episode_version_files(
        &mut connection,
        version,
        &[],
        &version_file(main),
    )
    .await;
    assert!(doubled.is_err(), "{doubled:?}");
}

/// Recheck judges a row meant for an extra version against that version's
/// files (D213), as its import will: Denkeeper's own `versionId`.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn recheck_judges_a_row_against_its_version(pool: PgPool) {
    use denkeeper_db::library::{Coverage, ImportedFile};
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    // S01E03: the orderings agree on it, and the main version has no file.
    let third = episodes
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|episode| episode["seasonNumber"] == 1 && episode["episodeNumber"] == 3)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let version = denkeeper_db::library::add_series_version(&pool, show.series, "2160p", 1, true)
        .await
        .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::replace_episode_version_files(
        &mut connection,
        version,
        &[],
        &ImportedFile {
            series_id: show.series,
            relative_path: "Season 1/Possible Agents - S01E03 - 2160p.mkv".to_owned(),
            size: 48,
            scene_name: None,
            release_group: None,
            original_file_path: None,
            release_type: "singleEpisode".to_owned(),
            indexer_flags: 0,
            indexer: None,
            quality: json!({"quality": {"id": 3}, "revision": {"version": 1, "real": 0}}),
            languages: json!([]),
            coverage: vec![Coverage {
                episode_id: i32::try_from(third).unwrap(),
                part: 0,
            }],
            media_info: None,
        },
    )
    .await
    .unwrap();
    drop(connection);
    let folder = tempfile::tempdir().unwrap();
    let path = format!(
        "{}/Possible.Agents.S01E03.720p.HDTV.x264-GRP.mkv",
        folder.path().to_str().unwrap()
    );
    std::fs::write(&path, b"video").unwrap();

    let recheck = |version_id: Option<i32>| {
        let mut row = json!({"path": path, "seriesId": show.series, "episodeIds": [third]});
        if let Some(id) = version_id {
            row["versionId"] = json!(id);
        }
        let app = app.clone();
        async move {
            let rechecked = send(&app, "POST", "/api/v5/manualimport", Some(json!([row]))).await;
            assert_eq!(rechecked.status, StatusCode::OK, "{}", rechecked.body);
            rechecked.body[0]["rejections"]
                .as_array()
                .unwrap()
                .iter()
                .map(|rejection| rejection["message"].as_str().unwrap().to_owned())
                .collect::<Vec<String>>()
        }
    };
    let against_main = recheck(None).await;
    assert!(
        !against_main
            .iter()
            .any(|message| message.starts_with("Not an upgrade")),
        "the main version has no file for it: {against_main:?}"
    );
    let against_version = recheck(Some(version)).await;
    assert!(
        against_version
            .iter()
            .any(|message| message.starts_with("Not an upgrade for existing episode file(s)")),
        "judged against the version's file: {against_version:?}"
    );
    let unknown = recheck(Some(9999)).await;
    assert!(
        unknown
            .iter()
            .any(|message| message == &format!("Series {} has no version 9999", show.series)),
        "{unknown:?}"
    );
}

/// D254: in a season pack, a file named only by its episode title is that
/// episode, and one whose number and title name different episodes is
/// left to be checked, its number's reading shown.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_files_episode_title_finds_or_questions_its_episode(pool: PgPool) {
    let show = library_with_show(&pool).await;
    // Titles without digits, which would read as episode numbers.
    let mut connection = pool.acquire().await.unwrap();
    let by_tmdb =
        denkeeper_db::library::episodes_by_external_id(&mut connection, show.series, "tmdb")
            .await
            .unwrap();
    for (tmdb, title) in [("1201", "Fresh Paint"), ("1202", "We'll Never Have Lisbon")] {
        sqlx::query("UPDATE episodes SET title = $1 WHERE id = $2")
            .bind(title)
            .bind(by_tmdb[tmdb])
            .execute(&pool)
            .await
            .unwrap();
    }
    let app = app(pool.clone());
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let pack = "Possible.Agents.S02.720p.HDTV.x264-GRP";
    std::fs::create_dir_all(format!("{root}/{pack}")).unwrap();
    std::fs::write(
        format!("{root}/{pack}/Well.Never.Have.Lisbon.mkv"),
        b"video",
    )
    .unwrap();
    std::fs::write(
        format!("{root}/{pack}/E01.Well.Never.Have.Lisbon.mkv"),
        b"video",
    )
    .unwrap();

    let listed = send(
        &app,
        "GET",
        &format!("/api/v5/manualimport?folder={root}"),
        None,
    )
    .await;
    let items = listed.body.as_array().unwrap();
    let row = |name: &str| {
        items
            .iter()
            .find(|item| item["relativePath"] == format!("{pack}/{name}"))
            .unwrap_or_else(|| panic!("{name} listed: {}", listed.body))
    };
    let titled = row("Well.Never.Have.Lisbon.mkv");
    assert_eq!(titled["rejections"], json!([]), "{titled}");
    let numbers: Vec<(i64, i64)> = titled["episodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["seasonNumber"].as_i64().unwrap(),
                e["episodeNumber"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(numbers, vec![(2, 2)], "the title's episode: {titled}");

    let questioned = row("E01.Well.Never.Have.Lisbon.mkv");
    assert_eq!(
        questioned["rejections"][0]["message"],
        "The file's number reads 2x01, but its title names 2x02; check the episodes, then import.",
        "{questioned}"
    );
    assert_eq!(
        questioned["episodes"][0]["episodeNumber"], 1,
        "the number's reading is shown to be checked: {questioned}"
    );
}

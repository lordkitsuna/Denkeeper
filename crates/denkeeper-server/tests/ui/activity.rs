//! Activity: the queue, history and manual import.

use axum::http::StatusCode;
use denkeeper_db::history::HistoryEventType;
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_test_support::fixtures::{SHOW, tmdb_client};
use denkeeper_test_support::html;
use denkeeper_test_support::page::sign_in;
use serde_json::{Value, json};

use crate::{add_series, api_json, app, app_with_tmdb, serve_show, setup, signed_in};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_queue_sorts_filters_refreshes_and_removes_in_bulk(pool: PgPool) {
    setup(&pool).await;
    add_series(&pool, "Zebra Show", true).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let fake = FakeTransmission::start().await;
    let client = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings: fake.settings(),
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let series = api_json(&app, "/api/v5/series").await[0]["id"]
        .as_i64()
        .unwrap();
    for (hash, title, series_id) in [
        ("A".repeat(40), "Zebra.Show.S01E01.720p-GRP", Some(series)),
        ("B".repeat(40), "Mystery.Show.S01E01.720p-GRP", None),
    ] {
        sqlx::query(
            "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
                 output_path, total_size, remaining_size, client_status, series_id)
             VALUES ($1, $2, 'torrent', $3, '/downloads/x', 2048, 1024, 'downloading', $4)",
        )
        .bind(client)
        .bind(&hash)
        .bind(title)
        .bind(series_id.map(|id| i32::try_from(id).unwrap()))
        .execute(&pool)
        .await
        .unwrap();
    }

    let page = signed_in(
        &app,
        "GET",
        "/activity/queue?sort=title&dir=asc",
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let mystery = page.body.find("Mystery.Show").expect("unknown item shown");
    let zebra = page.body.find("Zebra.Show").expect("known item shown");
    assert!(mystery < zebra, "sorted by release title");
    assert!(
        page.body.contains("sort=title&#38;dir=desc"),
        "the active column flips: {}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/activity/queue?sort=title&dir=desc",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.find("Zebra.Show").unwrap() < page.body.find("Mystery.Show").unwrap(),
        "the descending sort puts Zebra before Mystery: {}",
        page.body
    );
    let page = signed_in(&app, "GET", "/activity/queue?unknown=false", &cookie, None).await;
    assert!(
        page.body.contains("Zebra.Show") && !page.body.contains("Mystery.Show"),
        "hiding unknown items leaves only the known release: {}",
        page.body
    );
    assert!(
        page.body.contains("Show Unknown Series"),
        "the toggle offers to show the unknown items again: {}",
        page.body
    );

    let reply = signed_in(
        &app,
        "POST",
        "/activity/queue/refresh",
        &cookie,
        Some("back=https%3A%2F%2Fexample.com%2F"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/activity/queue?notice=refreshing"),
        "only the queue list is a place to go back to"
    );
    let commands = api_json(&app, "/api/v5/command").await;
    assert!(
        commands
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "RefreshMonitoredDownloads"),
        "refreshing the queue queues RefreshMonitoredDownloads: {}",
        commands
    );

    let page = signed_in(&app, "GET", "/activity/queue?select=1", &cookie, None).await;
    assert!(
        page.body.contains(r#"id="queue-select""#),
        "select mode shows the queue's selection form: {}",
        page.body
    );
    let queue = api_json(&app, "/api/v5/queue?includeUnknownSeriesItems=true").await;
    let unknown_id = queue["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["title"] == "Mystery.Show.S01E01.720p-GRP")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let back = "%2Factivity%2Fqueue%3Fsort%3Dtitle%26dir%3Dasc%26unknown%3Dtrue";
    let reply = signed_in(
        &app,
        "POST",
        "/activity/queue/bulk",
        &cookie,
        Some(&format!("back={back}&action=remove")),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/activity/queue?sort=title&dir=asc&unknown=true&notice=noneSelected")
    );
    let reply = signed_in(
        &app,
        "POST",
        "/activity/queue/bulk",
        &cookie,
        Some(&format!(
            "back={back}&ids={unknown_id}&removalMethod=ignore&blocklistMethod=doNotBlocklist&action=remove"
        )),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/activity/queue?sort=title&dir=asc&unknown=true&notice=removed"),
        "{}",
        reply.body
    );
    let page = signed_in(&app, "GET", "/activity/queue?notice=removed", &cookie, None).await;
    assert!(
        page.body.contains("Zebra.Show") && !page.body.contains("Mystery.Show"),
        "the removed unknown item is gone and the known one stays: {}",
        page.body
    );
    assert!(
        page.body.contains("Selected items removed."),
        "the page confirms the removal: {}",
        page.body
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn history_filters_details_mark_failed_and_blocklist_bulk(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    let series = i32::try_from(
        api_json(&app, "/api/v5/series").await[0]["id"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, series)
        .await
        .unwrap();
    denkeeper_test_support::fixtures::apply_add_choices(&pool, series).await;
    let episodes = api_json(&app, &format!("/api/v5/episode?seriesId={series}")).await;
    let episode = i32::try_from(episodes[0]["id"].as_i64().unwrap()).unwrap();
    let quality = json!({"quality": {"id": 4, "name": "HDTV-720p", "source": "television",
                                     "resolution": 720}, "revision": {"version": 1, "real": 0, "isRepack": false}});
    let mut connection = pool.acquire().await.unwrap();
    for (event, title, data) in [
        (
            HistoryEventType::Grabbed,
            "Possible.Agents.S01E01.720p-GRP",
            json!({"indexer": "Fake Indexer", "releaseGroup": "GRP", "customFormatScore": "15",
                   "downloadClientName": "Transmission", "age": "3", "size": "1048576",
                   "releaseSource": "InteractiveSearch"}),
        ),
        (
            HistoryEventType::DownloadFolderImported,
            "Possible.Agents.S01E01.720p-OTHER",
            json!({"droppedPath": "/downloads/a.mkv", "importedPath": "/tv/a.mkv"}),
        ),
    ] {
        denkeeper_db::history::NewHistory {
            series_id: series,
            episode_ids: vec![episode],
            source_title: title.to_owned(),
            quality: quality.clone(),
            languages: json!([]),
            event_type: event,
            download_id: None,
            data,
        }
        .insert(&mut connection)
        .await
        .unwrap();
    }
    drop(connection);

    let page = signed_in(&app, "GET", "/activity/history", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "Filter: All",
        "<dt>Indexer</dt><dd>Fake Indexer</dd>",
        "<dt>Custom Format Score</dt><dd>+15</dd>",
        "<dt>Age When Grabbed</dt><dd>3 days</dd>",
        "<dt>Release Source</dt><dd>Interactive Search</dd>",
        "<dt>Imported To</dt><dd>/tv/a.mkv</dd>",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert_eq!(page.body.matches("Mark as Failed").count(), 1, "grabs only");
    let page = signed_in(
        &app,
        "GET",
        "/activity/history?filter=imported",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Filter: Imported"),
        "the page names the active filter: {}",
        page.body
    );
    assert!(
        page.body.contains("720p-OTHER") && !page.body.contains("720p-GRP"),
        "the imported filter lists only the imported release: {}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/series/possible-agents/history",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Mark as Failed"),
        "the series' history has details too"
    );

    let history = api_json(&app, "/api/v5/history?eventType=1").await;
    let grab = history["records"][0]["id"].as_i64().unwrap();
    let reply = signed_in(
        &app,
        "POST",
        &format!("/activity/history/{grab}/failed"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/activity/history?notice=markedFailed"),
        "{}",
        reply.body
    );
    let failed = api_json(&app, "/api/v5/history?eventType=4").await;
    assert_eq!(failed["totalRecords"], 1, "{failed}");

    let page = signed_in(&app, "GET", "/activity/blocklist", &cookie, None).await;
    assert!(
        page.body.contains("Possible.Agents.S01E01.720p-GRP"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("sort=sourceTitle&#38;dir=asc"),
        "sortable: {}",
        page.body
    );
    assert_eq!(
        html::description(&page.body, "Indexer").as_deref(),
        Some("Fake Indexer"),
        "the blocked release's facts: {}",
        page.body
    );
    let page = signed_in(&app, "GET", "/activity/blocklist?select=1", &cookie, None).await;
    assert!(
        page.body.contains(r#"id="blocklist-select""#),
        "select mode shows the blocklist's selection form: {}",
        page.body
    );
    let blocked = api_json(&app, "/api/v5/blocklist").await["records"][0]["id"]
        .as_i64()
        .unwrap();
    let reply = signed_in(
        &app,
        "POST",
        "/activity/blocklist/bulk",
        &cookie,
        Some(&format!(
            "back=%2Factivity%2Fblocklist%3Fsort%3Ddate%26dir%3Ddesc&ids={blocked}"
        )),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/activity/blocklist?sort=date&dir=desc&notice=removed")
    );
    assert_eq!(api_json(&app, "/api/v5/blocklist").await["totalRecords"], 0);
}

/// D186: a series with extra versions gets a Version column on Manual
/// Import, Main by default; a file imported into a version becomes the
/// version's file, named with its ending, and no main file.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_imports_into_a_chosen_version(pool: PgPool) {
    use denkeeper_db::library::ExternalProvider;
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    add_series(&pool, "Possible Agents", true).await;
    let series: i32 = sqlx::query_scalar("SELECT id FROM series")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::set_series_external_id(
        &mut connection,
        series,
        ExternalProvider::Tmdb,
        &SHOW.to_string(),
    )
    .await
    .unwrap();
    drop(connection);
    denkeeper_metadata::refresh_series(&pool, &tmdb_client(&fake), series)
        .await
        .unwrap();
    let library = tempfile::tempdir().unwrap();
    let series_folder = library.path().join("Possible Agents");
    std::fs::create_dir_all(&series_folder).unwrap();
    sqlx::query("UPDATE series SET path = $1")
        .bind(series_folder.to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();
    let mut naming = denkeeper_db::naming_settings::naming_config(&pool)
        .await
        .unwrap();
    naming.rename_episodes = true;
    naming.standard_episode_format = "{Series Title} - S{season:00}E{episode:00}".to_owned();
    naming.season_folder_format = "Season {season}".to_owned();
    denkeeper_db::naming_settings::save_naming_config(&pool, &naming)
        .await
        .unwrap();
    let version = denkeeper_db::library::add_series_version(&pool, series, "2160p", 1, true)
        .await
        .unwrap();
    let downloads = tempfile::tempdir().unwrap();
    let root = downloads.path().to_str().unwrap().to_owned();
    let named = "Possible.Agents.S01E02.2160p.WEB-DL.x264-GRP.mkv";
    std::fs::write(format!("{root}/{named}"), b"video").unwrap();
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let encoded: String = url::form_urlencoded::byte_serialize(root.as_bytes()).collect();
    let page = signed_in(
        &app,
        "GET",
        &format!("/wanted/import?folder={encoded}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let versions = html::select_options(&page.body, "version_0");
    assert_eq!(
        versions
            .iter()
            .map(|choice| (
                choice.value.as_str(),
                choice.label.as_str(),
                choice.selected
            ))
            .collect::<Vec<_>>(),
        [
            ("0", "Main", true),
            (version.to_string().as_str(), "2160p", false)
        ],
        "the series' versions, Main by default: {}",
        page.body
    );

    let pair = |key: &str, value: &str| {
        format!(
            "{key}={}",
            url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>()
        )
    };
    let form = [
        pair("folder", &root),
        pair("action", "import"),
        pair("importMode", "copy"),
        pair("path_0", &format!("{root}/{named}")),
        pair("relativePath_0", named),
        pair("import_0", "on"),
        pair("series_0", &series.to_string()),
        pair("episodes_0", "1x02"),
        pair("quality_0", "18"),
        pair("language_0", "1"),
        pair("version_0", &version.to_string()),
    ]
    .join("&");
    let queued = signed_in(&app, "POST", "/wanted/import", &cookie, Some(&form)).await;
    assert_eq!(
        queued.location.as_deref(),
        Some("/system/tasks?queued=ManualImport"),
        "{}",
        queued.body
    );
    let body: Value = sqlx::query_scalar("SELECT body FROM commands WHERE name = 'ManualImport'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        body["files"][0]["versionId"], version,
        "the chosen version is posted: {body}"
    );

    let folders = denkeeper_test_support::app::TestFolders::new();
    let message = denkeeper_server::import::manual_import::run_manual_import(
        &pool,
        &folders,
        &denkeeper_test_support::fixtures::command("ManualImport", body),
    )
    .await
    .unwrap();
    assert!(
        message
            .as_deref()
            .is_some_and(|message| message.starts_with("Manually imported 1 files")),
        "{message:?}"
    );
    let imported = denkeeper_db::library::episode_version_files(&pool, series, Some(version))
        .await
        .unwrap();
    assert_eq!(imported.len(), 1, "the version's file: {imported:?}");
    assert_eq!(
        imported[0].relative_path, "Season 1/Possible Agents - S01E02 - 2160p.mkv",
        "named as the main file would be, with the version's ending"
    );
    assert!(
        series_folder
            .join("Season 1/Possible Agents - S01E02 - 2160p.mkv")
            .exists(),
        "the version's file is placed"
    );
    assert!(
        denkeeper_db::library::series_files(&pool, series)
            .await
            .unwrap()
            .is_empty(),
        "no main file"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn manual_import_lists_rechecks_and_queues(pool: PgPool) {
    use denkeeper_db::library::ExternalProvider;
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    add_series(&pool, "Possible Agents", true).await;
    let series: i32 = sqlx::query_scalar("SELECT id FROM series")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::library::set_series_external_id(
        &mut connection,
        series,
        ExternalProvider::Tmdb,
        &SHOW.to_string(),
    )
    .await
    .unwrap();
    drop(connection);
    denkeeper_metadata::refresh_series(&pool, &tmdb_client(&fake), series)
        .await
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    let named = "Possible.Agents.S01E02.720p.HDTV.x264-GRP.mkv";
    std::fs::write(format!("{root}/{named}"), b"video").unwrap();
    std::fs::write(format!("{root}/mystery.mkv"), b"video").unwrap();
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let empty = signed_in(&app, "GET", "/wanted/import", &cookie, None).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert!(empty.body.contains(r#"name="folder""#), "{}", empty.body);
    assert!(!empty.body.contains("Folder not found"), "{}", empty.body);
    let gone = signed_in(
        &app,
        "GET",
        "/wanted/import?folder=%2Fno%2Fsuch%2Ffolder",
        &cookie,
        None,
    )
    .await;
    assert!(
        gone.body.contains("Folder not found") && !gone.body.contains("No video files found"),
        "{}",
        gone.body
    );
    let encoded: String = url::form_urlencoded::byte_serialize(root.as_bytes()).collect();
    let page = signed_in(
        &app,
        "GET",
        &format!("/wanted/import?folder={encoded}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains(named), "{}", page.body);
    assert!(page.body.contains(r#"value="1x02""#), "{}", page.body);
    assert!(page.body.contains("Unknown Series"), "{}", page.body);
    let index_of = |body: &str, file: &str| {
        let at = body.find(&format!(r#"value="{file}""#)).unwrap();
        let name = &body[..at];
        let start = name.rfind("relativePath_").unwrap() + "relativePath_".len();
        name[start..].split('"').next().unwrap().to_owned()
    };
    let known = index_of(&page.body, named);
    let unknown = index_of(&page.body, "mystery.mkv");
    let form = |action: &str, mystery_episodes: &str, import_mystery: bool| {
        let pair = |key: &str, value: &str| {
            format!(
                "{key}={}",
                url::form_urlencoded::byte_serialize(value.as_bytes()).collect::<String>()
            )
        };
        let mut fields = vec![
            pair("folder", &root),
            pair("action", action),
            pair("importMode", "copy"),
            pair(&format!("path_{known}"), &format!("{root}/{named}")),
            pair(&format!("relativePath_{known}"), named),
            pair(&format!("import_{known}"), "on"),
            pair(&format!("series_{known}"), &series.to_string()),
            pair(&format!("episodes_{known}"), "1x02"),
            pair(&format!("quality_{known}"), "4"),
            pair(&format!("language_{known}"), "1"),
            // The listing's flags (a grab's), carried in a hidden field.
            pair(&format!("indexerFlags_{known}"), "9"),
            pair(&format!("path_{unknown}"), &format!("{root}/mystery.mkv")),
            pair(&format!("relativePath_{unknown}"), "mystery.mkv"),
            pair(&format!("series_{unknown}"), &series.to_string()),
            pair(&format!("episodes_{unknown}"), mystery_episodes),
            pair(&format!("quality_{unknown}"), "1"),
            pair(&format!("language_{unknown}"), "1"),
        ];
        if import_mystery {
            fields.push(pair(&format!("import_{unknown}"), "on"));
        }
        fields.join("&")
    };

    // Recheck: the mystery file, now for the series and 1x01.
    let rechecked = signed_in(
        &app,
        "POST",
        "/wanted/import",
        &cookie,
        Some(&form("recheck", "S01E01", false)),
    )
    .await;
    assert_eq!(rechecked.status, StatusCode::OK, "{}", rechecked.body);
    assert!(
        !rechecked.body.contains("Unknown Series"),
        "{}",
        rechecked.body
    );
    assert!(
        rechecked.body.contains(r#"value="1x01""#),
        "{}",
        rechecked.body
    );
    assert_eq!(
        html::input_value(&rechecked.body, &format!("indexerFlags_{known}")).as_deref(),
        Some("9"),
        "the rechecked row keeps its indexer flags: {}",
        rechecked.body
    );
    // A code the series doesn't have.
    let wrong = signed_in(
        &app,
        "POST",
        "/wanted/import",
        &cookie,
        Some(&form("recheck", "3x09", false)),
    )
    .await;
    assert!(wrong.body.contains("has no episode 3x09"), "{}", wrong.body);
    // Importing a checked row without episodes is refused.
    let refused = signed_in(
        &app,
        "POST",
        "/wanted/import",
        &cookie,
        Some(&form("import", "", true)),
    )
    .await;
    assert!(
        refused
            .body
            .contains("Choose a series and episodes for: mystery.mkv"),
        "{}",
        refused.body
    );

    let queued = signed_in(
        &app,
        "POST",
        "/wanted/import",
        &cookie,
        Some(&form("import", "1x01", true)),
    )
    .await;
    assert_eq!(
        queued.location.as_deref(),
        Some("/system/tasks?queued=ManualImport"),
        "{}",
        queued.body
    );
    let body: Value = sqlx::query_scalar("SELECT body FROM commands WHERE name = 'ManualImport'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(body["importMode"], "copy");
    let files = body["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{body}");
    // Rows come in the folder's order, which the disk decides.
    let file = |path: String| {
        files
            .iter()
            .find(|file| file["path"] == path)
            .unwrap()
            .clone()
    };
    let picked = file(format!("{root}/{named}"));
    assert_eq!(picked["seriesId"], series);
    assert_eq!(picked["quality"]["quality"]["id"], 4);
    assert_eq!(
        picked["indexerFlags"], 9,
        "the row's indexer flags are posted: {picked}"
    );
    let mystery = file(format!("{root}/mystery.mkv"));
    assert_eq!(mystery["episodeIds"].as_array().unwrap().len(), 1);
}

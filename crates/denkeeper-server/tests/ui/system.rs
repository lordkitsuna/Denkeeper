//! System: events, dry run mode, status and tasks, the calendar, log
//! files, backups, the recycle bin and the live events stream.

use std::time::Duration;

use axum::body::{self, Body};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_server::client_info::Peer;
use denkeeper_server::folders::Folders;
use denkeeper_server::logs::log_files::LogFiles;
use denkeeper_server::ui::ui_state::UiState;
use denkeeper_test_support::fixtures::{SHOW, tmdb_client};
use denkeeper_test_support::html;
use denkeeper_test_support::page::{REMOTE, sign_in};
use denkeeper_test_support::program::stand_in_program;
use serde_json::json;
use tower::ServiceExt;

use crate::{api_json, app, app_with_tmdb, app_with_ui, serve_show, setup, signed_in, test_app};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn system_events_list_filter_and_clear(pool: PgPool) {
    use denkeeper_db::log_events::{self, NewLogEvent};
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/system/events", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("No events found."), "{}", page.body);

    let now = chrono::Utc::now();
    let mut events: Vec<NewLogEvent> = (0..55)
        .map(|n| NewLogEvent {
            time: now,
            level: "info",
            logger: "server::scheduler".to_owned(),
            message: format!("tick {n}"),
        })
        .collect();
    events.push(NewLogEvent {
        time: now,
        level: "error",
        logger: "server::import".to_owned(),
        message: "import failed <b>".to_owned(),
    });
    log_events::insert_log_events(&pool, &events).await.unwrap();

    let page = signed_in(&app, "GET", "/system/events", &cookie, None).await;
    let body = &page.body;
    assert!(
        html::elements(body, "span").iter().any(|badge| {
            badge.has_classes("badge danger")
                && badge.attribute("title") == Some("error")
                && badge.text() == "error"
        }) && body.contains("import failed &#60;b&#62;")
            && body.contains("Page 1 of 2")
            && html::has_link(body, "/system/events?page=2")
            && body.contains("Filter: All"),
        "{body}"
    );
    assert!(!body.contains("tick 0<"), "the oldest is on page 2");
    let page = signed_in(&app, "GET", "/system/events?level=error", &cookie, None).await;
    assert!(
        page.body.contains("Filter: Error")
            && page.body.contains("import failed")
            && !page.body.contains("tick "),
        "{}",
        page.body
    );

    let reply = signed_in(&app, "POST", "/system/events/clear", &cookie, Some("")).await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/system/events?notice=cleared")
    );
    let queued: i64 = sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'ClearLog'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(queued, 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn dry_run_mode_is_chosen_with_a_restart_and_its_plans_listed(pool: PgPool) {
    use denkeeper_db::planned_action::{NewPlannedAction, record_planned_action};

    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/settings/general", &cookie, None).await;
    assert!(
        html::input_value(&page.body, "dryRun").as_deref() == Some("on")
            && html::checkbox_checked(&page.body, "dryRun") == Some(false),
        "off at first: {}",
        page.body
    );
    let reply = signed_in(
        &app,
        "POST",
        "/settings/general/dryrun",
        &cookie,
        Some("dryRun=on"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(
        reply
            .body
            .contains("Dry run mode is turned on. Denkeeper is restarting."),
        "{}",
        reply.body
    );
    assert!(
        denkeeper_db::host_settings::dry_run(&pool).await.unwrap(),
        "turning dry run on saves it"
    );
    let page = signed_in(&app, "GET", "/settings/general", &cookie, None).await;
    assert!(
        html::input_value(&page.body, "dryRun").as_deref() == Some("on")
            && html::checkbox_checked(&page.body, "dryRun") == Some(true)
            && page.body.contains("starts with the next restart")
            && !page.body.contains("<strong>Dry run mode:</strong>"),
        "chosen, not yet in effect: {}",
        page.body
    );

    for _ in 0..2 {
        record_planned_action(
            &pool,
            &NewPlannedAction {
                library: Some(denkeeper_profiles::Library::Series),
                action: "Rename",
                subject: "Made Up Show",
                source: "/tv/Made Up Show/e1.mkv",
                target: "/tv/Made Up Show/Season 1/e1.mkv",
            },
        )
        .await
        .unwrap();
    }
    let page = signed_in(&app, "GET", "/system/dryrun", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("Dry run mode is off")
            && page.body.contains("/tv/Made Up Show/Season 1/e1.mkv")
            && html::has_text(&page.body, "td", "hide-small", "2"),
        "{}",
        page.body
    );
    let reply = signed_in(&app, "POST", "/system/dryrun/clear", &cookie, Some("")).await;
    assert_eq!(reply.location.as_deref(), Some("/system/dryrun?cleared=1"));
    let page = signed_in(&app, "GET", "/system/dryrun?cleared=1", &cookie, None).await;
    assert!(
        page.body.contains("1 planned action(s) cleared.")
            && page.body.contains("Nothing planned."),
        "{}",
        page.body
    );

    // Off again: chosen for the next start.
    let reply = signed_in(&app, "POST", "/settings/general/dryrun", &cookie, Some("")).await;
    assert!(
        reply.body.contains("Dry run mode is turned off."),
        "{}",
        reply.body
    );
    assert!(
        !denkeeper_db::host_settings::dry_run(&pool).await.unwrap(),
        "turning dry run off saves it"
    );
    // Nothing to change: no restart.
    let reply = signed_in(&app, "POST", "/settings/general/dryrun", &cookie, Some("")).await;
    assert_eq!(reply.location.as_deref(), Some("/settings/general"));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn database_changes_reach_the_events_stream(pool: PgPool) {
    use tokio_stream::StreamExt;

    setup(&pool).await;
    let ui = UiState::new(pool.clone());
    let live = ui.live.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let listener = {
        let live = live.clone();
        let pool = pool.clone();
        tokio::spawn(async move {
            live.listen(pool, async {
                let _ = stopped.await;
            })
            .await;
        })
    };
    let mut receiver = live.subscribe();
    // The listener connects in the background: poke until it hears. A
    // statement that touches no rows still fires the statement trigger.
    let heard = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            sqlx::query("DELETE FROM blocklist WHERE false")
                .execute(&pool)
                .await
                .unwrap();
            if let Ok(Ok(topic)) =
                tokio::time::timeout(Duration::from_millis(200), receiver.recv()).await
            {
                return topic;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(heard, "blocklist");
    sqlx::query("UPDATE tracked_downloads SET state = state WHERE false")
        .execute(&pool)
        .await
        .unwrap();
    let topic = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let topic = receiver.recv().await.unwrap();
            if topic != "blocklist" {
                return topic;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(topic, "queue");

    // The browser side: /events streams topics, and shutdown ends it.
    let app = app_with_ui(&pool, "", None, ui, None);
    let cookie = sign_in(&app, false).await;
    let mut request = Request::get("/events")
        .header(header::HOST, "sonarr.test")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(Peer::Tcp(REMOTE.parse().unwrap())));
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    assert_eq!(response.headers()["x-accel-buffering"], "no");
    let mut body = response.into_body().into_data_stream();
    live.publish("history");
    let chunk = tokio::time::timeout(Duration::from_secs(5), body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&chunk),
        "event: history\ndata: history\n\n"
    );
    drop(stop);
    listener.await.unwrap();
    let end = tokio::time::timeout(Duration::from_secs(5), body.next())
        .await
        .unwrap();
    assert!(
        end.is_none(),
        "shutdown ends the stream, so it can't hold the server open"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn system_and_calendar_pages(pool: PgPool) {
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
    denkeeper_db::commands::ensure_scheduled_task(&pool, "RssSync", 15)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/system/status", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("PostgreSQL 19") && page.body.contains(&root),
        "{}",
        page.body
    );
    assert!(
        page.body.contains("Not read: ffprobe is not installed"),
        "a test process looks for no ffprobe (D241): {}",
        page.body
    );
    // Health comes first; a fresh setup has no download client or indexer.
    assert!(
        html::has_text(&page.body, "h2", "", "Health")
            && page.body.contains("No download client is available")
            && page
                .body
                .contains("https://wiki.servarr.com/sonarr/system#no-download-client-is-available"),
        "{}",
        page.body
    );
    // Every library's issues, each hidden on its own (D190).
    assert!(
        page.body
            .contains("https://wiki.servarr.com/radarr/system#no-download-client-is-available"),
        "the movies' report too"
    );
    let message = "No download client is available";
    let hidden = signed_in(
        &app,
        "POST",
        "/system/health/dismiss",
        &cookie,
        Some(&format!(
            "library=series&source=DownloadClientCheck&message={}&for=forever",
            message.replace(' ', "+")
        )),
    )
    .await;
    assert_eq!(
        hidden.location.as_deref(),
        Some("/system/status"),
        "{}",
        hidden.body
    );
    let page = signed_in(&app, "GET", "/system/status", &cookie, None).await;
    assert!(
        page.body.contains("Hidden issues (1)")
            && page.body.contains("Dismissed")
            && !page
                .body
                .contains("https://wiki.servarr.com/sonarr/system#no-download-client-is-available")
            && page
                .body
                .contains("https://wiki.servarr.com/radarr/system#no-download-client-is-available"),
        "{}",
        page.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/system/health/dismiss",
        &cookie,
        Some("library=books&source=X&message=y&for=forever"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let id = denkeeper_db::health_dismissals::health_dismissals(&pool)
        .await
        .unwrap()[0]
        .id;
    let restored = signed_in(
        &app,
        "POST",
        &format!("/system/health/{id}/restore"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(restored.location.as_deref(), Some("/system/status"));
    let page = signed_in(&app, "GET", "/system/status", &cookie, None).await;
    assert!(
        !page.body.contains("Hidden issues")
            && page
                .body
                .contains("https://wiki.servarr.com/sonarr/system#no-download-client-is-available"),
        "{}",
        page.body
    );

    let page = signed_in(&app, "GET", "/system/tasks", &cookie, None).await;
    assert!(
        page.body.contains("Rss Sync") && page.body.contains("15 minutes"),
        "{}",
        page.body
    );
    let run = signed_in(
        &app,
        "POST",
        "/system/tasks/run",
        &cookie,
        Some("taskName=RssSync"),
    )
    .await;
    assert_eq!(
        run.location.as_deref(),
        Some("/system/tasks?queued=RssSync"),
        "{}",
        run.body
    );
    let page = signed_in(&app, "GET", "/system/tasks?queued=RssSync", &cookie, None).await;
    assert!(
        page.body.contains("RssSync queued.") && html::has_text(&page.body, "span", "", "queued"),
        "{}",
        page.body
    );
    let refused = signed_in(
        &app,
        "POST",
        "/system/tasks/run",
        &cookie,
        Some("taskName=Backup"),
    )
    .await;
    assert_eq!(
        refused.status,
        StatusCode::BAD_REQUEST,
        "only scheduled tasks"
    );
    // The panic buttons (D191): pause, cancel the queued RssSync, resume.
    assert!(page.body.contains("Cancel Queued (1)"), "{}", page.body);
    let paused = signed_in(&app, "POST", "/system/tasks/pause", &cookie, Some("")).await;
    assert_eq!(
        paused.location.as_deref(),
        Some("/system/tasks?done=paused")
    );
    let page = signed_in(&app, "GET", "/system/tasks?done=paused", &cookie, None).await;
    assert!(
        page.body.contains("Tasks are paused") && page.body.contains("Resume Tasks"),
        "{}",
        page.body
    );
    let health = api_json(&app, "/api/v3/health").await;
    assert!(
        health
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["source"] == "TasksPausedCheck"),
        "{health}"
    );
    let cancelled = signed_in(&app, "POST", "/system/tasks/cancel", &cookie, Some("")).await;
    assert_eq!(
        cancelled.location.as_deref(),
        Some("/system/tasks?done=cancelled&count=1")
    );
    let resumed = signed_in(&app, "POST", "/system/tasks/resume", &cookie, Some("")).await;
    assert_eq!(
        resumed.location.as_deref(),
        Some("/system/tasks?done=resumed")
    );
    let page = signed_in(&app, "GET", "/system/tasks", &cookie, None).await;
    assert!(
        page.body.contains("Pause Tasks") && page.body.contains("Cancel Queued (0)"),
        "{}",
        page.body
    );

    // The calendar's week of June 10 2002 holds both episodes (June 11, 12).
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    let id = i32::try_from(
        api_json(&app, "/api/v5/series").await[0]["id"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();
    denkeeper_test_support::fixtures::apply_add_choices(&pool, id).await;
    let page = signed_in(&app, "GET", "/calendar?week=2002-06-12", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "Monday, Jun 10",
        "Mission 1",
        "Mission 2",
        "1x02",
        r#"calendar-event missing"#,
        r#"href="/series/possible-agents""#,
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert!(
        page.body.contains("view=week&#38;date=2002-06-05"),
        "previous week link: {}",
        page.body
    );
    assert!(
        page.body.contains("Search for Missing (2)"),
        "both aired without files"
    );
    assert!(
        page.body.contains(r#"class="calendar-legend""#),
        "the calendar shows its legend: {}",
        page.body
    );
    assert!(
        page.set_cookie
            .iter()
            .any(|c| c.starts_with("denkeeper-calendar=week.0")),
        "the view is remembered"
    );
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=month&date=2002-06-20",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("June 2002") && page.body.contains(r#"calendar-event missing"#),
        "the month view names the month and marks the missing episodes: {}",
        page.body
    );
    assert!(page.body.contains("Series Premiere"), "1x01 is marked");
    assert!(
        page.body.contains("view=month&#38;date=2002-07-20"),
        "next month"
    );
    // D182: a date at chrono's end is ignored, not a panic.
    let far = signed_in(
        &app,
        "GET",
        "/calendar?view=month&date=%2B262142-12-31",
        &cookie,
        None,
    )
    .await;
    assert_eq!(far.status, StatusCode::OK);
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=agenda&date=2002-06-01",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Tuesday, Jun 11") && !page.body.contains("Monday, Jun 10"),
        "the agenda lists only days with episodes: {}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=day&date=2002-06-12",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Mission 2") && !page.body.contains("Mission 1"),
        "the day view lists only that day's episode: {}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/calendar?view=forecast&date=2002-06-13",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Mission 2") && !page.body.contains("Mission 1"),
        "from June 12"
    );
    let reply = signed_in(
        &app,
        "POST",
        "/calendar/search",
        &cookie,
        Some("view=week&date=2002-06-12&unmonitored=false"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/calendar?view=week&date=2002-06-12&unmonitored=false&notice=searching")
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let search = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "EpisodeSearch")
        .expect("queued");
    assert_eq!(search["body"]["episodeIds"].as_array().unwrap().len(), 2);
    let feed = format!(
        r#"href="/feed/v5/calendar/Sonarr.ics?apikey={}""#,
        "k".repeat(32)
    );
    assert!(
        page.body.contains(&feed),
        "the iCal feed link: {}",
        page.body
    );
    let page = signed_in(&app, "GET", "/calendar?week=2002-07-01", &cookie, None).await;
    assert!(!page.body.contains("Mission"), "nothing that week");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn log_files_list_live_and_archived_days(pool: PgPool) {
    setup(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    for day in ["2026-11-01", "2026-12-06"] {
        std::fs::write(
            folder.path().join(format!("denkeeper.{day}.txt")),
            format!("{day}T08:00:00Z  INFO denkeeper_server: started <ok>\n"),
        )
        .unwrap();
    }
    let files = LogFiles::new(folder.path().to_path_buf(), 7, 19, "zstd".to_owned());
    let report = files
        .archive_old(chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap())
        .await
        .unwrap();
    assert_eq!(report.archived, 1);
    let app = app_with_ui(&pool, "", None, UiState::new(pool.clone()), Some(files));

    let list = api_json(&app, "/api/v5/log/file").await;
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["filename"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["denkeeper.2026-12-06.txt", "denkeeper.2026-11-01.txt"]
    );
    assert_eq!(
        list[1]["contentsUrl"],
        "/api/v5/log/file/denkeeper.2026-11-01.txt"
    );
    assert_eq!(list[1]["downloadUrl"], "/logfile/denkeeper.2026-11-01.txt");
    // Radarr's list: the same files, read through v3 (D169).
    let radarr = api_json(&app, "/api/v3/log/file").await;
    assert_eq!(
        radarr[1]["contentsUrl"],
        "/api/v3/log/file/denkeeper.2026-11-01.txt"
    );
    let request = Request::get("/api/v5/log/file/denkeeper.2026-11-01.txt")
        .header("X-Api-Key", "k".repeat(32))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );
    let text = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    assert_eq!(
        &text[..],
        b"2026-11-01T08:00:00Z  INFO denkeeper_server: started <ok>\n",
        "decompressed on request"
    );
    let request = Request::get("/api/v5/log/file/nope.txt")
        .header("X-Api-Key", "k".repeat(32))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/system/logs/files", &cookie, None).await;
    assert!(
        html::has_link(&page.body, "/system/logs/files/denkeeper.2026-11-01.txt"),
        "{}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/system/logs/files/denkeeper.2026-11-01.txt",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("started &#60;ok&#62;"),
        "escaped: {}",
        page.body
    );
    let download = signed_in(
        &app,
        "GET",
        "/logfile/denkeeper.2026-11-01.txt",
        &cookie,
        None,
    )
    .await;
    assert!(
        download.body.starts_with("2026-11-01T08:00:00Z"),
        "the download is the raw log file, from its first line: {}",
        download.body
    );
    let missing = signed_in(
        &app,
        "GET",
        "/system/logs/files/denkeeper.2020-01-01.txt",
        &cookie,
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn backups_are_listed_downloaded_and_deleted(pool: PgPool) {
    setup(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    denkeeper_db::client_settings::save_general_settings(&pool, &json!({"backupFolder": root}))
        .await
        .unwrap();
    std::fs::create_dir_all(format!("{root}/manual")).unwrap();
    let name = "sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip";
    std::fs::write(format!("{root}/manual/{name}"), b"zip bytes").unwrap();
    std::fs::write(format!("{root}/manual/secret.txt"), b"not a backup").unwrap();
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/system/backup", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        html::has_link(&page.body, &format!("/backup/manual/{name}")),
        "{}",
        page.body
    );
    let download = signed_in(
        &app,
        "GET",
        &format!("/backup/manual/{name}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(download.status, StatusCode::OK);
    assert_eq!(download.body, "zip bytes");
    // Only listed backups are served.
    let other = signed_in(&app, "GET", "/backup/manual/secret.txt", &cookie, None).await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    let anonymous = app
        .clone()
        .oneshot(
            Request::get(format!("/backup/manual/{name}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(anonymous.status(), StatusCode::OK);

    let listed = api_json(&app, "/api/v5/system/backup").await;
    let id = listed[0]["id"].as_i64().unwrap();
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/system/backup/{id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::SEE_OTHER, "{}", deleted.body);
    assert!(
        !std::path::Path::new(&format!("{root}/manual/{name}")).exists(),
        "deleting a backup removes its file from disk"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn backups_are_restored_after_asking(pool: PgPool) {
    use std::io::Write as _;
    setup(&pool).await;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    denkeeper_db::client_settings::save_general_settings(&pool, &json!({"backupFolder": root}))
        .await
        .unwrap();
    std::fs::create_dir_all(format!("{root}/manual")).unwrap();
    let good = "sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip";
    let mut zip =
        zip::ZipWriter::new(std::fs::File::create(format!("{root}/manual/{good}")).unwrap());
    zip.start_file("denkeeper.toml", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"[server]\n").unwrap();
    zip.finish().unwrap();
    let bad = "sonarr_backup_v5.0.0.0_2026.12.13_02.30.00.zip";
    std::fs::write(format!("{root}/manual/{bad}"), b"not a zip").unwrap();
    // The app's own folders, so the staged dump can be looked for.
    let own = tempfile::tempdir().unwrap();
    let folders = Folders::under(own.path());
    let app = test_app(&pool, "", None, UiState::new(pool.clone()), None, None)
        .with_folders(folders.clone())
        .router();
    let cookie = sign_in(&app, false).await;
    let listed = api_json(&app, "/api/v5/system/backup").await;
    let id_of = |name: &str| {
        listed
            .as_array()
            .unwrap()
            .iter()
            .find(|backup| backup["name"] == name)
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };

    let page = signed_in(&app, "GET", "/system/backup", &cookie, None).await;
    assert!(
        page.body
            .contains(&format!("/system/backup/{}/restore", id_of(good))),
        "the backups page offers to restore the good backup: {}",
        page.body
    );
    let confirm = signed_in(
        &app,
        "GET",
        &format!("/system/backup/{}/restore", id_of(good)),
        &cookie,
        None,
    )
    .await;
    assert_eq!(confirm.status, StatusCode::OK);
    assert!(
        confirm
            .body
            .contains(&format!("Restore <strong>{good}</strong>?")),
        "the confirmation names the backup to restore: {}",
        confirm.body
    );

    let refused = signed_in(
        &app,
        "POST",
        &format!("/system/backup/{}/restore", id_of(bad)),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains("Not a Denkeeper backup"),
        "{}",
        refused.body
    );

    // Only a config file, and the server runs without one: nothing to
    // restore, so no restart.
    let nothing = signed_in(
        &app,
        "POST",
        &format!("/system/backup/{}/restore", id_of(good)),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(nothing.status, StatusCode::BAD_REQUEST, "{}", nothing.body);
    assert!(
        nothing
            .body
            .contains("Unable to restore database file from backup"),
        "{}",
        nothing.body
    );
    assert!(
        !nothing.body.contains("Denkeeper is restarting"),
        "{}",
        nothing.body
    );

    // A backup with a dump is staged for the next start, in the app's
    // temporary staging folder (never the working directory), with
    // stand-ins for PostgreSQL's programs. Those are kept: the restore's
    // programs are set once per test binary.
    let kept = tempfile::tempdir().unwrap().keep();
    let programs = kept.join("programs");
    std::fs::create_dir_all(&programs).unwrap();
    let ok = programs.join("ok");
    stand_in_program(
        &ok,
        "#!/bin/sh\n\
         [ \"$1\" = --version ] && echo 'pg_restore (PostgreSQL) 19.0'\n\
         [ \"$1\" = --list ] && echo '; Archive created at 2026-12-14 11:00:00 UTC'\n\
         exit 0\n",
    );
    let ok = ok.display().to_string();
    denkeeper_server::backup_restore::record(
        &denkeeper_server::config::BackupConfig {
            pg_restore_command: ok.clone(),
            psql_command: ok,
            ..denkeeper_server::config::BackupConfig::default()
        },
        None,
    );
    let with_dump = "sonarr_backup_v5.0.0.0_2026.12.15_02.30.00.zip";
    let mut zip =
        zip::ZipWriter::new(std::fs::File::create(format!("{root}/manual/{with_dump}")).unwrap());
    zip.start_file(
        denkeeper_server::backup::DUMP_NAME,
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(b"PGDMP").unwrap();
    zip.finish().unwrap();
    let listed = api_json(&app, "/api/v5/system/backup").await;
    let id = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|backup| backup["name"] == with_dump)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let restored = signed_in(
        &app,
        "POST",
        &format!("/system/backup/{id}/restore"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert!(
        restored.body.contains("Denkeeper is restarting"),
        "{}",
        restored.body
    );
    assert!(
        restored
            .body
            .contains("the database is loaded from it as Denkeeper starts again"),
        "{}",
        restored.body
    );
    let staging = folders.restore_staging();
    assert!(
        staging.starts_with(std::env::temp_dir()),
        "staged in a temporary folder: {staging:?}"
    );
    assert_eq!(
        std::fs::read(staging.join(denkeeper_server::backup::DUMP_NAME)).unwrap(),
        b"PGDMP",
        "the dump waits for the next start"
    );
}

/// A recycle bin the settings can't read (D212) shows as unknown, never as
/// its placeholder or as "no bin" (which would mean deletes are final).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_recycle_bin_page_says_an_unreadable_bin_is_unknown(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    denkeeper_db::client_settings::save_media_management_settings(&pool, &json!({"recycleBin": 5}))
        .await
        .unwrap();
    let page = signed_in(&app, "GET", "/system/recyclebin", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("Recycle bin unknown")
            && !page.body.contains("No recycle bin")
            && !page.body.contains("media management settings unreadable)"),
        "{}",
        page.body
    );
}

/// System > Recycle Bin (D191): a series' file restored to its folder,
/// another deleted, the rest emptied.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_recycle_bin_page_restores_deletes_and_empties(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().join("tv");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/system/recyclebin", &cookie, None).await;
    assert!(page.body.contains("No recycle bin"), "{}", page.body);
    // Without a bin a restore is refused, never read against the working
    // folder; and only fixed texts show, never a link's own words (D192).
    let refused = signed_in(
        &app,
        "POST",
        "/system/recyclebin/restore",
        &cookie,
        Some("path=Show%2Fx.mkv"),
    )
    .await;
    assert_eq!(
        refused.location.as_deref(),
        Some("/system/recyclebin?error=no-bin"),
        "{}",
        refused.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/system/recyclebin?error=no-bin",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("No recycle bin is set"), "{}", page.body);
    let page = signed_in(
        &app,
        "GET",
        "/system/recyclebin?error=Visit+evil.example",
        &cookie,
        None,
    )
    .await;
    assert!(!page.body.contains("evil.example"), "{}", page.body);

    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    let series_path = api_json(&app, "/api/v5/series").await[0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let folder = std::path::Path::new(&series_path)
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let bin = disk.path().join("bin");
    std::fs::create_dir_all(bin.join(&folder).join("Season 1")).unwrap();
    std::fs::create_dir_all(bin.join("Gone Show")).unwrap();
    let kept = format!("{folder}/Season 1/Possible Agents - S01E01.mkv");
    let dropped = format!("{folder}/Season 1/Possible Agents - S01E02.mkv");
    std::fs::write(bin.join(&kept), b"one").unwrap();
    std::fs::write(bin.join(&dropped), b"two").unwrap();
    std::fs::write(bin.join("Gone Show/old.mkv"), b"old").unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"recycleBin": bin.to_str().unwrap()}),
    )
    .await
    .unwrap();

    let page = signed_in(&app, "GET", "/system/recyclebin", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("Possible Agents - S01E01.mkv")
            && page.body.contains("Gone Show/old.mkv")
            && page.body.contains(&format!(
                "Restores to {series_path}/Season 1/Possible Agents - S01E01.mkv"
            )),
        "{}",
        page.body
    );
    let encode =
        |text: &str| -> String { form_urlencoded::byte_serialize(text.as_bytes()).collect() };

    let restored = signed_in(
        &app,
        "POST",
        "/system/recyclebin/restore",
        &cookie,
        Some(&format!("path={}", encode(&kept))),
    )
    .await;
    assert_eq!(
        restored.location.as_deref(),
        Some("/system/recyclebin?done=restored"),
        "{}",
        restored.body
    );
    let back = std::path::Path::new(&series_path).join("Season 1/Possible Agents - S01E01.mkv");
    assert_eq!(std::fs::read(&back).unwrap(), b"one");
    let commands = api_json(&app, "/api/v5/command").await;
    assert!(
        commands
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command["name"] == "RescanSeries"),
        "{commands}"
    );
    // A deleted item's folder can't be restored; a path out of the bin is refused.
    let refused = signed_in(
        &app,
        "POST",
        "/system/recyclebin/restore",
        &cookie,
        Some(&format!("path={}", encode("Gone Show/old.mkv"))),
    )
    .await;
    assert!(
        refused.location.as_deref().unwrap().contains("error="),
        "{:?}",
        refused.location
    );
    let outside = signed_in(
        &app,
        "POST",
        "/system/recyclebin/delete",
        &cookie,
        Some(&format!("path={}", encode("../tv"))),
    )
    .await;
    assert!(
        outside.location.as_deref().unwrap().contains("error="),
        "a delete outside the recycle bin is refused: {:?}",
        outside.location
    );
    assert!(
        std::path::Path::new(&root).is_dir(),
        "a refused delete leaves the folder outside the bin alone"
    );

    let deleted = signed_in(
        &app,
        "POST",
        "/system/recyclebin/delete",
        &cookie,
        Some(&format!("path={}", encode(&dropped))),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/system/recyclebin?done=deleted")
    );
    assert!(
        !bin.join(&dropped).exists(),
        "deleting an item removes it from the recycle bin"
    );

    let emptied = signed_in(&app, "POST", "/system/recyclebin/empty", &cookie, Some("")).await;
    assert_eq!(
        emptied.location.as_deref(),
        Some("/system/recyclebin?done=emptied&count=1")
    );
    let page = signed_in(
        &app,
        "GET",
        "/system/recyclebin?done=emptied&count=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Removed 1 file(s)") && page.body.contains("The recycle bin is empty"),
        "{}",
        page.body
    );
}

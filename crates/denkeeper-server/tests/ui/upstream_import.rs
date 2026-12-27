//! The import page: Sonarr's, Radarr's and Lidarr's imports queued,
//! their progress and reports.

use axum::http::StatusCode;
use denkeeper_db::sqlx::PgPool;
use denkeeper_test_support::html;
use denkeeper_test_support::page::sign_in;
use serde_json::Value;

use crate::{app, setup, signed_in};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_import_page_queues_an_import_and_shows_its_report(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/settings/import", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains("Dry Run") && page.body.contains("/var/lib/sonarr/sonarr.db"),
        "the import page offers a dry run and shows the default database path: {}",
        page.body
    );
    for (value, label, selected) in [
        ("sonarr", "Sonarr (sonarr.db)", true),
        ("radarr", "Radarr (radarr.db)", false),
        ("lidarr", "Lidarr (lidarr.db)", false),
    ] {
        assert!(
            html::option(&page.body, "program", value)
                .is_some_and(|choice| choice.label == label && choice.selected == selected),
            "{value}\n{}",
            page.body
        );
    }
    let index = signed_in(&app, "GET", "/settings", &cookie, None).await;
    assert!(
        index.body.contains("/settings/import")
            && index.body.contains("a Sonarr, Radarr or Lidarr database"),
        "listed in Settings once"
    );
    assert!(
        !index.body.contains("/settings/movies/import"),
        "Settings has no separate movie import entry: {}",
        index.body
    );

    let relative = signed_in(
        &app,
        "POST",
        "/settings/import",
        &cookie,
        Some("program=sonarr&path=sonarr.db&action=dryRun"),
    )
    .await;
    assert_eq!(relative.status, StatusCode::BAD_REQUEST);
    assert!(
        relative.body.contains("full path to sonarr.db"),
        "{}",
        relative.body
    );

    let queued = signed_in(
        &app,
        "POST",
        "/settings/import",
        &cookie,
        Some("program=sonarr&path=%2Fsrv%2Fsonarr%2Fsonarr.db&action=dryRun"),
    )
    .await;
    assert_eq!(queued.status, StatusCode::SEE_OTHER, "{}", queued.body);
    let location = queued.location.clone().unwrap();
    let id: i32 = location
        .strip_prefix("/settings/import?command=")
        .unwrap()
        .parse()
        .unwrap();
    let body: Value =
        sqlx::query_scalar("SELECT body FROM commands WHERE id = $1 AND name = 'ImportSonarr'")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(body["path"], "/srv/sonarr/sonarr.db");
    assert_eq!(body["dryRun"], true);

    let waiting = signed_in(&app, "GET", &location, &cookie, None).await;
    assert!(
        waiting.body.contains(r#"data-live="imports""#),
        "{}",
        waiting.body
    );
    assert!(
        waiting.body.contains("Dry run from Sonarr: queued"),
        "{}",
        waiting.body
    );
    assert_eq!(
        html::input_value(&waiting.body, "path").as_deref(),
        Some("/srv/sonarr/sonarr.db"),
        "the path is kept"
    );

    // One that ended before its run started: why, escaped.
    sqlx::query(
        "UPDATE commands SET status = 'failed', result = 'unsuccessful',
                started_at = now(), ended_at = now(),
                exception = 'Importing from Sonarr failed: <b>' WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let failed = signed_in(&app, "GET", &location, &cookie, None).await;
    assert!(
        failed.body.contains("Dry run from Sonarr: failed"),
        "{}",
        failed.body
    );
    assert!(
        failed
            .body
            .contains("Importing from Sonarr failed: &#60;b&#62;"),
        "the reason is escaped: {}",
        failed.body
    );

    // An import, not a dry run.
    let import = signed_in(
        &app,
        "POST",
        "/settings/import",
        &cookie,
        Some("program=sonarr&path=%2Fsrv%2Fsonarr.db&action=import"),
    )
    .await;
    let id: i32 = import
        .location
        .unwrap()
        .rsplit('=')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let dry_run: Value = sqlx::query_scalar("SELECT body -> 'dryRun' FROM commands WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(dry_run, false);
}

/// Radarr and Lidarr databases are imported from the same page, each by
/// its own command; their old pages lead there.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_import_page_queues_radarrs_and_lidarrs_commands(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    for (program, command, file, needs) in [
        ("radarr", "ImportRadarr", "radarr.db", "a TMDB key"),
        (
            "lidarr",
            "ImportLidarr",
            "lidarr.db",
            "MusicBrainz reachable from here",
        ),
    ] {
        let page = signed_in(
            &app,
            "GET",
            &format!("/settings/import?program={program}"),
            &cookie,
            None,
        )
        .await;
        assert_eq!(page.status, StatusCode::OK, "{}", page.body);
        assert!(
            html::selected_option(&page.body, "program").is_some_and(|(value, _)| value == program)
                && page.body.contains(&format!("/var/lib/{program}/{file}"))
                && page.body.contains(needs),
            "{}",
            page.body
        );
        let relative = signed_in(
            &app,
            "POST",
            "/settings/import",
            &cookie,
            Some(&format!("program={program}&path={file}&action=dryRun")),
        )
        .await;
        assert_eq!(relative.status, StatusCode::BAD_REQUEST);
        assert!(
            relative.body.contains(&format!("full path to {file}")),
            "{}",
            relative.body
        );
        let queued = signed_in(
            &app,
            "POST",
            "/settings/import",
            &cookie,
            Some(&format!(
                "program={program}&path=%2Fsrv%2F{program}%2F{file}&action=dryRun"
            )),
        )
        .await;
        assert_eq!(queued.status, StatusCode::SEE_OTHER, "{}", queued.body);
        let location = queued.location.clone().unwrap();
        let id: i32 = location
            .strip_prefix("/settings/import?command=")
            .unwrap()
            .parse()
            .unwrap();
        let body: Value =
            sqlx::query_scalar("SELECT body FROM commands WHERE id = $1 AND name = $2")
                .bind(id)
                .bind(command)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(body["path"], format!("/srv/{program}/{file}"));
        assert_eq!(body["dryRun"], true);
        let waiting = signed_in(&app, "GET", &location, &cookie, None).await;
        let app_name = if program == "radarr" {
            "Radarr"
        } else {
            "Lidarr"
        };
        assert!(
            waiting
                .body
                .contains(&format!("Dry run from {app_name}: queued")),
            "{}",
            waiting.body
        );
        assert!(
            html::selected_option(&waiting.body, "program")
                .is_some_and(|(value, _)| value == program),
            "the command's program is chosen"
        );
    }

    for (old, program) in [
        ("/settings/movies/import", "radarr"),
        ("/settings/music/import", "lidarr"),
    ] {
        let moved = signed_in(&app, "GET", &format!("{old}?command=7"), &cookie, None).await;
        assert_eq!(moved.status, StatusCode::SEE_OTHER);
        assert_eq!(
            moved.location.as_deref(),
            Some(format!("/settings/import?program={program}&command=7").as_str())
        );
    }
}

/// A run's progress (D194, 22f): the library's count and bar, what's
/// being added, the problems so far (escaped), a warning once nothing
/// has moved for a while, and Continue when nothing adds its library.
/// A finished run stops ticking and is listed among the recent ones.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_import_page_shows_a_runs_progress(pool: PgPool) {
    setup(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let run: i32 = sqlx::query_scalar(
        "INSERT INTO import_runs (program, dry_run, path, stage, current, report, updated_at)
         VALUES ('sonarr', false, '/srv/sonarr.db', 'library', 'Adding 4 in the background',
                 'Tags: 2 to create', now() - interval '10 minutes')
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO import_items (run_id, position, title, payload, status, outcome, updated_at)
         VALUES ($1, 0, 'First', '{}', 'done', 'First added', now() - interval '10 minutes'),
                ($1, 1, 'Second', '{}', 'failed', 'FAILED Second: TMDB <b>down</b>',
                 now() - interval '10 minutes'),
                ($1, 2, 'Third', '{\"a\": 1}', 'working', NULL, now() - interval '10 minutes'),
                ($1, 3, 'Fourth', '{\"a\": 1}', 'pending', NULL, now() - interval '10 minutes')",
    )
    .bind(run)
    .execute(&pool)
    .await
    .unwrap();
    let here = format!("/settings/import?run={run}");

    let page = signed_in(&app, "GET", &here, &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for part in [
        "Import from Sonarr: Adding the library in the background",
        r#"data-live="imports" data-live-every="20""#,
        "2 of 4 series (50%)",
        r#"style="width: 50%""#,
        "1 failed so far",
        "Adding now: Third",
        "FAILED Second: TMDB &#60;b&#62;down&#60;/b&#62;",
        "Nothing has moved for 10 min",
        r#"value="continue""#,
        "Tags: 2 to create",
        "Recent imports",
    ] {
        assert!(page.body.contains(part), "{part}\n{}", page.body);
    }

    // Continue queues the library again; while it's queued, no Continue.
    let resumed = signed_in(
        &app,
        "POST",
        "/settings/import",
        &cookie,
        Some(&format!("action=continue&run={run}")),
    )
    .await;
    assert_eq!(resumed.status, StatusCode::SEE_OTHER, "{}", resumed.body);
    assert_eq!(resumed.location.as_deref(), Some(here.as_str()));
    let queued: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name = 'ImportLibrary'
           AND body = jsonb_build_object('runId', $1::integer) AND status = 'queued'",
    )
    .bind(run)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued, 1);
    let page = signed_in(&app, "GET", &here, &cookie, None).await;
    assert!(!page.body.contains(r#"value="continue""#), "{}", page.body);

    // Moving again: no warning.
    sqlx::query("UPDATE import_items SET updated_at = now() WHERE run_id = $1 AND position = 2")
        .bind(run)
        .execute(&pool)
        .await
        .unwrap();
    let page = signed_in(&app, "GET", &here, &cookie, None).await;
    assert!(!page.body.contains("Nothing has moved"), "{}", page.body);

    // Done: still live, no longer ticking.
    sqlx::query(
        "UPDATE import_runs SET stage = 'done', current = NULL, finished_at = now() WHERE id = $1",
    )
    .bind(run)
    .execute(&pool)
    .await
    .unwrap();
    let page = signed_in(&app, "GET", &here, &cookie, None).await;
    assert!(
        page.body.contains("Import from Sonarr: Done"),
        "{}",
        page.body
    );
    assert!(
        page.body.contains(r#"data-live="imports""#),
        "the finished import page stays live for the imports channel: {}",
        page.body
    );
    assert!(!page.body.contains("data-live-every"), "{}", page.body);
    assert!(
        html::has_link(&page.body, &format!("/settings/import?run={run}")),
        "{}",
        page.body
    );
}

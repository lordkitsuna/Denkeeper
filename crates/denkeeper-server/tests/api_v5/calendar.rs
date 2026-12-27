//! The calendar and its iCalendar feed, and the system reads.

use axum::body::{self, Body};
use axum::http::{Request, StatusCode, header};
use denkeeper_test_support::app::KEY;
use denkeeper_test_support::spec::Spec;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::SPEC;
use crate::common::{app, library_with_show, send};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn system_and_calendar_reads_match_the_spec(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());

    let status = send(&app, "GET", "/api/v5/system/status", None).await;
    assert_eq!(status.status, StatusCode::OK);
    spec.check("get", "/api/v5/system/status", status.status, &status.body);
    assert_eq!(status.body["appName"], "Sonarr");
    assert_eq!(status.body["databaseType"], "postgreSQL");
    assert_eq!(status.body["authentication"], "forms");
    assert!(
        status.body["migrationVersion"].as_i64().unwrap() >= 16,
        "the status reports the applied migrations: {}",
        status.body
    );
    assert!(
        status.body["databaseVersion"]
            .as_str()
            .unwrap()
            .starts_with("19"),
        "{}",
        status.body
    );

    denkeeper_db::commands::ensure_scheduled_task(&pool, "RssSync", 15)
        .await
        .unwrap();
    sqlx::query("UPDATE scheduled_tasks SET last_start = '2026-01-01T00:00:00Z', last_execution = '2026-01-01T00:00:02.5Z'")
        .execute(&pool)
        .await
        .unwrap();
    let tasks = send(&app, "GET", "/api/v5/system/task", None).await;
    spec.check("get", "/api/v5/system/task", tasks.status, &tasks.body);
    let rss = &tasks.body[0];
    assert_eq!(
        (
            rss["name"].clone(),
            rss["taskName"].clone(),
            rss["interval"].clone()
        ),
        (json!("Rss Sync"), json!("RssSync"), json!(15))
    );
    assert_eq!(rss["lastDuration"], "00:00:02.5000000");
    assert_eq!(rss["nextExecution"], "2026-01-01T00:15:02.500Z");
    let one = send(
        &app,
        "GET",
        &format!("/api/v5/system/task/{}", rss["id"]),
        None,
    )
    .await;
    assert_eq!(one.body["taskName"], "RssSync");
    assert_eq!(
        send(&app, "GET", "/api/v5/system/task/999", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // January 2003: the special and S01E01 to E03 (see `tmdb_episode`).
    let calendar = send(
        &app,
        "GET",
        "/api/v5/calendar?start=2003-01-01&end=2003-01-31&includeSubresources=series",
        None,
    )
    .await;
    assert_eq!(calendar.status, StatusCode::OK);
    spec.check("get", "/api/v5/calendar", calendar.status, &calendar.body);
    let numbers: Vec<(i64, i64)> = calendar
        .body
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
    assert_eq!(
        numbers,
        [(0, 1), (1, 1), (1, 2), (1, 3)],
        "{}",
        calendar.body
    );
    assert_eq!(calendar.body[0]["series"]["title"], "Possible Agents");
    let no_specials = send(
        &app,
        "GET",
        "/api/v5/calendar?start=2003-01-01&end=2003-01-31&includeSpecials=false",
        None,
    )
    .await;
    assert_eq!(no_specials.body.as_array().unwrap().len(), 3);
    sqlx::query("UPDATE series SET monitored = false WHERE id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let monitored_only = send(
        &app,
        "GET",
        "/api/v5/calendar?start=2003-01-01&end=2003-01-31",
        None,
    )
    .await;
    assert_eq!(monitored_only.body, json!([]));
    let all = send(
        &app,
        "GET",
        "/api/v5/calendar?start=2003-01-01&end=2003-01-31&includeUnmonitored=true",
        None,
    )
    .await;
    assert_eq!(all.body.as_array().unwrap().len(), 4);
    let bad = send(&app, "GET", "/api/v5/calendar?start=yesterday", None).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let one = send(
        &app,
        "GET",
        &format!("/api/v5/calendar/{}", show.first),
        None,
    )
    .await;
    spec.check("get", "/api/v5/calendar/{id}", one.status, &one.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn calendar_feed_is_icalendar_behind_the_api_key(pool: PgPool) {
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let today = chrono::Utc::now().date_naive();
    let at = chrono::Utc::now() + chrono::TimeDelta::hours(1);
    // S01E01 (with a file) aired yesterday; S01E02 airs in an hour; S01E03
    // has a date only; a special airs tomorrow.
    for (season, number, date, time) in [
        (1, 1, today - chrono::TimeDelta::days(1), None),
        (1, 2, at.date_naive(), Some(at)),
        (1, 3, today + chrono::TimeDelta::days(2), None),
        (0, 1, today + chrono::TimeDelta::days(1), None),
    ] {
        sqlx::query(
            "UPDATE episodes SET air_date = $3, air_date_utc = $4, monitored = true
             WHERE series_id = $5 AND display_season_number = $1 AND display_episode_number = $2",
        )
        .bind(season)
        .bind(number)
        .bind(date)
        .bind(time)
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE series SET monitored = true, network = 'Net, Inc'")
        .execute(&pool)
        .await
        .unwrap();
    let feed = |query: &str| {
        let app = app.clone();
        let uri = format!("/feed/v5/calendar/Sonarr.ics?apikey={KEY}{query}");
        async move {
            let response = app
                .oneshot(Request::get(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let kind = response.headers()[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .to_owned();
            let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
            (status, kind, String::from_utf8(bytes.to_vec()).unwrap())
        }
    };
    let (status, kind, text) = feed("").await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert!(kind.starts_with("text/calendar"), "{kind}");
    let unfolded = text.replace("\r\n ", "");
    assert!(
        unfolded.contains("X-WR-CALNAME:Sonarr TV Schedule\r\n"),
        "{text}"
    );
    assert_eq!(unfolded.matches("BEGIN:VEVENT").count(), 4, "{text}");
    assert!(
        unfolded.contains("SUMMARY:Possible Agents - 1x02 - "),
        "{text}"
    );
    assert!(
        unfolded.contains(&format!("DTSTART:{}\r\n", at.format("%Y%m%dT%H%M%SZ"))),
        "a time: {text}"
    );
    assert!(
        unfolded.contains(&format!(
            "DTSTART;VALUE=DATE:{}\r\n",
            (today + chrono::TimeDelta::days(2)).format("%Y%m%d")
        )),
        "a date only: an all-day event: {text}"
    );
    assert!(unfolded.contains("CATEGORIES:Net\\, Inc\r\n"), "{text}");
    assert!(
        unfolded.contains("STATUS:CONFIRMED"),
        "S01E01 has a file: {text}"
    );

    let (_, _, premieres) = feed("&premieresOnly=true&includeSpecials=false").await;
    assert_eq!(premieres.matches("BEGIN:VEVENT").count(), 1, "{premieres}");
    let (_, _, tagged) = feed("&tags=nosuchtag").await;
    assert_eq!(tagged.matches("BEGIN:VEVENT").count(), 0, "{tagged}");
    // D182: days past chrono's dates are refused, not a panic.
    for days in ["&pastDays=999999999", "&futureDays=999999999"] {
        let (status, _, _) = feed(days).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{days}");
    }

    let refused = app
        .clone()
        .oneshot(
            Request::get("/feed/v5/calendar/sonarr.ics")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
}

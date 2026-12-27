//! The wanted lists.

use axum::http::StatusCode;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{app, library_with_show, send};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn wanted_lists_match_the_spec(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());

    // Missing: aired, monitored, without a file; oldest first. E01 has the
    // fixture's file; the special airs with S01E01.
    let missing = send(
        &app,
        "GET",
        "/api/v5/wanted/missing?pageSize=10&includeSubresources=series",
        None,
    )
    .await;
    assert_eq!(missing.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/wanted/missing",
        missing.status,
        &missing.body,
    );
    let numbers = |body: &Value| -> Vec<(i64, i64)> {
        body["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|episode| {
                (
                    episode["seasonNumber"].as_i64().unwrap(),
                    episode["episodeNumber"].as_i64().unwrap(),
                )
            })
            .collect()
    };
    // Air dates: the special and S01E01 to E03 in January 2003 (the
    // special and E01 on the 11th), season 2 in February.
    assert_eq!(
        numbers(&missing.body),
        [(0, 1), (1, 2), (1, 3), (2, 1), (2, 2)],
        "E01 has a file; oldest first: {}",
        missing.body
    );
    assert_eq!(missing.body["totalRecords"], 5);
    assert_eq!(
        missing.body["records"][0]["series"]["title"],
        "Possible Agents"
    );
    assert_eq!(missing.body["sortKey"], "episodes.airDateUtc");
    let no_specials = send(
        &app,
        "GET",
        "/api/v5/wanted/missing?includeSpecials=false",
        None,
    )
    .await;
    assert!(
        numbers(&no_specials.body)
            .iter()
            .all(|(season, _)| *season > 0),
        "without specials no season 0 episode is listed: {}",
        no_specials.body
    );
    let paged = send(
        &app,
        "GET",
        "/api/v5/wanted/missing?pageSize=1&page=2&sortDirection=descending",
        None,
    )
    .await;
    assert_eq!(numbers(&paged.body), [(2, 1)], "newest first, second page");
    assert_eq!(paged.body["totalRecords"], missing.body["totalRecords"]);
    assert!(
        paged.body["records"][0].get("series").is_none(),
        "series only when asked"
    );

    let past_the_end = send(
        &app,
        "GET",
        "/api/v5/wanted/missing?pageSize=10&page=9",
        None,
    )
    .await;
    assert_eq!(numbers(&past_the_end.body), []);
    assert_eq!(
        past_the_end.body["totalRecords"], missing.body["totalRecords"],
        "a page past the end still reports the total"
    );
    for key in ["episodes.lastSearchTime", "series.sortTitle"] {
        let sorted = send(
            &app,
            "GET",
            &format!("/api/v5/wanted/missing?sortKey={key}&sortDirection=descending"),
            None,
        )
        .await;
        assert_eq!(sorted.body["sortKey"], key);
        assert_eq!(sorted.body["totalRecords"], missing.body["totalRecords"]);
    }
    // One series, no searches yet: both orders fall back to newest first
    // (by air time, then id).
    let by_title = send(
        &app,
        "GET",
        "/api/v5/wanted/missing?sortKey=series.sortTitle&sortDirection=descending",
        None,
    )
    .await;
    assert_eq!(
        numbers(&by_title.body),
        [(2, 2), (2, 1), (1, 3), (1, 2), (0, 1)]
    );

    // Unmonitoring the series moves its episodes to `monitored=false`.
    sqlx::query("UPDATE series SET monitored = false WHERE id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    let now_missing = send(&app, "GET", "/api/v5/wanted/missing", None).await;
    assert_eq!(now_missing.body["totalRecords"], 0);
    let unmonitored = send(&app, "GET", "/api/v5/wanted/missing?monitored=false", None).await;
    assert_eq!(
        unmonitored.body["totalRecords"],
        missing.body["totalRecords"]
    );
    sqlx::query("UPDATE series SET monitored = true WHERE id = $1")
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();

    // Cutoff unmet: E01's HDTV-720p under a Bluray-1080p cutoff.
    let empty = send(&app, "GET", "/api/v5/wanted/cutoff", None).await;
    assert_eq!(
        empty.body["totalRecords"], 0,
        "an unreadable quality isn't listed"
    );
    sqlx::query("UPDATE episode_files SET quality = $2 WHERE id = $1")
        .bind(show.file)
        .bind(json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let cutoff = send(
        &app,
        "GET",
        "/api/v5/wanted/cutoff?includeSubresources=series",
        None,
    )
    .await;
    assert_eq!(cutoff.status, StatusCode::OK);
    spec.check("get", "/api/v5/wanted/cutoff", cutoff.status, &cutoff.body);
    assert_eq!(numbers(&cutoff.body), [(1, 1)], "{}", cutoff.body);
    assert_eq!(cutoff.body["records"][0]["hasFile"], true);
    let cutoff_past_the_end = send(&app, "GET", "/api/v5/wanted/cutoff?page=5", None).await;
    assert_eq!(numbers(&cutoff_past_the_end.body), []);
    assert_eq!(cutoff_past_the_end.body["totalRecords"], 1);
    let other_quality = send(&app, "GET", "/api/v5/wanted/cutoff?quality=3", None).await;
    assert_eq!(other_quality.body["totalRecords"], 0);
    sqlx::query("UPDATE quality_profiles SET cutoff = 4 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let met = send(&app, "GET", "/api/v5/wanted/cutoff", None).await;
    assert_eq!(met.body["totalRecords"], 0, "at the cutoff is met");

    let one = send(
        &app,
        "GET",
        &format!("/api/v5/wanted/missing/{}", show.first),
        None,
    )
    .await;
    assert_eq!(one.status, StatusCode::OK);
    spec.check("get", "/api/v5/wanted/missing/{id}", one.status, &one.body);
    assert_eq!(one.body["id"], show.first);
    let none = send(&app, "GET", "/api/v5/wanted/cutoff/999999", None).await;
    assert_eq!(none.status, StatusCode::NOT_FOUND);
}

/// Upstream's `seriesTags` keeps the series carrying any of the tags
/// (`EpisodeRepository.BuildSeriesTagsWhereClause`), on both lists.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn wanted_lists_filter_by_series_tags(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let tagged: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('kept') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let other: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ('other') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO series_tags (series_id, tag_id) VALUES ($1, $2)")
        .bind(show.series)
        .bind(tagged)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE episode_files SET quality = $2 WHERE id = $1")
        .bind(show.file)
        .bind(json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let app = app(pool.clone());

    for (list, all) in [("missing", 5), ("cutoff", 1)] {
        let path = format!("/api/v5/wanted/{list}");
        let unfiltered = send(&app, "GET", &path, None).await;
        assert_eq!(
            unfiltered.body["totalRecords"], all,
            "{list} without seriesTags: {}",
            unfiltered.body
        );
        let kept = send(&app, "GET", &format!("{path}?seriesTags={tagged}"), None).await;
        assert_eq!(kept.status, StatusCode::OK, "{list}: {}", kept.body);
        spec.check("get", &path, kept.status, &kept.body);
        assert_eq!(
            kept.body["totalRecords"], all,
            "{list}: the series carries the tag: {}",
            kept.body
        );
        let either = send(
            &app,
            "GET",
            &format!("{path}?seriesTags={other}&seriesTags={tagged}"),
            None,
        )
        .await;
        assert_eq!(
            either.body["totalRecords"], all,
            "{list}: any of the tags is enough: {}",
            either.body
        );
        let dropped = send(&app, "GET", &format!("{path}?seriesTags={other}"), None).await;
        assert_eq!(
            dropped.body["totalRecords"], 0,
            "{list}: the series lacks the tag: {}",
            dropped.body
        );
        assert_eq!(
            dropped.body["records"],
            json!([]),
            "{list}: no records without the tag"
        );
    }
}

//! Episodes: reads, monitoring, the season pass and episode files.

use axum::http::StatusCode;
use denkeeper_db::library;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{app, episode_flags, library_with_show, root_folder, send};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn episode_reads_match_the_spec_and_follow_the_display_ordering(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let numbers = |body: &Value| -> Vec<(i64, i64)> {
        body.as_array()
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

    let all = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(all.status, StatusCode::OK);
    spec.check("get", "/api/v5/episode", all.status, &all.body);
    assert_eq!(
        numbers(&all.body),
        vec![(0, 1), (1, 1), (1, 2), (1, 3), (2, 1), (2, 2)]
    );
    let first = &all.body[1];
    assert_eq!(first["id"], show.first);
    assert_eq!(first["hasFile"], true);
    assert_eq!(first["episodeFileId"], show.file);
    assert_eq!(first["airDate"], "2003-01-11");
    assert_eq!(
        first["absoluteEpisodeNumber"], 1,
        "from the absolute ordering"
    );
    assert_eq!(all.body[2]["hasFile"], false);
    assert_eq!(all.body[2]["episodeFileId"], 0);

    let season = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}&seasonNumber=1", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/episode", season.status, &season.body);
    assert_eq!(numbers(&season.body), vec![(1, 1), (1, 2), (1, 3)]);

    let ids = format!(
        "/api/v5/episode?episodeIds={}&episodeIds={}",
        all.body[1]["id"], all.body[4]["id"]
    );
    let by_ids = send(&app, "GET", &ids, None).await;
    spec.check("get", "/api/v5/episode", by_ids.status, &by_ids.body);
    assert_eq!(numbers(&by_ids.body), vec![(1, 1), (2, 1)]);

    let by_file = send(
        &app,
        "GET",
        &format!("/api/v5/episode?episodeFileId={}", show.file),
        None,
    )
    .await;
    spec.check("get", "/api/v5/episode", by_file.status, &by_file.body);
    assert_eq!(by_file.body.as_array().map(Vec::len), Some(1));
    assert_eq!(by_file.body[0]["id"], show.first);

    let nothing = send(&app, "GET", "/api/v5/episode", None).await;
    assert_eq!(nothing.status, StatusCode::BAD_REQUEST);
    // The spec declares this 400 without a body, but upstream throws
    // BadRequestException, which its middleware sends as an ErrorModel
    // (FINDINGS.md); the body follows the runtime.
    assert_eq!(
        nothing.body["message"],
        "seriesId or episodeIds must be provided"
    );

    let one = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    assert_eq!(one.status, StatusCode::OK);
    spec.check("get", "/api/v5/episode/{id}", one.status, &one.body);
    // One episode always carries its images, as upstream (D90).
    let mut without_images = one.body.clone();
    assert_eq!(
        without_images.as_object_mut().unwrap().remove("images"),
        Some(json!([]))
    );
    assert_eq!(&without_images, first);
    let missing = send(&app, "GET", "/api/v5/episode/999999", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // D14: switching the display ordering renumbers the same episodes.
    let mut connection = pool.acquire().await.unwrap();
    let dvd = library::orderings_of(&mut connection, show.series)
        .await
        .unwrap()
        .into_iter()
        .find(|ordering| ordering.kind == "dvd")
        .unwrap();
    assert!(
        library::set_display_ordering(&mut connection, show.series, dvd.id)
            .await
            .unwrap(),
        "the series switches to the DVD ordering"
    );
    let renumbered = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    assert_eq!(
        (
            renumbered.body["seasonNumber"].as_i64(),
            renumbered.body["episodeNumber"].as_i64()
        ),
        (Some(1), Some(2))
    );
    let series = send(
        &app,
        "GET",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    spec.check("get", "/api/v5/series/{id}", series.status, &series.body);
    assert_eq!(series.body["seasonType"], "dvd");
    let after = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(
        after.body.as_array().map(Vec::len),
        Some(5),
        "the DVD order has no special, so it isn't listed (D16)"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn season_pass_sets_flags_and_monitoring(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let series = show.series;
    let flags = |all: &[(i64, i64, bool)]| {
        let mut on: Vec<(i64, i64)> = all
            .iter()
            .filter(|(_, _, monitored)| *monitored)
            .map(|(season, episode, _)| (*season, *episode))
            .collect();
        on.sort_unstable();
        on
    };
    let season_flags = |body: &Value| -> Vec<(i64, bool)> {
        body["seasons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["seasonNumber"].as_i64().unwrap(),
                    s["monitored"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    let before = flags(&episode_flags(&app, series).await);

    // Flags only: episodes keep theirs.
    let reply = send(
        &app,
        "POST",
        "/api/v5/seasonpass",
        Some(json!({"series": [{"id": series, "monitored": false,
                                "seasons": [{"seasonNumber": 2, "monitored": false}]}]})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
    spec.check("post", "/api/v5/seasonpass", reply.status, &reply.body);
    let body = send(&app, "GET", &format!("/api/v5/series/{series}"), None)
        .await
        .body;
    assert_eq!(body["monitored"], false);
    assert!(season_flags(&body).contains(&(2, false)), "{body}");
    assert_eq!(
        flags(&episode_flags(&app, series).await),
        before,
        "episodes untouched"
    );

    // A monitoring choice: only the episode with a file (S01E01).
    let reply = send(
        &app,
        "POST",
        "/api/v5/seasonpass",
        Some(json!({"series": [{"id": series, "monitored": true}],
                    "monitoringOptions": {"monitor": "existing"}})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
    assert_eq!(flags(&episode_flags(&app, series).await), [(1, 1)]);
    let body = send(&app, "GET", &format!("/api/v5/series/{series}"), None)
        .await
        .body;
    assert_eq!(body["monitored"], true);
    assert!(
        season_flags(&body).contains(&(1, true)) && season_flags(&body).contains(&(2, false)),
        "the series lists season 1 monitored and season 2 not: {}",
        body
    );

    // An unknown series changes nothing; a bad choice is refused.
    let reply = send(
        &app,
        "POST",
        "/api/v5/seasonpass",
        Some(json!({"series": [{"id": series}, {"id": 99999}],
                    "monitoringOptions": {"monitor": "none"}})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(
        flags(&episode_flags(&app, series).await),
        [(1, 1)],
        "rolled back"
    );
    let reply = send(
        &app,
        "POST",
        "/api/v5/seasonpass",
        Some(json!({"series": [{"id": series}], "monitoringOptions": {"monitor": "sometimes"}})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);

    // None unmonitors the series and every episode.
    let reply = send(
        &app,
        "POST",
        "/api/v5/seasonpass",
        Some(json!({"series": [{"id": series}], "monitoringOptions": {"monitor": "none"}})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(
        flags(&episode_flags(&app, series).await).is_empty(),
        "monitoring none leaves no episode monitored"
    );
    let body = send(&app, "GET", &format!("/api/v5/series/{series}"), None)
        .await
        .body;
    assert_eq!(body["monitored"], false);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn season_and_episode_monitoring(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let season_uri = format!("/api/v5/series/{}/season", show.series);

    let off = send(
        &app,
        "PUT",
        &season_uri,
        Some(json!({"SeasonNumber": 2, "monitored": false})),
    )
    .await;
    assert_eq!(off.status, StatusCode::OK, "{}", off.body);
    spec.check("put", "/api/v5/series/{id}/season", off.status, &off.body);
    assert_eq!(off.body, json!({"seasonNumber": 2, "monitored": false}));
    assert_eq!(
        episode_flags(&app, show.series).await,
        vec![
            (0, 1, true),
            (1, 1, true),
            (1, 2, true),
            (1, 3, true),
            (2, 1, false),
            (2, 2, false)
        ]
    );

    // One episode back on.
    let episodes = send(
        &app,
        "GET",
        &format!("/api/v5/episode?seriesId={}&seasonNumber=2", show.series),
        None,
    )
    .await;
    let two_one = episodes.body[0]["id"].as_i64().unwrap();
    let on = send(
        &app,
        "PUT",
        &format!("/api/v5/episode/{two_one}"),
        Some(json!({"monitored": true})),
    )
    .await;
    assert_eq!(on.status, StatusCode::OK);
    spec.check("put", "/api/v5/episode/{id}", on.status, &on.body);
    assert_eq!(on.body["monitored"], true);

    // The same season flag again changes nothing, so the episode stays on.
    send(
        &app,
        "PUT",
        &season_uri,
        Some(json!({"seasonNumber": 2, "monitored": false})),
    )
    .await;
    assert_eq!(episode_flags(&app, show.series).await[4], (2, 1, true));

    // Many at once.
    let ids = json!([episodes.body[0]["id"], episodes.body[1]["id"]]);
    let both = send(
        &app,
        "PUT",
        "/api/v5/episode/monitor",
        Some(json!({"episodeIds": ids, "monitored": true})),
    )
    .await;
    assert_eq!(both.status, StatusCode::OK);
    spec.check("put", "/api/v5/episode/monitor", both.status, &both.body);
    assert_eq!(both.body.as_array().map(Vec::len), Some(2));
    assert!(
        both.body
            .as_array()
            .unwrap()
            .iter()
            .all(|episode| episode["monitored"] == true),
        "both episodes come back monitored: {}",
        both.body
    );
    let none = send(
        &app,
        "PUT",
        "/api/v5/episode/monitor",
        Some(json!({"episodeIds": [], "monitored": true})),
    )
    .await;
    assert_eq!(none.body, json!([]));

    let no_season = send(
        &app,
        "PUT",
        &season_uri,
        Some(json!({"seasonNumber": 9, "monitored": true})),
    )
    .await;
    assert_eq!(no_season.status, StatusCode::NOT_FOUND);
    spec.check(
        "put",
        "/api/v5/series/{id}/season",
        no_season.status,
        &no_season.body,
    );
    let no_episode = send(
        &app,
        "PUT",
        "/api/v5/episode/999999",
        Some(json!({"monitored": true})),
    )
    .await;
    assert_eq!(no_episode.status, StatusCode::NOT_FOUND);
}

/// D50: `/api/v5/episodefile` lists, edits and deletes files.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn episode_files_are_listed_edited_and_deleted(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let (_disk, root) = root_folder(&app).await;
    let series_path = format!("{root}/Possible Agents");
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(&series_path)
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();

    let neither = send(&app, "GET", "/api/v5/episodefile", None).await;
    assert_eq!(neither.status, StatusCode::BAD_REQUEST);
    let by_series = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(by_series.status, StatusCode::OK, "{}", by_series.body);
    spec.check(
        "get",
        "/api/v5/episodefile",
        by_series.status,
        &by_series.body,
    );
    let file = &by_series.body[0];
    assert_eq!(file["id"], show.file);
    assert_eq!(file["seasonNumber"], 1);
    assert_eq!(file["relativePath"], "Season 1/s01e01.mkv");
    assert_eq!(file["path"], format!("{series_path}/Season 1/s01e01.mkv"));
    assert_eq!(file["releaseGroup"], "GRP");
    let by_ids = send(
        &app,
        "GET",
        &format!("/api/v5/episodefile?episodeFileIds={}", show.file),
        None,
    )
    .await;
    assert_eq!(by_ids.body, by_series.body);
    let unknown_series = send(&app, "GET", "/api/v5/episodefile?seriesId=999", None).await;
    assert_eq!(unknown_series.status, StatusCode::NOT_FOUND);
    let path = format!("/api/v5/episodefile/{}", show.file);
    let one = send(&app, "GET", &path, None).await;
    spec.check("get", "/api/v5/episodefile/{id}", one.status, &one.body);
    assert_eq!(&one.body, file);
    assert_eq!(
        send(&app, "GET", "/api/v5/episodefile/999", None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // A single PUT sets quality, group and a scene name that is one.
    let quality = json!({"quality": {"id": 4, "name": "HDTV-720p", "source": "television", "resolution": 720},
                         "revision": {"version": 1, "real": 0, "isRepack": false}});
    let mut edit = one.body.clone();
    edit["quality"] = quality.clone();
    edit["releaseGroup"] = json!("NEW");
    edit["sceneName"] = json!("not a scene name");
    let saved = send(&app, "PUT", &path, Some(edit.clone())).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v5/episodefile/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["quality"], quality);
    assert_eq!(saved.body["releaseGroup"], "NEW");
    assert!(saved.body.get("sceneName").is_none(), "{}", saved.body);
    edit["sceneName"] = json!("Possible.Agents.S01E01.720p.HDTV.x264-NEW");
    let scene = send(&app, "PUT", &path, Some(edit)).await;
    assert_eq!(
        scene.body["sceneName"],
        "Possible.Agents.S01E01.720p.HDTV.x264-NEW"
    );

    // Bulk: languages (never Original), flags, release type.
    let bulk = send(
        &app,
        "PUT",
        "/api/v5/episodefile/bulk",
        Some(json!([{
            "id": show.file,
            "languages": [{"id": 1, "name": "English"}, {"id": -2, "name": "Original"}],
            "indexerFlags": 8,
            "releaseType": "SingleEpisode"
        }, {"id": 999}])),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v5/episodefile/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body.as_array().unwrap().len(), 1);
    assert_eq!(
        bulk.body[0]["languages"],
        json!([{"id": 1, "name": "English"}])
    );
    assert_eq!(bulk.body[0]["indexerFlags"], 8);
    assert_eq!(bulk.body[0]["releaseType"], "singleEpisode");

    // Delete: refused while the root folder is empty (an unmounted disk).
    let refused = send(&app, "DELETE", &path, None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    std::fs::create_dir_all(format!("{series_path}/Season 1")).unwrap();
    std::fs::write(format!("{series_path}/Season 1/s01e01.mkv"), b"video").unwrap();
    let deleted = send(&app, "DELETE", &path, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    assert!(
        !std::path::Path::new(&format!("{series_path}/Season 1/s01e01.mkv")).exists(),
        "the file is gone from disk"
    );
    assert_eq!(
        send(&app, "GET", &path, None).await.status,
        StatusCode::NOT_FOUND
    );
    let episode = send(
        &app,
        "GET",
        &format!("/api/v5/episode/{}", show.first),
        None,
    )
    .await;
    assert_eq!(episode.body["hasFile"], false);
    let (event, reason): (String, Value) = sqlx::query_as(
        "SELECT event_type::text, data->'reason' FROM history WHERE episode_id = $1",
    )
    .bind(show.first)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (event.as_str(), reason),
        ("episodeFileDeleted", json!("Manual"))
    );
    let none_left = send(
        &app,
        "DELETE",
        "/api/v5/episodefile/bulk",
        Some(json!({"episodeFileIds": [show.file, 999]})),
    )
    .await;
    assert_eq!(none_left.status, StatusCode::NO_CONTENT);
}

/// A file's quality and languages are checked before they are stored: an
/// unknown quality id, a bare `Quality` or an unknown language is refused
/// and the file keeps what it had (a stored quality that maps to none
/// would read as no file to the judges); a valid quality is stored whole.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn episode_file_edits_refuse_unknown_qualities_and_languages(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let path = format!("/api/v5/episodefile/{}", show.file);
    let before = send(&app, "GET", &path, None).await;
    assert_eq!(before.status, StatusCode::OK, "{}", before.body);

    for quality in [
        json!({"quality": {"id": 9999}}),
        json!({"id": 4, "name": "HDTV-720p", "source": "television", "resolution": 720}),
    ] {
        let mut edit = before.body.clone();
        edit["quality"] = quality.clone();
        let refused = send(&app, "PUT", &path, Some(edit)).await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{quality}: {}",
            refused.body
        );
        assert_eq!(
            refused.body[0]["propertyName"], "Quality",
            "{}",
            refused.body
        );
    }
    let bulk_quality = send(
        &app,
        "PUT",
        "/api/v5/episodefile/bulk",
        Some(json!([{"id": show.file, "quality": {"quality": {"id": 9999}}}])),
    )
    .await;
    assert_eq!(
        bulk_quality.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bulk_quality.body
    );
    let bulk_language = send(
        &app,
        "PUT",
        "/api/v5/episodefile/bulk",
        Some(json!([{"id": show.file, "languages": [{"id": 9999, "name": "Klingon"}]}])),
    )
    .await;
    assert_eq!(
        bulk_language.status,
        StatusCode::BAD_REQUEST,
        "{}",
        bulk_language.body
    );
    assert_eq!(
        bulk_language.body[0]["propertyName"], "Languages",
        "{}",
        bulk_language.body
    );
    let unchanged = send(&app, "GET", &path, None).await;
    assert_eq!(
        unchanged.body, before.body,
        "the refused edits stored nothing"
    );

    // A valid quality sent with only its id is stored as the whole model.
    let mut edit = before.body.clone();
    edit["quality"] = json!({"quality": {"id": 4}, "revision": {"version": 2}});
    let saved = send(&app, "PUT", &path, Some(edit)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v5/episodefile/{id}", saved.status, &saved.body);
    let whole = json!({
        "quality": {"id": 4, "name": "HDTV-720p", "source": "television", "resolution": 720},
        "revision": {"version": 2, "real": 0, "isRepack": false}
    });
    assert_eq!(saved.body["quality"], whole, "{}", saved.body);
    let stored: Value = sqlx::query_scalar("SELECT quality FROM episode_files WHERE id = $1")
        .bind(show.file)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, whole, "the stored quality is the whole model");
}

//! Releases pushed to `/api/v5/release/push`.

use axum::http::StatusCode;
use denkeeper_test_support::spec::Spec;
use serde_json::json;
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{automatic_setup, delay_profile, send};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn pushed_releases_are_judged_grabbed_or_held(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let (show, app, transmission, _fake) = automatic_setup(&pool).await;
    let push = |title: &str, hash: u32| {
        json!({
            "title": title,
            "magnetUrl": format!("magnet:?xt=urn:btih:{hash:040x}&dn=x"),
            "protocol": "torrent",
            "publishDate": "2026-12-15T09:00:00Z",
            "seeders": 20,
            "leechers": 3,
            "indexer": "Jackett tracker",
        })
    };

    let empty = send(&app, "POST", "/api/v5/release/push", Some(json!({}))).await;
    assert_eq!(empty.status, StatusCode::BAD_REQUEST, "{}", empty.body);
    let properties: Vec<&str> = empty
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(
        properties,
        [
            "Title",
            "DownloadUrl",
            "MagnetUrl",
            "Protocol",
            "PublishDate"
        ]
    );
    let garbage = send(
        &app,
        "POST",
        "/api/v5/release/push",
        Some(push("not a release", 1)),
    )
    .await;
    assert_eq!(garbage.status, StatusCode::BAD_REQUEST, "{}", garbage.body);
    assert_eq!(garbage.body[0]["errorMessage"], "Unable to parse");
    let mut wrong_indexer = push("Possible.Agents.S01E03.720p.HDTV.x264-GRP", 1);
    wrong_indexer["indexerId"] = json!(999);
    let refused = send(&app, "POST", "/api/v5/release/push", Some(wrong_indexer)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);

    // Approved: grabbed through the client, recorded as a push.
    let grabbed = send(
        &app,
        "POST",
        "/api/v5/release/push",
        Some(push("Possible.Agents.S01E03.1080p.WEB-DL-GRP", 2)),
    )
    .await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    spec.check(
        "post",
        "/api/v5/release/push",
        grabbed.status,
        &grabbed.body,
    );
    assert_eq!(
        grabbed.body["decision"]["approved"], true,
        "{}",
        grabbed.body
    );
    assert_eq!(grabbed.body["release"]["indexer"], "Jackett tracker");
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    assert_eq!(
        history.body[0]["data"]["releaseSource"], "ReleasePush",
        "{}",
        history.body
    );

    // Rejected: the same episode again is already queued.
    let again = send(
        &app,
        "POST",
        "/api/v5/release/push",
        Some(push("Possible.Agents.S01E03.720p.HDTV.x264-GRP", 3)),
    )
    .await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    assert_eq!(again.body["decision"]["approved"], false, "{}", again.body);
    assert_eq!(transmission.calls("torrent-add").len(), 1);

    // Delayed, from an indexer Sonarr doesn't have: held all the same.
    let delayed = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delay_profile(&[], 120)),
    )
    .await;
    assert_eq!(delayed.status, StatusCode::ACCEPTED, "{}", delayed.body);
    let mut elsewhere = push("Possible.Agents.S01E02.720p.HDTV.x264-GRP", 4);
    elsewhere["indexer"] = json!("autobrr feed");
    elsewhere["publishDate"] = json!(chrono::Utc::now().to_rfc3339());
    let held = send(&app, "POST", "/api/v5/release/push", Some(elsewhere)).await;
    assert_eq!(held.status, StatusCode::OK, "{}", held.body);
    assert_eq!(held.body["release"]["indexer"], "autobrr feed");
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "delayed, not grabbed"
    );
    let pending: Vec<(Option<i32>, String)> =
        sqlx::query_as("SELECT indexer_id, reason FROM pending_releases")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(pending, [(None, "delay".to_owned())]);
    // Judged again with the next sync, under its own name.
    let available = denkeeper_db::indexers::indexers(&pool, denkeeper_profiles::Library::Series)
        .await
        .unwrap();
    let sources = denkeeper_server::search::pending::pending_sources(&pool, &available)
        .await
        .unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].0.name, "autobrr feed");

    // Sonarr's `PendingSpecification`: another push for the held
    // episode, old enough for the delay, waits behind it.
    let behind = send(
        &app,
        "POST",
        "/api/v5/release/push",
        Some(push("Possible.Agents.S01E02.1080p.WEB-DL-GRP", 5)),
    )
    .await;
    assert_eq!(behind.status, StatusCode::OK, "{}", behind.body);
    let rejection = &behind.body["decision"]["rejections"][0];
    assert_eq!(rejection["reason"], "minimumAgeDelayPushed", "{rejection}");
    assert_eq!(
        rejection["message"],
        "Release containing at least one matching episode is already pending, delaying pushed release",
        "upstream's message"
    );
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "held, not grabbed"
    );
    let held: i64 = sqlx::query_scalar("SELECT count(*) FROM pending_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(held, 2, "held beside the first");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_pushed_torrent_needs_its_indexers_minimum_seeders(pool: PgPool) {
    let (_show, app, transmission, _fake) = automatic_setup(&pool).await;
    let lonely = json!({
        "title": "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
        "magnetUrl": format!("magnet:?xt=urn:btih:{:040x}&dn=x", 2),
        "protocol": "torrent",
        "publishDate": "2026-12-15T09:00:00Z",
        "seeders": 0,
        "leechers": 3,
        "indexer": "Jackett tracker",
    });
    let judged = send(&app, "POST", "/api/v5/release/push", Some(lonely)).await;
    assert_eq!(judged.status, StatusCode::OK, "{}", judged.body);
    assert_eq!(
        judged.body["decision"]["rejections"][0]["message"],
        "Not enough seeders: 0. Minimum seeders: 1",
        "the Torznab indexer's default minimum: {}",
        judged.body
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "not grabbed: {:?}",
        transmission.calls("torrent-add")
    );
}

/// Upstream's `RssSync/DeletedEpisodeFileSpecification`: with deleted
/// episodes unmonitored, a release for an episode whose file is recorded
/// but gone from disk waits for the disk scan.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_pushed_release_waits_while_its_episodes_file_is_missing(pool: PgPool) {
    let (show, app, transmission, _fake) = automatic_setup(&pool).await;
    let disk = tempfile::tempdir().unwrap();
    let folder = disk.path().join("Possible Agents");
    std::fs::create_dir_all(folder.join("Season 1")).unwrap();
    sqlx::query("UPDATE series SET path = $1 WHERE id = $2")
        .bind(folder.to_str().unwrap())
        .bind(show.series)
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"autoUnmonitorPreviouslyDownloadedEpisodes": true}),
    )
    .await
    .unwrap();
    let push = |hash: u32| {
        json!({
            "title": "Possible.Agents.S01E01.1080p.WEB-DL-GRP",
            "magnetUrl": format!("magnet:?xt=urn:btih:{hash:040x}&dn=x"),
            "protocol": "torrent",
            "publishDate": "2026-12-15T09:00:00Z",
            "seeders": 20,
            "leechers": 3,
            "indexer": "Jackett tracker",
        })
    };

    let waiting = send(&app, "POST", "/api/v5/release/push", Some(push(1))).await;
    assert_eq!(waiting.status, StatusCode::OK, "{}", waiting.body);
    let decision = &waiting.body["decision"];
    assert_eq!(decision["temporarilyRejected"], true, "{}", waiting.body);
    assert_eq!(
        decision["rejections"][0]["reason"], "episodeNotMonitored",
        "{}",
        waiting.body
    );
    assert_eq!(
        decision["rejections"][0]["message"],
        "Episode is not monitored"
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "not grabbed: {:?}",
        transmission.calls("torrent-add")
    );

    std::fs::write(folder.join("Season 1/s01e01.mkv"), b"video").unwrap();
    // The waiting push is held, and a push behind a held release waits too
    // (upstream's `PendingSpecification`): drop it to see the file count.
    sqlx::query("DELETE FROM pending_releases")
        .execute(&pool)
        .await
        .unwrap();
    let grabbed = send(&app, "POST", "/api/v5/release/push", Some(push(2))).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(
        grabbed.body["decision"]["approved"], true,
        "the file is back: {}",
        grabbed.body
    );
    assert_eq!(transmission.calls("torrent-add").len(), 1);
}

/// Sonarr's `BlockedIndexerSpecification`: a release pushed from an
/// indexer that is backing off waits, held.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_push_from_a_backed_off_indexer_waits(pool: PgPool) {
    let (_show, app, transmission, _fake) = automatic_setup(&pool).await;
    sqlx::query(
        "INSERT INTO indexer_status (indexer_id, escalation_level, disabled_till)
         SELECT id, 1, '2099-01-01T12:00:00Z' FROM indexers
         ON CONFLICT (indexer_id) DO UPDATE SET escalation_level = 1,
                                                disabled_till = EXCLUDED.disabled_till",
    )
    .execute(&pool)
    .await
    .unwrap();
    let pushed = json!({
        "title": "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
        "magnetUrl": format!("magnet:?xt=urn:btih:{:040x}&dn=x", 2),
        "protocol": "torrent",
        "publishDate": "2026-12-15T09:00:00Z",
        "seeders": 20,
        "leechers": 3,
        "indexer": "Jackett tracker",
    });
    let judged = send(&app, "POST", "/api/v5/release/push", Some(pushed)).await;
    assert_eq!(judged.status, StatusCode::OK, "{}", judged.body);
    assert_eq!(
        judged.body["decision"]["rejections"],
        json!([{
            "message": "Indexer Jackett tracker is blocked till 1/1/2099 12:00:00 PM due to failures, cannot grab release.",
            "reason": "indexerDisabled",
            "type": "temporary"
        }]),
        "{}",
        judged.body
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "not grabbed: {:?}",
        transmission.calls("torrent-add")
    );
    let held: Vec<String> = sqlx::query_scalar("SELECT reason FROM pending_releases")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(held, ["delay"], "held until the indexer is back");
}

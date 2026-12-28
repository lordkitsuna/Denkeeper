//! Delay profiles and the releases they hold.

use axum::http::StatusCode;
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app, automatic_setup, delay_profile, episode_id, first_validation_failure, magnet_item, send,
    torznab_feed, torznab_item,
};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn delay_profiles_are_validated_ordered_and_kept(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let mut tags = Vec::new();
    for label in ["anime", "kids", "docs"] {
        let id: i32 = sqlx::query_scalar("INSERT INTO tags (label) VALUES ($1) RETURNING id")
            .bind(label)
            .fetch_one(&pool)
            .await
            .unwrap();
        tags.push(id);
    }
    let listed = send(&app, "GET", "/api/v5/delayprofile", None).await;
    spec.check("get", "/api/v5/delayprofile", listed.status, &listed.body);
    assert_eq!(
        listed.body,
        json!([{"id": 1, "enableUsenet": true, "enableTorrent": true,
                "preferredProtocol": "usenet", "usenetDelay": 0, "torrentDelay": 0,
                "bypassIfHighestQuality": true, "bypassIfAboveCustomFormatScore": false,
                "minimumCustomFormatScore": 0, "order": 2147483647, "tags": []}])
    );

    // Upstream's rules: tags needed (not on the default), a tag in one
    // profile only, delays not negative, a protocol on.
    let untagged = send(
        &app,
        "POST",
        "/api/v5/delayprofile",
        Some(delay_profile(&[], 60)),
    )
    .await;
    assert_eq!(untagged.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        first_validation_failure(spec, &untagged.body)["errorMessage"],
        "'Tags' must not be empty."
    );
    let mut neither = delay_profile(&[tags[0]], -5);
    neither["enableUsenet"] = json!(false);
    neither["enableTorrent"] = json!(false);
    let invalid = send(&app, "POST", "/api/v5/delayprofile", Some(neither)).await;
    let messages: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        [
            "'Torrent Delay' must be greater than or equal to '0'. You entered -5.",
            "Either Usenet or Torrent should be enabled"
        ]
    );

    let mut ids = Vec::new();
    for tag in &tags {
        let created = send(
            &app,
            "POST",
            "/api/v5/delayprofile",
            Some(delay_profile(&[*tag], 60)),
        )
        .await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
        spec.check(
            "post",
            "/api/v5/delayprofile",
            created.status,
            &created.body,
        );
        ids.push(created.body["id"].as_i64().unwrap());
    }
    let orders = |body: &Value| -> Vec<(i64, i64)> {
        let mut pairs: Vec<(i64, i64)> = body
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["id"].as_i64().unwrap(), p["order"].as_i64().unwrap()))
            .collect();
        pairs.sort_by_key(|(_, order)| *order);
        pairs
    };
    let listed = send(&app, "GET", "/api/v5/delayprofile", None).await;
    assert_eq!(
        orders(&listed.body),
        [(ids[0], 1), (ids[1], 2), (ids[2], 3), (1, 2147483647)]
    );
    let taken = send(
        &app,
        "POST",
        "/api/v5/delayprofile",
        Some(delay_profile(&[tags[1]], 0)),
    )
    .await;
    assert_eq!(
        first_validation_failure(spec, &taken.body)["errorMessage"],
        "One or more tags is used in another profile"
    );

    // The last moves to the top; the default stays last.
    let moved = send(
        &app,
        "PUT",
        &format!("/api/v5/delayprofile/reorder/{}", ids[2]),
        None,
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    spec.check(
        "put",
        "/api/v5/delayprofile/reorder/{id}",
        moved.status,
        &moved.body,
    );
    assert_eq!(
        orders(&moved.body),
        [(ids[2], 1), (ids[0], 2), (ids[1], 3), (1, 2147483647)]
    );

    // An update keeps the order; the default takes no tags and can't go.
    let path = format!("/api/v5/delayprofile/{}", ids[0]);
    let mut changed = delay_profile(&[tags[0]], 120);
    changed["order"] = json!(99);
    let updated = send(&app, "PUT", &path, Some(changed)).await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/delayprofile/{id}",
        updated.status,
        &updated.body,
    );
    assert_eq!(
        (
            updated.body["torrentDelay"].clone(),
            updated.body["order"].clone()
        ),
        (json!(120), json!(2))
    );
    let tagged_default = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delay_profile(&[tags[0]], 0)),
    )
    .await;
    assert_eq!(
        first_validation_failure(spec, &tagged_default.body)["errorMessage"],
        "Collection Must Be Empty"
    );
    let undeletable = send(&app, "DELETE", "/api/v5/delayprofile/1", None).await;
    assert_eq!(undeletable.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(
        undeletable.body["message"],
        "Cannot delete global delay profile"
    );

    // Deleting renumbers the rest from 1.
    let deleted = send(&app, "DELETE", &path, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = send(&app, "GET", &path, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let listed = send(&app, "GET", "/api/v5/delayprofile", None).await;
    assert_eq!(
        orders(&listed.body),
        [(ids[2], 1), (ids[1], 2), (1, 2147483647)]
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_delay_profile_can_turn_a_protocol_off(pool: PgPool) {
    let (show, app, _transmission, fake) = automatic_setup(&pool).await;
    let mut usenet_only = delay_profile(&[], 0);
    usenet_only["enableTorrent"] = json!(false);
    usenet_only["preferredProtocol"] = json!("usenet");
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(usenet_only)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "web",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            1,
        )]);
    });
    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    let rejections = &reply.body[0]["decision"]["rejections"];
    assert_eq!(
        rejections[0]["reason"], "protocolDisabled",
        "{}",
        reply.body
    );
    assert_eq!(
        rejections[0]["message"],
        "Torrent is not enabled for this series"
    );
}

/// `magnet_item` published `minutes_ago`.
fn fresh_magnet_item(guid: &str, title: &str, n: u8, minutes_ago: i64) -> String {
    let published = (chrono::Utc::now() - chrono::Duration::minutes(minutes_ago)).to_rfc2822();
    magnet_item(guid, title, n).replace("Sat, 14 Mar 2015 17:10:42 -0400", &published)
}

async fn pending_rows(pool: &PgPool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT title, reason FROM pending_releases ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_delay_holds_new_releases_until_they_are_old_enough(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let mut delayed = delay_profile(&[], 0);
    delayed["torrentDelay"] = json!(60);
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(delayed.clone())).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    let lower = "Possible.Agents.S01E03.720p.HDTV.x264-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            fresh_magnet_item("web", title, 1, 5),
            fresh_magnet_item("hdtv", lower, 2, 5),
        ]);
    });
    let message = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "nothing goes yet"
    );
    assert_eq!(
        message.as_deref(),
        Some("RSS Sync Completed. Reports found: 2, Reports grabbed: 0, Reports pending: 2")
    );
    assert_eq!(
        pending_rows(&pool).await,
        [
            (title.to_owned(), "delay".to_owned()),
            (lower.to_owned(), "fallback".to_owned())
        ],
        "the best is held for the delay, the other as a fallback"
    );

    // The next sync judges the held ones again (the feed moved on): still
    // too young, still held once each.
    fake.with(|state| state.feed = torznab_feed(&[]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(pending_rows(&pool).await.len(), 2);
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "a delayed release is not grabbed: {:?}",
        transmission.calls("torrent-add")
    );

    // A user's search doesn't wait.
    let episode = episode_id(&app, show.series, 1, 3).await;
    fake.with(|state| state.feed = torznab_feed(&[fresh_magnet_item("web", title, 1, 5)]));
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(
        reply.body[0]["decision"]["rejections"],
        json!([]),
        "{}",
        reply.body
    );

    // Once old enough, the best goes and both held ones are dropped.
    sqlx::query("UPDATE pending_releases SET publish_date = publish_date - interval '2 hours',
                 release = jsonb_set(release, '{publishDate}', to_jsonb(publish_date - interval '2 hours'))")
        .execute(&pool)
        .await
        .unwrap();
    fake.with(|state| state.feed = torznab_feed(&[]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    assert!(
        pending_rows(&pool).await.is_empty(),
        "a grabbed release leaves no pending row"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn held_releases_go_when_due_without_an_rss_sync(pool: PgPool) {
    // D192: an RSS sync keeps its feed's newest release as the indexer's
    // mark, and `ProcessPendingReleases` judges the held releases alone.
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let mut delayed = delay_profile(&[], 0);
    delayed["torrentDelay"] = json!(60);
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(delayed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            fresh_magnet_item("web", title, 1, 5),
            fresh_magnet_item("older", "Unknown.Show.S01E03.720p.HDTV-GRP", 2, 30),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let marks: Vec<(String,)> = sqlx::query_as("SELECT guid FROM indexer_rss_marks")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        marks,
        [("web".to_owned(),)],
        "the newest release marks the feed"
    );
    assert_eq!(pending_rows(&pool).await.len(), 1, "held for the delay");

    // Old enough: the next run of the pending task grabs it, no feed asked.
    sqlx::query("UPDATE pending_releases SET publish_date = publish_date - interval '2 hours',
                 release = jsonb_set(release, '{publishDate}', to_jsonb(publish_date - interval '2 hours'))")
        .execute(&pool)
        .await
        .unwrap();
    let asked = fake.requests().len();
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 1, grabbed: 1, still pending: 0")
    );
    assert_eq!(fake.requests().len(), asked, "no feed fetched");
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    assert!(
        pending_rows(&pool).await.is_empty(),
        "a grabbed release leaves no pending row"
    );
}

/// `torznab_item` published `minutes_ago`, its torrent file at the fake
/// indexer's `/download/{guid}.torrent`.
fn fresh_torrent_item(fake: &FakeIndexer, guid: &str, title: &str, minutes_ago: i64) -> String {
    let published = (chrono::Utc::now() - chrono::Duration::minutes(minutes_ago)).to_rfc2822();
    torznab_item(guid, title, 9)
        .replace("Sat, 14 Mar 2015 17:10:42 -0400", &published)
        .replace(
            "http://example.invalid",
            &format!("{}/download", fake.base_url()),
        )
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_held_release_stays_while_its_indexer_fails_and_goes_once_gone(pool: PgPool) {
    // Upstream's `ProcessDecisionInternal`: only a torrent the indexer
    // answers 404 or 410 for rejects the release
    // (`ReleaseUnavailableException`); any other failure skips it, and a
    // held release stays held.
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let mut delayed = delay_profile(&[], 0);
    delayed["torrentDelay"] = json!(60);
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(delayed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    let item = fresh_torrent_item(&fake, "web", title, 5);
    fake.with(|state| state.feed = torznab_feed(&[item]));
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let held = [(title.to_owned(), "delay".to_owned())];
    assert_eq!(pending_rows(&pool).await, held, "held for the delay");
    sqlx::query("UPDATE pending_releases SET publish_date = publish_date - interval '2 hours',
                 release = jsonb_set(release, '{publishDate}', to_jsonb(publish_date - interval '2 hours'))")
        .execute(&pool)
        .await
        .unwrap();

    // Due, but the indexer answers 503: tried, neither grabbed nor held
    // anew, and the held row stays for the next pass.
    fake.with(|state| state.download_status = Some(503));
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 1, grabbed: 0, still pending: 0"),
        "the grab was tried and skipped"
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "nothing reached the client"
    );
    assert_eq!(
        pending_rows(&pool).await,
        held,
        "a failed fetch keeps the release held"
    );
    // Upstream's `DownloadReport` records the failed fetch: the indexer
    // backs off, and its held releases wait for it.
    let resting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM indexer_status WHERE disabled_till > now()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(resting, 1, "the indexer backs off after the 503");
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 0, grabbed: 0, still pending: 0"),
        "a backed-off indexer's held release isn't tried"
    );
    sqlx::query("DELETE FROM indexer_status")
        .execute(&pool)
        .await
        .unwrap();

    // The indexer no longer has the torrent (404): the held release goes.
    fake.with(|state| state.download_status = None);
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 1, grabbed: 0, still pending: 0"),
        "the grab was tried again"
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "nothing reached the client"
    );
    assert!(
        pending_rows(&pool).await.is_empty(),
        "a release the indexer no longer has isn't held"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_best_quality_on_the_preferred_protocol_skips_the_delay(pool: PgPool) {
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let mut delayed = delayed_profile_preferring("usenet");
    delayed["bypassIfHighestQuality"] = json!(true);
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(delayed)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    // HDTV-720p becomes the profile's best allowed quality.
    let mut profile = send(&app, "GET", "/api/v5/qualityprofile/1", None)
        .await
        .body;
    let items = profile["items"].as_array_mut().unwrap();
    let holds = |item: &Value| {
        item["quality"]["name"] == "HDTV-720p"
            || item["items"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|inner| inner["quality"]["name"] == "HDTV-720p")
    };
    let at = items.iter().position(holds).unwrap();
    items[at]["allowed"] = json!(true);
    let cutoff = items[at]["quality"]["id"]
        .as_i64()
        .or_else(|| items[at]["id"].as_i64())
        .unwrap();
    for item in items.iter_mut().skip(at + 1) {
        item["allowed"] = json!(false);
    }
    profile["cutoff"] = json!(cutoff);
    let saved = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(profile)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    fake.with(|state| {
        state.feed = torznab_feed(&[fresh_magnet_item(
            "best",
            "Possible.Agents.S01E03.720p.HDTV.x264-GRP",
            1,
            5,
        )]);
    });
    // Usenet is preferred: the torrent waits.
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "the torrent waits while Usenet is preferred: {:?}",
        transmission.calls("torrent-add")
    );
    let mut torrent_first = delayed_profile_preferring("torrent");
    torrent_first["bypassIfHighestQuality"] = json!(true);
    let saved = send(&app, "PUT", "/api/v5/delayprofile/1", Some(torrent_first)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "the best goes at once"
    );
    assert!(
        pending_rows(&pool).await.is_empty(),
        "the grab clears the pending releases"
    );
}

fn delayed_profile_preferring(protocol: &str) -> Value {
    let mut profile = delay_profile(&[], 0);
    profile["torrentDelay"] = json!(60);
    profile["preferredProtocol"] = json!(protocol);
    profile
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_held_releases_estimate_adds_the_rss_interval_as_set(pool: PgPool) {
    let (_show, app, _transmission, fake) = automatic_setup(&pool).await;
    let saved = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delayed_profile_preferring("usenet")),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    fake.with(|state| {
        state.feed = torznab_feed(&[fresh_magnet_item(
            "web",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            1,
            5,
        )]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO scheduled_tasks (name, interval_minutes) VALUES ('RssSync', 120) \
         ON CONFLICT (name) DO UPDATE SET interval_minutes = 120, last_execution = NULL, \
         last_start = NULL",
    )
    .execute(&pool)
    .await
    .unwrap();

    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    assert_eq!(item["status"], "delay", "{}", queue.body);
    let eta: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(item["estimatedCompletionTime"].clone()).unwrap();
    // Published 5 minutes ago with a 60-minute delay, and no sync has run:
    // ready in 55 minutes, then taken at the sync after, 120 minutes on
    // (about 175 minutes; a fixed 15 would give about 70).
    assert!(
        eta > chrono::Utc::now() + chrono::Duration::minutes(150),
        "the estimate ignores the RSS interval: {eta}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn pending_releases_show_in_the_queue_and_can_be_removed(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let saved = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delayed_profile_preferring("usenet")),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            fresh_magnet_item("web", title, 1, 5),
            fresh_magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 2, 5),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "the release waits out its delay: {:?}",
        transmission.calls("torrent-add")
    );

    let queue = send(
        &app,
        "GET",
        "/api/v5/queue?includeSubresources=episodes",
        None,
    )
    .await;
    spec.check("get", "/api/v5/queue", queue.status, &queue.body);
    assert_eq!(
        queue.body["totalRecords"], 1,
        "the fallback isn't listed: {}",
        queue.body
    );
    let item = &queue.body["records"][0];
    assert_eq!(item["status"], "delay");
    assert_eq!(item["title"], title);
    assert_eq!(item["protocol"], "torrent");
    assert!(
        item.get("trackedDownloadState").is_none() && item.get("downloadId").is_none(),
        "{item}"
    );
    let eta: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(item["estimatedCompletionTime"].clone()).unwrap();
    assert!(
        eta > chrono::Utc::now() + chrono::Duration::minutes(50),
        "{eta}"
    );
    let status = send(&app, "GET", "/api/v5/queue/status", None).await;
    assert_eq!(status.body["totalCount"], 1);

    // Removing it (blocklisted) drops every held release for S01E03.
    let id = item["id"].as_i64().unwrap();
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v5/queue/{id}?removalMethod=removeFromClient&blocklistMethod=blocklistOnly"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert!(
        pending_rows(&pool).await.is_empty(),
        "removing the queue item drops its pending releases"
    );
    let blocked = send(&app, "GET", "/api/v5/blocklist", None).await;
    assert_eq!(
        blocked.body["records"][0]["sourceTitle"], title,
        "{}",
        blocked.body
    );
    assert_eq!(
        blocked.body["records"][0]["message"],
        "Pending release manually blocklisted"
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 0);
}

/// D51: a release held by the delay is grabbed now from the queue, and
/// the lesser one held for the same episode goes with it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn held_releases_are_grabbed_now_from_the_queue(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let saved = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delayed_profile_preferring("usenet")),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let title = "Possible.Agents.S01E03.1080p.WEB-DL-GRP";
    fake.with(|state| {
        state.feed = torznab_feed(&[
            fresh_magnet_item("web", title, 1, 5),
            fresh_magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 2, 5),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "the release waits out its delay: {:?}",
        transmission.calls("torrent-add")
    );
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let id = queue.body["records"][0]["id"].as_i64().unwrap();
    // What a grab read before another (or `ProcessPendingReleases`) took
    // the release.
    let stale = denkeeper_db::downloads::pending_releases(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|pending| pending.title == title)
        .unwrap();

    let unknown = send(&app, "POST", "/api/v5/queue/grab/12345", None).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let bulk_unknown = send(
        &app,
        "POST",
        "/api/v5/queue/grab/bulk",
        Some(json!({"ids": [12345]})),
    )
    .await;
    assert_eq!(bulk_unknown.status, StatusCode::NOT_FOUND);

    let grabbed = send(&app, "POST", &format!("/api/v5/queue/grab/{id}"), None).await;
    assert_eq!(grabbed.status, StatusCode::NO_CONTENT, "{}", grabbed.body);
    spec.check(
        "post",
        "/api/v5/queue/grab/{id}",
        grabbed.status,
        &grabbed.body,
    );
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "sent to the client"
    );
    assert!(
        pending_rows(&pool).await.is_empty(),
        "it and the lesser held release are gone"
    );
    let (event, source): (String, String) = sqlx::query_as(
        "SELECT event_type::text, source_title FROM history ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((event.as_str(), source.as_str()), ("grabbed", title));
    let again = send(&app, "POST", &format!("/api/v5/queue/grab/{id}"), None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND, "no longer held");
    // A grab that found it held before the first took it sends nothing:
    // it checks again once it holds the held releases' lock.
    let late = denkeeper_server::search::pending::grab_now(&pool, &stale).await;
    assert!(
        matches!(
            late,
            Err(denkeeper_server::search::pending::GrabNowError::NotHeld)
        ),
        "{late:?}"
    );
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "no second job in the client"
    );
}

/// D7: removing a held release takes the series' others for the same
/// numbers, not every one whose title names no season or episode: daily
/// releases of other dates stay.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn removing_a_held_release_keeps_others_without_its_numbers(pool: PgPool) {
    let (_show, app, transmission, fake) = automatic_setup(&pool).await;
    let saved = send(
        &app,
        "PUT",
        "/api/v5/delayprofile/1",
        Some(delayed_profile_preferring("usenet")),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    fake.with(|state| {
        state.feed = torznab_feed(&[
            fresh_magnet_item("web", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 1, 5),
            fresh_magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 2, 5),
        ]);
    });
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "both are held"
    );
    assert_eq!(pending_rows(&pool).await.len(), 2, "both are held");
    // Held as daily releases of two dates: no season or episode numbers.
    sqlx::query(
        "UPDATE pending_releases SET title = CASE
             WHEN title LIKE '%WEB-DL%' THEN 'Possible.Agents.2002.06.13.1080p.WEB-DL-GRP'
             ELSE 'Possible.Agents.2002.06.14.720p.HDTV.x264-GRP' END",
    )
    .execute(&pool)
    .await
    .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let item = &queue.body["records"][0];
    let removed_title = item["title"].as_str().unwrap().to_owned();
    let id = item["id"].as_i64().unwrap();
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
    let left: Vec<String> = pending_rows(&pool)
        .await
        .into_iter()
        .map(|(title, _)| title)
        .collect();
    assert_eq!(left.len(), 1, "the other date stays: {left:?}");
    assert_ne!(left[0], removed_title, "the removed one goes");
}

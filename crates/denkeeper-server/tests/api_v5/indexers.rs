//! Indexers: validation, tests and back-off.

use axum::http::StatusCode;
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_test_support::spec::Spec;
use serde_json::json;
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app, automatic_setup, field, first_validation_failure, send, torznab_feed, torznab_indexer,
};

const TORZNAB_FEED: &str = r#"<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel>
<item><title>Possible.Agents.S01E03.720p.HDTV.x264-GRP</title><guid>abc</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/a.torrent" length="1000" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="5"/></item>
</channel></rss>"#;

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn indexers_are_validated_tested_and_masked(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let fake = FakeIndexer::start().await;
    fake.with(|state| state.feed = TORZNAB_FEED.to_owned());

    let schema = send(&app, "GET", "/api/v5/indexer/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK);
    spec.check("get", "/api/v5/indexer/schema", schema.status, &schema.body);
    let templates = schema.body.as_array().unwrap();
    let names: Vec<&str> = templates
        .iter()
        .map(|t| t["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Newznab", "Torznab"]);
    assert_eq!(
        templates[0]["presets"].as_array().unwrap().len(),
        9,
        "Newznab presets"
    );
    assert_eq!(templates[1]["protocol"], "torrent");
    assert_eq!(templates[1]["priority"], 25);
    let categories = templates[1]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "categories")
        .unwrap();
    assert_eq!(
        categories["selectOptionsProviderAction"],
        "newznabCategories"
    );
    assert_eq!(categories["value"], json!([5030, 5040]));

    let mut no_categories = torznab_indexer(&fake.base_url());
    no_categories["fields"][3]["value"] = json!([]);
    let reply = send(&app, "POST", "/api/v5/indexer", Some(no_categories)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    first_validation_failure(spec, &reply.body);
    assert_eq!(
        reply.body[0]["errorMessage"],
        "Either 'Categories' or 'Anime Categories' must be provided"
    );

    let mut missing_client = torznab_indexer(&fake.base_url());
    missing_client["downloadClientId"] = json!(42);
    let reply = send(&app, "POST", "/api/v5/indexer", Some(missing_client)).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(
        reply.body[0]["errorMessage"],
        "Download Client does not exist"
    );

    // Seed goals at zero only warn, which blocks unless warnings are skipped.
    let mut zero_ratio = torznab_indexer(&fake.base_url());
    zero_ratio["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "seedCriteria.seedRatio", "value": 0}));
    let reply = send(&app, "POST", "/api/v5/indexer", Some(zero_ratio.clone())).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(reply.body[0]["severity"], "warning");
    let created = send(
        &app,
        "POST",
        "/api/v5/indexer?skipValidation=warnings",
        Some(zero_ratio),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v5/indexer", created.status, &created.body);
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(
        field(&created.body, "apiKey"),
        &json!("********"),
        "API keys go out masked"
    );
    assert_eq!(created.body["supportsSearch"], true);
    assert_eq!(created.body["downloadClientId"], 0);
    assert!(
        fake.requests()
            .iter()
            .any(|query| query.contains("t=caps") && query.contains("apikey=jackett-key")),
        "tested against the indexer: {:?}",
        fake.requests()
    );

    let fetched = send(&app, "GET", &format!("/api/v5/indexer/{id}"), None).await;
    spec.check("get", "/api/v5/indexer/{id}", fetched.status, &fetched.body);
    let tested = send(
        &app,
        "POST",
        "/api/v5/indexer/test",
        Some(fetched.body.clone()),
    )
    .await;
    assert_eq!(
        tested.status,
        StatusCode::BAD_REQUEST,
        "the zero ratio still warns: {}",
        tested.body
    );
    let tested = send(
        &app,
        "POST",
        "/api/v5/indexer/test?skipValidation=warnings",
        Some(fetched.body.clone()),
    )
    .await;
    assert_eq!(
        tested.status,
        StatusCode::NO_CONTENT,
        "masked key kept: {}",
        tested.body
    );

    let action = send(
        &app,
        "POST",
        "/api/v5/indexer/action/newznabCategories",
        Some(fetched.body.clone()),
    )
    .await;
    assert_eq!(action.status, StatusCode::OK, "{}", action.body);
    let values: Vec<i64> = action.body["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["value"].as_i64().unwrap())
        .collect();
    assert_eq!(values, [5000, 5040, 5070], "the fake's categories");

    let bulk = send(
        &app,
        "PUT",
        "/api/v5/indexer/bulk",
        Some(json!({"ids": [id], "enableRss": false, "priority": 10})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    spec.check("put", "/api/v5/indexer/bulk", bulk.status, &bulk.body);
    assert_eq!(bulk.body[0]["enableRss"], false);
    assert_eq!(bulk.body[0]["priority"], 10);

    let deleted = send(
        &app,
        "DELETE",
        "/api/v5/indexer/bulk",
        Some(json!({"ids": [id]})),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let listed = send(&app, "GET", "/api/v5/indexer", None).await;
    assert_eq!(listed.body, json!([]));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failing_indexer_rests_then_recovers(pool: PgPool) {
    let (_show, _app, _transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| state.status = Some(503));
    let feeds = |fake: &FakeIndexer| {
        fake.requests()
            .iter()
            .filter(|query| query.contains("t=search") || query.contains("t=tvsearch"))
            .count()
    };
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let asked = feeds(&fake);
    let level: i32 = sqlx::query_scalar("SELECT escalation_level FROM indexer_status")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(level, 1, "one failure");
    // Why it rests, kept and said by the health check (D191).
    let reason: Option<String> = sqlx::query_scalar("SELECT last_failure FROM indexer_status")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        reason
            .as_deref()
            .is_some_and(|reason| reason.contains("503")),
        "{reason:?}"
    );
    let health = denkeeper_server::health::health_checks::health_report(
        &pool,
        32,
        denkeeper_profiles::Library::Series,
    )
    .await
    .unwrap();
    let status = health
        .iter()
        .find(|issue| issue.source == "IndexerStatusCheck")
        .expect("the indexer's issue");
    assert!(status.message.contains("503"), "{}", status.message);
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(feeds(&fake), asked, "resting: not asked");

    // Once its rest is over and it answers, it steps back down.
    fake.with(|state| {
        state.status = None;
        state.feed = torznab_feed(&[]);
    });
    sqlx::query("UPDATE indexer_status SET disabled_till = now() - interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(feeds(&fake) > asked, "asked again");
    let (level, till): (i32, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT escalation_level, disabled_till FROM indexer_status")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((level, till), (0, None));
    let reason: Option<String> = sqlx::query_scalar("SELECT last_failure FROM indexer_status")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(reason, None, "forgotten once usable again");
}

/// Upstream's bulk `PUT` loads every id first (`Get(ids)` throws on one it
/// lacks) and saves them together: an unknown id changes none of the others.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_bulk_edit_with_an_unknown_id_changes_none(pool: PgPool) {
    let app = app(pool.clone());
    let fake = FakeIndexer::start().await;
    let mut ids = Vec::new();
    for name in ["First tracker", "Second tracker"] {
        let mut body = torznab_indexer(&fake.base_url());
        body["name"] = json!(name);
        let created = send(&app, "POST", "/api/v5/indexer?skipTesting=true", Some(body)).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
        ids.push(created.body["id"].as_i64().expect("an id"));
    }
    let priorities = |listed: &serde_json::Value| -> Vec<i64> {
        listed
            .as_array()
            .expect("a list")
            .iter()
            .map(|indexer| indexer["priority"].as_i64().expect("a priority"))
            .collect()
    };

    let refused = send(
        &app,
        "PUT",
        "/api/v5/indexer/bulk",
        Some(json!({"ids": [ids[0], ids[1], 9999], "priority": 10})),
    )
    .await;
    assert_eq!(
        refused.status,
        StatusCode::NOT_FOUND,
        "an unknown id fails the edit: {}",
        refused.body
    );
    let listed = send(&app, "GET", "/api/v5/indexer", None).await;
    assert_eq!(
        priorities(&listed.body),
        [25, 25],
        "neither indexer changed: {}",
        listed.body
    );

    let edited = send(
        &app,
        "PUT",
        "/api/v5/indexer/bulk",
        Some(json!({"ids": ids, "priority": 10})),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    let listed = send(&app, "GET", "/api/v5/indexer", None).await;
    assert_eq!(
        priorities(&listed.body),
        [10, 10],
        "both edited: {}",
        listed.body
    );
}

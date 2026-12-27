//! Connections and what they hear.

use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_fakes::webhook::FakeReceiver;
use denkeeper_test_support::fixtures::command;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{app, automatic_setup, episode_id, magnet_item, send, torznab_feed};

fn discord_connection(url: &str) -> Value {
    json!({
        "name": "Discord",
        "implementation": "Discord",
        "configContract": "DiscordSettings",
        "onGrab": true,
        "onDownload": true,
        "onHealthIssue": true,
        "includeHealthWarnings": true,
        "tags": [],
        "fields": [
            {"name": "webHookUrl", "value": url},
            {"name": "username", "value": "Sonarr"}
        ]
    })
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn connections_are_validated_tested_and_saved(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let receiver = FakeReceiver::start().await;

    let schema = send(&app, "GET", "/api/v5/connection/schema", None).await;
    assert_eq!(schema.status, StatusCode::OK);
    spec.check(
        "get",
        "/api/v5/connection/schema",
        schema.status,
        &schema.body,
    );
    let names: Vec<&str> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["implementation"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Discord", "MediaBrowser", "Telegram", "Webhook"]);
    assert_eq!(schema.body[0]["supportsOnGrab"], true);
    assert_eq!(schema.body[0]["onGrab"], false, "templates start off");
    assert!(
        schema.body[0].get("protocol").is_none(),
        "{}",
        schema.body[0]
    );

    let reply = send(
        &app,
        "POST",
        "/api/v5/connection",
        Some(discord_connection("not a url")),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    assert_eq!(reply.body[0]["propertyName"], "WebHookUrl");
    assert_eq!(reply.body[0]["errorMessage"], "Invalid Url: 'not a url'");
    assert!(
        receiver.received().is_empty(),
        "a refused connection sends nothing: {:?}",
        receiver.received()
    );

    // Saving tests it: one message reaches the channel.
    let url = receiver.url("/api/webhooks/1/token");
    let created = send(
        &app,
        "POST",
        "/api/v5/connection",
        Some(discord_connection(&url)),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    spec.check("post", "/api/v5/connection", created.status, &created.body);
    assert_eq!(receiver.received().len(), 1);
    let id = created.body["id"].as_i64().unwrap();
    assert_eq!(created.body["onGrab"], true);
    assert_eq!(created.body["onRename"], false);
    assert_eq!(created.body["includeHealthWarnings"], true);

    let listed = send(&app, "GET", "/api/v5/connection", None).await;
    spec.check("get", "/api/v5/connection", listed.status, &listed.body);
    assert_eq!(listed.body[0]["name"], "Discord");

    let mut changed = created.body.clone();
    changed["onGrab"] = json!(false);
    changed["onSeriesAdd"] = json!(true);
    let updated = send(
        &app,
        "PUT",
        &format!("/api/v5/connection/{id}"),
        Some(changed),
    )
    .await;
    assert_eq!(updated.status, StatusCode::ACCEPTED, "{}", updated.body);
    spec.check(
        "put",
        "/api/v5/connection/{id}",
        updated.status,
        &updated.body,
    );
    let one = send(&app, "GET", &format!("/api/v5/connection/{id}"), None).await;
    spec.check("get", "/api/v5/connection/{id}", one.status, &one.body);
    assert_eq!(
        (one.body["onGrab"].clone(), one.body["onSeriesAdd"].clone()),
        (json!(false), json!(true))
    );

    // A failing service fails the test with upstream's message.
    receiver.answer(StatusCode::NOT_FOUND);
    let tested = send(
        &app,
        "POST",
        "/api/v5/connection/test",
        Some(one.body.clone()),
    )
    .await;
    assert_eq!(tested.status, StatusCode::BAD_REQUEST, "{}", tested.body);
    assert!(
        tested.body[0]["errorMessage"]
            .as_str()
            .unwrap()
            .starts_with("Unable to send test message: HTTP 404"),
        "{}",
        tested.body
    );

    let deleted = send(&app, "DELETE", &format!("/api/v5/connection/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = send(&app, "GET", &format!("/api/v5/connection/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn connections_hear_about_grabs_health_and_deletes(pool: PgPool) {
    use denkeeper_server::notifications::{delivery, health_announce};
    let (show, app, _transmission, fake) = automatic_setup(&pool).await;
    let receiver = FakeReceiver::start().await;
    let mut discord = discord_connection(&receiver.url("/hook"));
    discord["onSeriesDelete"] = json!(true);
    discord["onHealthRestored"] = json!(true);
    discord["includeHealthWarnings"] = json!(false);
    let created = send(&app, "POST", "/api/v5/connection", Some(discord)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    assert_eq!(receiver.received().len(), 1, "the save's test message");

    // A grab queues a notice; delivery sends Discord's embed.
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "web",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            7,
        )]);
    });
    let episode = i32::try_from(episode_id(&app, show.series, 1, 3).await).unwrap();
    denkeeper_server::search::search_commands::episode_search(
        &pool,
        &command("EpisodeSearch", json!({"episodeIds": [episode]})),
    )
    .await
    .unwrap();
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 1);
    let grab = &receiver.received()[1];
    let embed = &grab.body["embeds"][0];
    assert_eq!(embed["description"], "Episode Grabbed", "{}", grab.body);
    assert!(
        embed["title"].as_str().unwrap().contains("1x03"),
        "{}",
        grab.body
    );
    assert_eq!(grab.body["username"], "Sonarr");
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 0, "sent once");

    // Health: an error is announced once and its end too; a warning isn't
    // (includeHealthWarnings is off); nothing within the startup grace.
    let issue = |kind| denkeeper_server::health::health_checks::HealthIssue {
        source: "RootFolderCheck",
        kind,
        reason: "rootFolderMissing",
        message: "Missing root folder: /tv".to_owned(),
        wiki_fragment: "#missing-root-folder",
        wiki_app: "sonarr",
    };
    use denkeeper_server::health::health_checks::IssueKind;
    health_announce::announce(&pool, &[issue(IssueKind::Error)], true, &Default::default())
        .await
        .unwrap();
    health_announce::announce(&pool, &[], true, &Default::default())
        .await
        .unwrap();
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 0, "grace");
    assert_eq!(
        health_announce::announce(
            &pool,
            &[issue(IssueKind::Error)],
            false,
            &Default::default()
        )
        .await
        .unwrap(),
        (1, 0)
    );
    assert_eq!(
        health_announce::announce(
            &pool,
            &[issue(IssueKind::Error)],
            false,
            &Default::default()
        )
        .await
        .unwrap(),
        (0, 0),
        "still failing: not again"
    );
    health_announce::announce(&pool, &[], false, &Default::default())
        .await
        .unwrap();
    health_announce::announce(
        &pool,
        &[issue(IssueKind::Warning)],
        false,
        &Default::default(),
    )
    .await
    .unwrap();
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 2);
    let titles: Vec<String> = receiver.received()[2..]
        .iter()
        .map(|r| r.body["embeds"][0]["title"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        titles,
        ["RootFolderCheck", "Health Issue Resolved: RootFolderCheck"]
    );

    // A failing service gets the notice again later.
    receiver.answer(StatusCode::BAD_GATEWAY);
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 0);
    let (attempts, error): (i32, Option<String>) = sqlx::query_as(
        "SELECT attempts, last_error FROM notification_deliveries WHERE sent_at IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(attempts, 1);
    assert!(
        error.unwrap().starts_with("HTTP 502"),
        "a failed delivery records the receiver's 502"
    );
    receiver.answer(StatusCode::NO_CONTENT);
    sqlx::query("UPDATE notification_deliveries SET next_attempt_at = now() WHERE sent_at IS NULL")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(delivery::deliver_due(&pool).await.unwrap(), 1);
    let last = receiver.received().last().unwrap().body.clone();
    assert_eq!(
        last["embeds"][0]["description"],
        "Series removed, files were not deleted"
    );
    assert_eq!(last["embeds"][0]["title"], "Possible Agents");

    // D181: a connection that doesn't answer holds the others up no more.
    // The first one, claimed first, stops answering; a second one does.
    let mut answering = discord_connection(&receiver.url("/hook"));
    answering["name"] = json!("Answering");
    let created = send(&app, "POST", "/api/v5/connection", Some(answering)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    // The warning ends (only the first connection hears of it).
    health_announce::announce(&pool, &[], false, &Default::default())
        .await
        .unwrap();
    delivery::deliver_due(&pool).await.unwrap();
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let moved = sqlx::query(
        "UPDATE connections SET settings = jsonb_set(settings, '{webHookUrl}', to_jsonb($1::text))
         WHERE name = 'Discord' AND settings ? 'webHookUrl'",
    )
    .bind(format!("http://{}/hook", silent.local_addr().unwrap()))
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(moved.rows_affected(), 1);
    let before = receiver.received().len();
    assert_eq!(
        health_announce::announce(
            &pool,
            &[issue(IssueKind::Error)],
            false,
            &Default::default()
        )
        .await
        .unwrap(),
        (1, 0)
    );
    let pending = tokio::spawn({
        let pool = pool.clone();
        async move { delivery::deliver_due(&pool).await }
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while receiver.received().len() == before {
        assert!(
            std::time::Instant::now() < deadline,
            "the answering connection waited for the silent one"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!pending.is_finished(), "the silent one still waits");
    pending.abort();
    drop(silent);
}

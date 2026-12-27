//! Discord, Emby / Jellyfin, Telegram and Webhook against a fake receiver.
#![allow(clippy::unwrap_used)]

use axum::http::StatusCode;
use denkeeper_fakes::webhook::FakeReceiver;
use denkeeper_notifications::{Connection, Event, Notice, NoticeArtist, NoticeSeries};
use serde_json::{Map, Value, json};

fn settings(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

#[tokio::test]
async fn discord_test_posts_a_message_as_the_set_name() {
    let fake = FakeReceiver::start().await;
    let connection = Connection::new(
        "Discord",
        &settings(json!({"webHookUrl": fake.url("/api/webhooks/1/x"), "username": "Sonarr", "avatar": ""})),
    )
    .unwrap();
    assert!(
        connection.test("").await.is_empty(),
        "the Discord test posts without failures"
    );
    let received = fake.received();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].method, "POST");
    assert_eq!(received[0].path, "/api/webhooks/1/x");
    assert_eq!(received[0].body["username"], "Sonarr");
    assert!(
        received[0].body.get("avatar_url").is_none(),
        "blank avatar left out"
    );
    assert!(
        received[0].body["content"]
            .as_str()
            .unwrap()
            .starts_with("Test message from Denkeeper posted at "),
        "{}",
        received[0].body
    );
}

#[tokio::test]
async fn a_refusal_is_a_test_failure() {
    let fake = FakeReceiver::start().await;
    fake.answer(StatusCode::NOT_FOUND);
    let connection = Connection::new(
        "Discord",
        &settings(json!({"webHookUrl": fake.url("/gone")})),
    )
    .unwrap();
    let failures = connection.test("").await;
    assert_eq!(failures.len(), 1);
    assert!(
        failures[0]
            .message
            .starts_with("Unable to send test message: HTTP 404"),
        "{}",
        failures[0].message
    );
}

#[tokio::test]
async fn webhook_puts_with_basic_auth_and_headers() {
    let fake = FakeReceiver::start().await;
    let connection = Connection::new(
        "Webhook",
        &settings(json!({
            "url": fake.url("/hook"),
            "method": 2,
            "username": "user",
            "password": "secret",
            "headers": [{"key": "X-Token", "value": "abc"}]
        })),
    )
    .unwrap();
    assert!(
        connection.test("").await.is_empty(),
        "the webhook test puts without failures"
    );
    let received = &fake.received()[0];
    assert_eq!(received.method, "PUT");
    assert_eq!(received.headers["x-token"], "abc");
    assert_eq!(received.headers["authorization"], "Basic dXNlcjpzZWNyZXQ=");
    assert_eq!(received.body["eventType"], "Test");
    assert_eq!(received.body["series"]["title"], "Test Title");
}

#[tokio::test]
async fn an_unreachable_service_fails_the_webhook_test_on_its_url() {
    let connection = Connection::new(
        "Webhook",
        &settings(json!({"url": "http://127.0.0.1:1/hook"})),
    )
    .unwrap();
    let failures = connection.test("").await;
    assert_eq!(failures[0].property_name, "Url");
}

#[tokio::test]
async fn telegram_test_sends_the_bot_an_html_message() {
    let fake = FakeReceiver::start().await;
    fake.answer(StatusCode::OK);
    let connection = Connection::telegram_at(
        &settings(json!({"botToken": "123:abc", "chatId": "-100", "sendSilently": true})),
        &fake.url(""),
    );
    assert!(
        connection.test("").await.is_empty(),
        "the Telegram test sends without failures"
    );
    let received = fake.received();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].method, "POST");
    assert_eq!(received[0].path, "/bot123:abc/sendmessage");
    assert_eq!(received[0].body["chat_id"], "-100");
    assert_eq!(received[0].body["disable_notification"], true);
    assert!(
        received[0].body["text"].as_str().unwrap().starts_with(
            "<b>Test Notification</b>\nThis is a test message from Denkeeper\n<a href="
        ),
        "{}",
        received[0].body
    );

    fake.answer(StatusCode::BAD_REQUEST);
    let failures = connection.test("").await;
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].property_name, "BotToken");
    assert!(
        failures[0].message.starts_with("Unable to connect: "),
        "{}",
        failures[0].message
    );
}

fn media_browser(fake: &FakeReceiver, notify: bool) -> Connection {
    Connection::new(
        "MediaBrowser",
        &settings(json!({
            "host": "127.0.0.1", "port": fake.port, "apiKey": "key", "notify": notify,
            "updateLibrary": true, "mapFrom": "/tv", "mapTo": "/media/tv"
        })),
    )
    .unwrap()
}

#[tokio::test]
async fn emby_notifies_then_updates_the_mapped_series_folder() {
    let fake = FakeReceiver::start().await;
    let mut notice = Notice::new(Event::Download);
    notice.series = Some(NoticeSeries {
        title: "Show".to_owned(),
        path: "/tv/Show".to_owned(),
        year: 2020,
        series_type: "standard".to_owned(),
        ..NoticeSeries::default()
    });
    assert!(
        media_browser(&fake, true)
            .send_notice(&notice, "Denkeeper", "")
            .await
            .unwrap(),
        "Emby acts on the notice"
    );
    let received = fake.received();
    let calls: Vec<(&str, &str)> = received
        .iter()
        .map(|request| (request.method.as_str(), request.path.as_str()))
        .collect();
    assert_eq!(
        calls,
        [
            ("POST", "/Notifications/Admin"),
            ("GET", "/Items"),
            ("POST", "/Library/Media/Updated")
        ]
    );
    assert_eq!(received[0].body["Name"], "Denkeeper - Episode Downloaded");
    assert_eq!(received[0].headers["x-mediabrowser-token"], "key");
    assert_eq!(
        received[0].headers["authorization"],
        "MediaBrowser Token=\"key\""
    );
    assert_eq!(
        received[2].body,
        json!({"Updates": [{"Path": "/media/tv/Show", "UpdateType": "Created"}]})
    );

    notice.event = Event::Grab;
    assert!(
        !media_browser(&fake, false)
            .send_notice(&notice, "Denkeeper", "")
            .await
            .unwrap(),
        "a grab with notifications off does nothing"
    );
}

#[tokio::test]
async fn emby_updates_the_music_folders_for_lidarrs_events() {
    let fake = FakeReceiver::start().await;
    let mut notice = Notice::new(Event::ArtistAdd);
    notice.artist = Some(NoticeArtist {
        name: "Made Up Band".to_owned(),
        ..NoticeArtist::default()
    });
    let emby = media_browser(&fake, true);
    // No music folder: the whole library is refreshed.
    assert!(
        emby.send_notice(&notice, "Denkeeper", "").await.unwrap(),
        "Emby acts on the notice without a music folder"
    );
    fake.reply(
        "/Library/MediaFolders",
        json!({"Items": [
            {"Path": "/media/music", "CollectionType": "music"},
            {"Path": "/media/tv", "CollectionType": "tvshows"}
        ]}),
    );
    notice.event = Event::Rename;
    assert!(
        emby.send_notice(&notice, "Denkeeper", "").await.unwrap(),
        "Emby acts on a rename"
    );
    let received = fake.received();
    let calls: Vec<(&str, &str)> = received
        .iter()
        .map(|request| (request.method.as_str(), request.path.as_str()))
        .collect();
    assert_eq!(
        calls,
        [
            ("POST", "/Notifications/Admin"),
            ("GET", "/Library/MediaFolders"),
            ("POST", "/Library/Refresh"),
            ("GET", "/Library/MediaFolders"),
            ("POST", "/Library/Media/Updated")
        ]
    );
    assert_eq!(
        received[0].body,
        json!({"Name": "Denkeeper - Artist Added", "Description": "Made Up Band"})
    );
    assert_eq!(
        received[4].body,
        json!({"Updates": [{"Path": "/media/music", "UpdateType": "Created"}]})
    );
    notice.event = Event::DownloadFailure;
    assert!(
        !emby.send_notice(&notice, "Denkeeper", "").await.unwrap(),
        "Lidarr's Emby skips failed downloads"
    );
}

#[tokio::test]
async fn an_emby_test_names_the_api_key_when_refused() {
    let fake = FakeReceiver::start().await;
    assert!(
        media_browser(&fake, true).test("").await.is_empty(),
        "an Emby that accepts the key passes the test"
    );
    let paths: Vec<String> = fake.received().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, ["/System/Configuration", "/Notifications/Admin"]);
    fake.answer(StatusCode::UNAUTHORIZED);
    let failures = media_browser(&fake, false).test("").await;
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].property_name, "ApiKey");
    assert_eq!(failures[0].message, "API Key is invalid");
}

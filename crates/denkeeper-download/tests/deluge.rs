//! Deluge against a fake web JSON RPC: login cookie, daemon connection,
//! adding, listing, labels and the test (D80).
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// `allow-unwrap-in-tests` doesn't cover integration test files.
#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use denkeeper_download::{
    AddRequest, DownloadClient, DownloadItemStatus, DownloadSource, RemoveData, SeedGoal,
};
use serde_json::{Map, Value, json};

const HASH: &str = "CBC2F069FE8BB2F544EAE707D75BCD3DE9DCF951";

#[derive(Default)]
struct Fake {
    password: String,
    /// The web UI is connected to its daemon.
    connected: bool,
    torrents: Map<String, Value>,
    labels: Vec<String>,
    label_plugin: bool,
    config: Value,
    calls: Vec<(String, Value)>,
    logins: usize,
}

type Shared = Arc<Mutex<Fake>>;

fn ok(result: Value) -> Value {
    json!({"result": result, "error": null, "id": 1})
}

fn error(code: i64, message: &str) -> Value {
    json!({"result": null, "error": {"message": message, "code": code}, "id": 1})
}

async fn rpc(State(fake): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let mut fake = fake.lock().unwrap();
    let method = body["method"].as_str().unwrap_or_default().to_owned();
    let params = body["params"].clone();
    fake.calls.push((method.clone(), params.clone()));
    if method == "auth.login" {
        fake.logins += 1;
        if params[0] == json!(fake.password) {
            return (
                [("Set-Cookie", "_session_id=s3cret; Path=/json")],
                Json(ok(json!(true))),
            )
                .into_response();
        }
        return Json(ok(json!(false))).into_response();
    }
    let logged_in = headers
        .get("cookie")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|cookie| cookie.contains("_session_id=s3cret"));
    if !logged_in {
        return Json(error(1, "Not authenticated")).into_response();
    }
    let answer = match method.as_str() {
        "web.connected" => ok(json!(fake.connected)),
        "web.get_hosts" => ok(json!([
            ["host-a", "10.0.0.5", 58846, "Offline"],
            ["host-b", "127.0.0.1", 58846, "Online"]
        ])),
        "web.connect" => {
            fake.connected = params[0] == json!("host-b");
            ok(json!([]))
        }
        _ if !fake.connected => error(2, "Not connected to a daemon"),
        "system.listMethods" => {
            let mut methods = vec!["daemon.get_version", "core.add_torrent_magnet"];
            if fake.label_plugin {
                methods.extend(["label.get_labels", "label.add", "label.set_torrent"]);
            }
            ok(json!(methods))
        }
        "daemon.get_version" => ok(json!("2.1.1")),
        "web.update_ui" => {
            let label = params[1]["label"].as_str();
            let torrents: Map<String, Value> = fake
                .torrents
                .iter()
                .filter(|(_, torrent)| label.is_none_or(|label| torrent["label"] == json!(label)))
                .map(|(hash, torrent)| (hash.clone(), torrent.clone()))
                .collect();
            ok(json!({"torrents": torrents, "connected": true}))
        }
        "core.add_torrent_magnet" | "core.add_torrent_file" => {
            let hash = HASH.to_lowercase();
            fake.torrents.insert(
                hash.clone(),
                json!({"hash": hash, "name": "Droned.S01E01", "state": "Downloading",
                       "save_path": "/downloads", "total_size": 1000, "total_done": 0}),
            );
            ok(json!(hash))
        }
        "label.set_torrent" => {
            let hash = params[0].as_str().unwrap().to_owned();
            if let Some(torrent) = fake.torrents.get_mut(&hash) {
                torrent["label"] = params[1].clone();
            }
            ok(Value::Null)
        }
        "label.get_labels" => ok(json!(fake.labels)),
        "label.add" => {
            let label = params[0].as_str().unwrap().to_owned();
            fake.labels.push(label);
            ok(Value::Null)
        }
        "label.get_options" => ok(json!({"apply_move_completed": false})),
        "core.get_config" => ok(fake.config.clone()),
        "core.remove_torrent" => {
            let hash = params[0].as_str().unwrap().to_owned();
            ok(json!(fake.torrents.remove(&hash).is_some()))
        }
        "core.set_torrent_options" | "core.queue_top" | "web.disconnect" => ok(Value::Null),
        other => error(3, &format!("Unknown method {other}")),
    };
    Json(answer).into_response()
}

struct Setup {
    fake: Shared,
    port: u16,
}

impl Setup {
    async fn new() -> Self {
        let fake = Arc::new(Mutex::new(Fake {
            password: "deluge".to_owned(),
            label_plugin: true,
            config: json!({"download_location": "/downloads", "move_completed": false}),
            ..Fake::default()
        }));
        let app = Router::new()
            .route("/json", post(rpc))
            .with_state(Arc::clone(&fake));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self {
            fake,
            port: address.port(),
        }
    }

    fn client(&self, extra: Value) -> DownloadClient {
        let mut settings = json!({"host": "127.0.0.1", "port": self.port});
        for (key, value) in extra.as_object().unwrap() {
            settings[key] = value.clone();
        }
        DownloadClient::new("Deluge", settings.as_object().unwrap(), true).unwrap()
    }

    fn calls(&self, method: &str) -> Vec<Value> {
        self.fake
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(name, _)| name == method)
            .map(|(_, params)| params.clone())
            .collect()
    }
}

fn add_request(source: DownloadSource) -> AddRequest {
    AddRequest {
        hash: HASH.to_owned(),
        source,
        recent: true,
        seed: SeedGoal {
            ratio: Some(1.5),
            idle_minutes: None,
        },
        file_name: "Droned.S01E01.torrent".to_owned(),
        series_tag_labels: Vec::new(),
    }
}

#[tokio::test]
async fn a_magnet_is_added_labelled_with_its_seed_goal_and_listed() {
    let setup = Setup::new().await;
    let client = setup.client(json!({"recentTvPriority": 1, "completedDirectory": "/done"}));
    let id = client
        .add(&add_request(DownloadSource::Magnet(
            "magnet:?xt=urn:btih:cbc2".to_owned(),
        )))
        .await
        .unwrap();
    assert_eq!(id, HASH);
    // Logged in once, and the web UI connected to the local daemon.
    assert_eq!(setup.fake.lock().unwrap().logins, 1);
    assert_eq!(setup.calls("web.connect"), [json!(["host-b"])]);
    let added = &setup.calls("core.add_torrent_magnet")[0];
    assert_eq!(
        added[1],
        json!({"add_paused": false, "remove_at_ratio": false,
               "move_completed_path": "/done", "move_completed": true})
    );
    let hash = HASH.to_lowercase();
    assert_eq!(
        setup.calls("core.set_torrent_options"),
        [json!([[hash], {"stop_ratio": 1.5, "stop_at_ratio": 1}])]
    );
    assert_eq!(
        setup.calls("label.set_torrent"),
        [json!([hash, "tv-sonarr"])]
    );
    assert_eq!(
        setup.calls("core.queue_top"),
        [json!([[hash]])],
        "recent priority first"
    );

    let items = client.items().await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].download_id, HASH);
    assert_eq!(items[0].status, DownloadItemStatus::Downloading);
    assert_eq!(items[0].output_path, "/downloads/Droned.S01E01");
    assert_eq!(
        setup.calls("web.update_ui").last().unwrap()[1],
        json!({"label": "tv-sonarr"})
    );

    client.remove(HASH, RemoveData::Delete).await.unwrap();
    assert_eq!(setup.calls("core.remove_torrent"), [json!([hash, true])]);
}

#[tokio::test]
async fn a_lost_login_or_daemon_is_renewed() {
    let setup = Setup::new().await;
    let client = setup.client(json!({"tvCategory": ""}));
    client.items().await.unwrap();
    // Deluge restarts: the session and the daemon connection are gone.
    {
        let mut fake = setup.fake.lock().unwrap();
        fake.password = "deluge".to_owned();
        fake.connected = false;
    }
    client.items().await.unwrap();
    assert_eq!(
        setup.fake.lock().unwrap().logins,
        2,
        "logged in again on code 2"
    );
    let wrong = setup.client(json!({"password": "nope"}));
    let failures = wrong.test().await;
    assert_eq!(failures[0].property_name, "Password", "{failures:?}");
}

#[tokio::test]
async fn the_test_adds_missing_labels_and_needs_the_label_plugin() {
    let setup = Setup::new().await;
    let client = setup.client(json!({"tvImportedCategory": "tv-done"}));
    let failures = client.test().await;
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(setup.fake.lock().unwrap().labels, ["tv-sonarr", "tv-done"]);

    setup.fake.lock().unwrap().label_plugin = false;
    let failures = client.test().await;
    assert_eq!(failures[0].property_name, "TvCategory");
    assert_eq!(failures[0].message, "Label plugin not activated");

    let folders = client.folders().await.unwrap();
    assert_eq!(folders.completed.as_deref(), Some("/downloads"));
}

#[tokio::test]
async fn marking_imported_moves_the_label() {
    let setup = Setup::new().await;
    let client = setup.client(json!({"tvImportedCategory": "tv-done"}));
    client.mark_imported(HASH).await.unwrap();
    assert_eq!(
        setup.calls("label.set_torrent"),
        [json!([HASH.to_lowercase(), "tv-done"])]
    );
}

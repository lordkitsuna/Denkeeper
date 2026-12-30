//! SABnzbd against a fake API, with cases from upstream's `SabnzbdFixture`.
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// `allow-unwrap-in-tests` doesn't cover integration test files.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use denkeeper_download::{
    AddRequest, DownloadClient, DownloadItemStatus, DownloadSource, RemoveData, SeedGoal,
};
use serde_json::{Map, Value, json};

#[derive(Default)]
struct Fake {
    version: String,
    queue: Value,
    history: Value,
    config: Value,
    api_key: String,
    calls: Vec<HashMap<String, String>>,
    uploads: Vec<String>,
}

type Shared = Arc<Mutex<Fake>>;

fn decode(text: &str) -> HashMap<String, String> {
    text.split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (unescape(key), unescape(value)))
        .collect()
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap();
            out.push(u8::from_str_radix(hex, 16).unwrap());
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

async fn api(State(fake): State<Shared>, RawQuery(raw): RawQuery, body: Bytes) -> Response {
    let query = decode(raw.as_deref().unwrap_or_default());
    let mut fake = fake.lock().unwrap();
    // As SABnzbd: the version answers without a key.
    if query.get("mode").map(String::as_str) != Some("version")
        && query.get("apikey") != Some(&fake.api_key)
    {
        return json!({"status": false, "error": "API Key Incorrect"})
            .to_string()
            .into_response();
    }
    fake.calls.push(query.clone());
    let answer = match query.get("mode").map(String::as_str) {
        Some("version") => json!({"version": fake.version}),
        Some("queue") if query.contains_key("name") => json!({"status": true}),
        Some("queue") => json!({"queue": fake.queue}),
        Some("history") if query.contains_key("name") => json!({"status": true}),
        Some("history") => json!({"history": fake.history}),
        Some("get_config") => json!({"config": fake.config}),
        Some("fullstatus") => json!({"status": {"completedir": "/data/complete"}}),
        Some("addfile") => {
            let text = String::from_utf8_lossy(&body).to_string();
            let file = text
                .split("filename=\"")
                .nth(1)
                .and_then(|rest| rest.split('"').next())
                .unwrap_or_default()
                .to_owned();
            fake.uploads.push(file);
            json!({"status": true, "nzo_ids": ["SABnzbd_nzo_abc"]})
        }
        _ => json!({"status": false, "error": "not implemented"}),
    };
    answer.to_string().into_response()
}

struct Setup {
    fake: Shared,
    settings: Map<String, Value>,
}

impl Setup {
    async fn new() -> Self {
        let fake: Shared = Arc::new(Mutex::new(Fake {
            version: "4.3.2".to_owned(),
            api_key: "key".to_owned(),
            queue: json!({"paused": false, "slots": []}),
            history: json!({"slots": []}),
            config: json!({
                "misc": {"complete_dir": "/data/complete", "download_dir": "/data/incomplete",
                         "tv_categories": ["tv"], "enable_tv_sorting": false, "pre_check": false},
                "categories": [{"name": "*", "dir": ""}, {"name": "tv", "dir": "tv"}],
                "sorters": []
            }),
            ..Fake::default()
        }));
        let router = Router::new()
            .route("/api", any(api))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let settings =
            json!({"host": "127.0.0.1", "port": port, "apiKey": "key", "tvCategory": "tv"})
                .as_object()
                .unwrap()
                .clone();
        Self { fake, settings }
    }

    fn client(&self) -> DownloadClient {
        DownloadClient::new("Sabnzbd", &self.settings, true).unwrap()
    }

    fn with(&self, change: impl FnOnce(&mut Fake)) {
        change(&mut self.fake.lock().unwrap());
    }

    fn calls(&self, mode: &str) -> Vec<HashMap<String, String>> {
        self.fake
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|call| call.get("mode").map(String::as_str) == Some(mode))
            .cloned()
            .collect()
    }
}

fn queue_slot(status: &str, priority: &str) -> Value {
    json!({"status": status, "timeleft": "0:01:30", "mb": "1000", "mbleft": "10",
           "filename": "Droned.S01E01.Pilot.1080p.WEB-DL-DRONE", "priority": priority,
           "cat": "tv", "nzo_id": "SABnzbd_nzo_q"})
}

fn history_slot(status: &str, fail_message: &str) -> Value {
    json!({"status": status, "fail_message": fail_message, "bytes": 1_048_576_000,
           "category": "tv", "storage": "/data/complete/tv/Droned.S01E01/Droned.S01E01.mkv",
           "nzo_id": "SABnzbd_nzo_h", "name": "Droned.S01E01"})
}

#[tokio::test]
async fn queue_and_history_items_map_as_upstream() {
    let setup = Setup::new().await;
    setup.with(|fake| {
        fake.queue = json!({"paused": false, "slots": [queue_slot("Downloading", "Normal"), queue_slot("Queued", "Normal")]});
        fake.history = json!({"slots": [history_slot("Completed", ""), history_slot("Failed", "Out of retention"), history_slot("Extracting", "")]});
    });
    let items = setup.client().items().await.unwrap();
    let statuses: Vec<DownloadItemStatus> = items.iter().map(|item| item.status).collect();
    assert_eq!(
        statuses,
        [
            DownloadItemStatus::Downloading,
            DownloadItemStatus::Queued,
            DownloadItemStatus::Completed,
            DownloadItemStatus::Failed,
            DownloadItemStatus::Downloading,
        ]
    );
    assert_eq!(items[0].total_size, 1000 * 1024 * 1024);
    assert_eq!(items[0].remaining_time, Some(Duration::from_secs(90)));
    assert_eq!(items[2].output_path, "/data/complete/tv/Droned.S01E01");
    assert_eq!(items[3].message.as_deref(), Some("Out of retention"));
    assert!(
        items.iter().all(|item| item.can_be_removed),
        "every SABnzbd item can be removed: {items:?}"
    );
    assert_eq!(setup.calls("history")[0]["limit"], "60");
}

#[tokio::test]
async fn a_paused_queue_pauses_all_but_forced() {
    let setup = Setup::new().await;
    setup.with(|fake| {
        fake.queue = json!({"paused": true, "slots": [queue_slot("Downloading", "Normal"), queue_slot("Downloading", "Force")]});
    });
    let items = setup.client().items().await.unwrap();
    assert_eq!(items[0].status, DownloadItemStatus::Paused);
    assert_eq!(items[0].remaining_time, None);
    assert_eq!(items[1].status, DownloadItemStatus::Downloading);
}

#[tokio::test]
async fn an_nzb_is_uploaded_with_category_and_priority() {
    let mut setup = Setup::new().await;
    setup
        .settings
        .insert("recentTvPriority".to_owned(), json!(1));
    let request = AddRequest {
        hash: String::new(),
        source: DownloadSource::Nzb(b"<nzb><file/></nzb>".to_vec()),
        recent: true,
        seed: SeedGoal::default(),
        file_name: "Droned.S01E01.nzb".to_owned(),
        series_tag_labels: Vec::new(),
    };
    let id = setup.client().add(&request).await.unwrap();
    assert_eq!(id, "SABnzbd_nzo_abc");
    let added = &setup.calls("addfile")[0];
    assert_eq!(
        (added["cat"].as_str(), added["priority"].as_str()),
        ("tv", "1")
    );
    assert_eq!(setup.fake.lock().unwrap().uploads, ["Droned.S01E01.nzb"]);
}

#[tokio::test]
async fn removal_uses_the_queue_or_the_history() {
    let setup = Setup::new().await;
    setup.with(|fake| {
        fake.queue = json!({"paused": false, "slots": [queue_slot("Downloading", "Normal")]});
        fake.history = json!({"slots": [history_slot("Failed", "bad")]});
    });
    let client = setup.client();
    client
        .remove("SABnzbd_nzo_q", RemoveData::Delete)
        .await
        .unwrap();
    client
        .remove("SABnzbd_nzo_h", RemoveData::Keep)
        .await
        .unwrap();
    let queue: Vec<_> = setup
        .calls("queue")
        .into_iter()
        .filter(|call| call.contains_key("name"))
        .collect();
    assert_eq!(
        (queue[0]["value"].as_str(), queue[0]["del_files"].as_str()),
        ("SABnzbd_nzo_q", "1")
    );
    let history: Vec<_> = setup
        .calls("history")
        .into_iter()
        .filter(|call| call.contains_key("name"))
        .collect();
    assert_eq!(history[0]["archive"], "0", "a failed one goes for good");
}

#[tokio::test]
async fn the_test_reports_key_category_and_sorting() {
    let mut setup = Setup::new().await;
    assert!(
        setup.client().test().await.is_empty(),
        "a healthy SABnzbd passes the test"
    );

    setup.settings.insert("apiKey".to_owned(), json!("wrong"));
    let failures = setup.client().test().await;
    assert_eq!(
        (
            failures[0].property_name.as_str(),
            failures[0].message.as_str()
        ),
        ("APIKey", "API Key Incorrect")
    );

    setup.settings.insert("apiKey".to_owned(), json!("key"));
    setup
        .settings
        .insert("tvCategory".to_owned(), json!("shows"));
    let failures = setup.client().test().await;
    assert_eq!(failures[0].message, "Category does not exist");

    setup.settings.insert("tvCategory".to_owned(), json!("tv"));
    setup.with(|fake| fake.config["misc"]["enable_tv_sorting"] = json!(true));
    assert_eq!(setup.client().test().await[0].message, "Disable TV Sorting");

    setup.with(|fake| {
        fake.config["misc"]["enable_tv_sorting"] = json!(false);
        fake.config["categories"][1]["dir"] = json!("tv*");
    });
    assert_eq!(setup.client().test().await[0].message, "Enable Job folders");
}

#[tokio::test]
async fn folders_are_the_category_under_the_complete_folder() {
    let setup = Setup::new().await;
    let folders = setup.client().folders().await.unwrap();
    assert_eq!(folders.completed.as_deref(), Some("/data/complete/tv"));
    assert_eq!(folders.incomplete.as_deref(), Some("/data/incomplete"));
}

/// A category without a folder of its own puts its jobs in the complete
/// folder beside every other category's: none is Denkeeper's alone.
#[tokio::test]
async fn a_category_without_its_own_folder_has_no_completed_folder() {
    let setup = Setup::new().await;
    setup.with(|fake| {
        fake.config["categories"] = json!([{"name": "*", "dir": ""}, {"name": "tv", "dir": ""}]);
    });
    let folders = setup.client().folders().await.unwrap();
    assert_eq!(
        folders.completed, None,
        "the shared complete folder isn't one"
    );
    assert_eq!(folders.incomplete.as_deref(), Some("/data/incomplete"));
}

#[tokio::test]
async fn remote_path_mappings_turn_paths_into_local_ones() {
    let setup = Setup::new().await;
    setup.with(|fake| {
        fake.history = json!({"slots": [history_slot("Completed", "")]});
    });
    let mapped = setup
        .client()
        .with_path_mappings(vec![denkeeper_download::RemotePathMapping {
            host: "127.0.0.1".to_owned(),
            remote_path: "/data/".to_owned(),
            local_path: "/mnt/sab/".to_owned(),
        }]);
    let items = mapped.items().await.unwrap();
    assert_eq!(items[0].output_path, "/mnt/sab/complete/tv/Droned.S01E01");
    let folders = mapped.folders().await.unwrap();
    assert_eq!(folders.completed.as_deref(), Some("/mnt/sab/complete/tv"));
    assert_eq!(folders.incomplete.as_deref(), Some("/mnt/sab/incomplete"));
}

//! NZBGet against a fake JSON-RPC, with cases from upstream's
//! `NzbgetFixture`.
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// `allow-unwrap-in-tests` doesn't cover integration test files.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use denkeeper_download::{
    AddRequest, DownloadClient, DownloadItemStatus, DownloadSource, RemoveData, SeedGoal,
};
use serde_json::{Map, Value, json};

struct Fake {
    version: String,
    status: Value,
    queue: Vec<Value>,
    history: Vec<Value>,
    config: Vec<Value>,
    calls: Vec<(String, Value)>,
    require_auth: bool,
}

type Shared = Arc<Mutex<Fake>>;

async fn rpc(State(fake): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let mut fake = fake.lock().unwrap();
    if fake.require_auth
        && headers
            .get("authorization")
            .is_none_or(|value| value != "Basic bmd1c2VyOm5ncGFzcw==")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let method = body["method"].as_str().unwrap_or_default().to_owned();
    fake.calls.push((method.clone(), body["params"].clone()));
    let result = match method.as_str() {
        "version" => json!(fake.version),
        "status" => fake.status.clone(),
        "listgroups" => json!(fake.queue),
        "history" => json!(fake.history),
        "config" => json!(fake.config),
        "append" => json!(7),
        "editqueue" => json!(true),
        _ => Value::Null,
    };
    Json(json!({"version": "1.1", "result": result})).into_response()
}

struct Setup {
    fake: Shared,
    settings: Map<String, Value>,
}

impl Setup {
    async fn new() -> Self {
        let fake: Shared = Arc::new(Mutex::new(Fake {
            version: "21.1".to_owned(),
            status: json!({"DownloadRate": 0, "DownloadPaused": false}),
            queue: Vec::new(),
            history: Vec::new(),
            config: vec![
                json!({"Name": "MainDir", "Value": "/data"}),
                json!({"Name": "DestDir", "Value": "${MainDir}/completed"}),
                json!({"Name": "InterDir", "Value": "${MainDir}/intermediate"}),
                json!({"Name": "KeepHistory", "Value": "7"}),
                json!({"Name": "Category1.Name", "Value": "tv"}),
            ],
            calls: Vec::new(),
            require_auth: false,
        }));
        let router = Router::new()
            .route("/jsonrpc", post(rpc))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let settings = json!({"host": "127.0.0.1", "port": port, "tvCategory": "tv"})
            .as_object()
            .unwrap()
            .clone();
        Self { fake, settings }
    }

    fn client(&self) -> DownloadClient {
        DownloadClient::new("Nzbget", &self.settings, true).unwrap()
    }

    fn with(&self, change: impl FnOnce(&mut Fake)) {
        change(&mut self.fake.lock().unwrap());
    }

    fn calls(&self, method: &str) -> Vec<Value> {
        self.fake
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(called, _)| called == method)
            .map(|(_, params)| params.clone())
            .collect()
    }
}

fn queued(drone: &str, remaining: u32, paused: u32, active: i64) -> Value {
    json!({"NZBID": 3, "NZBName": "Droned.S01E01", "Category": "tv",
           "FileSizeLo": 1000, "FileSizeHi": 1, "RemainingSizeLo": remaining, "RemainingSizeHi": 0,
           "PausedSizeLo": paused, "PausedSizeHi": 0, "ActiveDownloads": active,
           "Parameters": [{"Name": "drone", "Value": drone}]})
}

fn finished(par: &str, delete: &str) -> Value {
    json!({"ID": 9, "Name": "Droned.S01E02", "Category": "tv", "FileSizeLo": 500, "FileSizeHi": 0,
           "ParStatus": par, "UnpackStatus": "SUCCESS", "MoveStatus": "SUCCESS", "ScriptStatus": "NONE",
           "DeleteStatus": delete, "MarkStatus": "NONE", "DestDir": "/data/completed/tv/Droned.S01E02",
           "FinalDir": "", "Parameters": [{"Name": "drone", "Value": "abc"}]})
}

#[tokio::test]
async fn queue_and_history_map_as_upstream() {
    let setup = Setup::new().await;
    setup.with(|fake| {
        fake.status = json!({"DownloadRate": 100, "DownloadPaused": false});
        fake.queue = vec![
            queued("q1", 1000, 0, 1),
            queued("q2", 500, 500, 0),
            queued("q3", 300, 0, 0),
        ];
        fake.history = vec![
            finished("SUCCESS", "NONE"),
            finished("FAILURE", "NONE"),
            finished("SUCCESS", "MANUAL"),
        ];
    });
    let items = setup.client().items().await.unwrap();
    let summary: Vec<(String, DownloadItemStatus)> = items
        .iter()
        .map(|item| (item.download_id.clone(), item.status))
        .collect();
    assert_eq!(
        summary,
        [
            ("q1".to_owned(), DownloadItemStatus::Downloading),
            ("q2".to_owned(), DownloadItemStatus::Paused),
            ("q3".to_owned(), DownloadItemStatus::Queued),
            ("abc".to_owned(), DownloadItemStatus::Completed),
            ("abc".to_owned(), DownloadItemStatus::Failed),
        ],
        "a manually deleted one is left out"
    );
    assert_eq!(items[0].total_size, (1 << 32) + 1000);
    assert_eq!(items[0].remaining_time.unwrap().as_secs(), 10);
    assert_eq!(
        items[2].remaining_time.unwrap().as_secs(),
        13,
        "after the one ahead"
    );
    assert_eq!(items[3].output_path, "/data/completed/tv/Droned.S01E02");
}

#[tokio::test]
async fn an_nzb_is_appended_with_a_drone_id() {
    let mut setup = Setup::new().await;
    setup
        .settings
        .insert("olderTvPriority".to_owned(), json!(50));
    setup.settings.insert("addPaused".to_owned(), json!(true));
    let request = AddRequest {
        hash: String::new(),
        source: DownloadSource::Nzb(b"<nzb/>".to_vec()),
        recent: false,
        seed: SeedGoal::default(),
        file_name: "Droned.S01E01.nzb".to_owned(),
        series_tag_labels: Vec::new(),
    };
    let id = setup.client().add(&request).await.unwrap();
    assert_eq!(id.len(), 32);
    let params = &setup.calls("append")[0];
    assert_eq!(params[0], "Droned.S01E01.nzb");
    assert_eq!(params[1], "PG56Yi8+", "the NZB in base64");
    assert_eq!(
        (params[2].clone(), params[3].clone(), params[5].clone()),
        (json!("tv"), json!(50), json!(true))
    );
    assert_eq!(params[9], json!(["drone", id]));

    setup.with(|fake| fake.version = "15.0".to_owned());
    assert!(
        setup.client().add(&request).await.is_err(),
        "NZBGet 16 or newer"
    );
}

#[tokio::test]
async fn removal_finds_the_drone_id() {
    let setup = Setup::new().await;
    setup.with(|fake| {
        fake.queue = vec![queued("q1", 1, 0, 1)];
        fake.history = vec![finished("SUCCESS", "NONE")];
    });
    let client = setup.client();
    client.remove("q1", RemoveData::Delete).await.unwrap();
    client.remove("abc", RemoveData::Keep).await.unwrap();
    client.remove("9", RemoveData::Keep).await.unwrap();
    let edits: Vec<(Value, Value)> = setup
        .calls("editqueue")
        .into_iter()
        .map(|params| (params[0].clone(), params[3].clone()))
        .collect();
    assert_eq!(
        edits,
        [
            (json!("GroupFinalDelete"), json!(3)),
            (json!("HistoryDelete"), json!(9)),
            (json!("HistoryDelete"), json!(9)),
        ]
    );
}

#[tokio::test]
async fn the_test_checks_version_category_and_history() {
    let mut setup = Setup::new().await;
    assert!(
        setup.client().test().await.is_empty(),
        "a healthy NZBGet passes the test"
    );
    setup.with(|fake| fake.require_auth = true);
    assert_eq!(
        setup.client().test().await[0].message,
        "Authentication Failure"
    );
    setup
        .settings
        .insert("username".to_owned(), json!("nguser"));
    setup
        .settings
        .insert("password".to_owned(), json!("ngpass"));
    assert!(setup.client().test().await.is_empty(), "basic auth works");

    setup
        .settings
        .insert("tvCategory".to_owned(), json!("shows"));
    assert_eq!(
        setup.client().test().await[0].message,
        "Category does not exist"
    );
    setup.settings.insert("tvCategory".to_owned(), json!("tv"));
    setup.with(|fake| fake.config[3] = json!({"Name": "KeepHistory", "Value": "0"}));
    assert_eq!(
        setup.client().test().await[0].message,
        "NzbGet setting KeepHistory should be greater than 0"
    );
    let folders = setup.client().folders().await.unwrap();
    assert_eq!(folders.completed.as_deref(), Some("/data/completed/tv"));
    assert_eq!(folders.incomplete.as_deref(), Some("/data/intermediate"));
    // Without the category's folder appended, its jobs sit in the shared
    // destination: none is Denkeeper's alone.
    setup.with(|fake| {
        fake.config
            .push(json!({"Name": "AppendCategoryDir", "Value": "no"}))
    });
    let shared = setup.client().folders().await.unwrap();
    assert_eq!(shared.completed, None, "the shared destination isn't one");
}

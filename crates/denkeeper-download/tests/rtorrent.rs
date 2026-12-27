//! rTorrent against a fake XML-RPC endpoint (D81).
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// `allow-unwrap-in-tests` doesn't cover integration test files.
#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use denkeeper_download::{
    AddRequest, DownloadClient, DownloadItemStatus, DownloadSource, RemoveData, SeedGoal,
};
use serde_json::json;

const HASH: &str = "CBC2F069FE8BB2F544EAE707D75BCD3DE9DCF951";

/// One torrent as the fake keeps it.
#[derive(Clone)]
struct Torrent {
    name: String,
    hash: String,
    path: String,
    label: String,
    finished: bool,
    seed: String,
}

#[derive(Default)]
struct Fake {
    torrents: Vec<Torrent>,
    /// Every call: the method and its string parameters.
    calls: Vec<(String, Vec<String>)>,
    /// `(user, password)` required as basic auth.
    credentials: Option<String>,
}

type Shared = Arc<Mutex<Fake>>;

/// The `<string>` and `<base64>` parameters of a call, in order.
fn params(body: &str) -> (String, Vec<String>) {
    let method = body
        .split("<methodName>")
        .nth(1)
        .and_then(|rest| rest.split("</methodName>").next())
        .unwrap_or_default()
        .to_owned();
    let mut params = Vec::new();
    for piece in body.split("<value>").skip(1) {
        let inner = piece.split("</value>").next().unwrap_or_default();
        let text = inner
            .trim_start_matches("<string>")
            .trim_start_matches("<base64>")
            .trim_end_matches("</string>")
            .trim_end_matches("</base64>");
        params.push(text.replace("&amp;", "&"));
    }
    (method, params)
}

fn value(inner: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?><methodResponse><params><param><value>{inner}</value></param></params></methodResponse>"
    )
}

fn string(text: &str) -> String {
    format!("<string>{text}</string>")
}

async fn rpc(State(fake): State<Shared>, headers: HeaderMap, body: String) -> Response {
    let mut fake = fake.lock().unwrap();
    if let Some(expected) = &fake.credentials
        && headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(expected.as_str())
    {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    let (method, params) = params(&body);
    fake.calls.push((method.clone(), params.clone()));
    let answer = match method.as_str() {
        "system.client_version" => value(&string("0.9.8")),
        "d.multicall2" => {
            let rows: String = fake
                .torrents
                .iter()
                .map(|torrent| {
                    let finished = i32::from(torrent.finished);
                    format!(
                        "<value><array><data>{}{}{}{}<value><i8>1000</i8></value><value><i8>{}</i8></value>\
                         <value><i8>0</i8></value><value><i8>2500</i8></value><value><i8>1</i8></value>\
                         <value><i8>{}</i8></value><value><i8>{finished}</i8></value><value><i8>1</i8></value>{}</data></array></value>",
                        format_args!("<value>{}</value>", string(&torrent.name)),
                        format_args!("<value>{}</value>", string(&torrent.hash)),
                        format_args!("<value>{}</value>", string(&torrent.path)),
                        format_args!("<value>{}</value>", string(&torrent.label)),
                        if torrent.finished { 0 } else { 500 },
                        1 - finished,
                        format_args!("<value>{}</value>", string(&torrent.seed)),
                    )
                })
                .collect();
            value(&format!("<array><data>{rows}</data></array>"))
        }
        "load.start" | "load.raw_start" => {
            let label = params
                .iter()
                .find_map(|param| param.strip_prefix("d.custom1.set="))
                .unwrap_or_default()
                .to_owned();
            let seed = params
                .iter()
                .find_map(|param| param.strip_prefix("d.custom.set=sonarr_rs_seed,"))
                .unwrap_or_default()
                .to_owned();
            fake.torrents.push(Torrent {
                name: "Droned.S01E01".to_owned(),
                hash: HASH.to_owned(),
                path: "/downloads/Droned.S01E01".to_owned(),
                label,
                finished: false,
                seed,
            });
            value("<i4>0</i4>")
        }
        "d.name" => match fake.torrents.iter().find(|torrent| torrent.hash == params[0]) {
            Some(torrent) => value(&string(&torrent.name)),
            None => "<?xml version=\"1.0\"?><methodResponse><fault><value><struct>\
                     <member><name>faultCode</name><value><i4>-501</i4></value></member>\
                     <member><name>faultString</name><value><string>Could not find info-hash.</string></value></member>\
                     </struct></value></fault></methodResponse>"
                .to_owned(),
        },
        "d.custom1.set" => {
            let (hash, label) = (params[0].to_uppercase(), params[1].clone());
            if let Some(torrent) = fake.torrents.iter_mut().find(|torrent| torrent.hash == hash) {
                torrent.label.clone_from(&label);
            }
            value(&string(&label))
        }
        "d.views.push_back_unique" | "d.erase" => value("<i4>0</i4>"),
        _ => value("<i4>1</i4>"),
    };
    ([("content-type", "text/xml")], answer).into_response()
}

struct Setup {
    fake: Shared,
    port: u16,
}

impl Setup {
    async fn new() -> Self {
        let fake = Arc::new(Mutex::new(Fake::default()));
        let app = Router::new()
            .route("/RPC2", post(rpc))
            .with_state(Arc::clone(&fake));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self {
            fake,
            port: address.port(),
        }
    }

    fn client(&self, extra: serde_json::Value) -> DownloadClient {
        let mut settings = json!({"host": "127.0.0.1", "port": self.port});
        for (key, value) in extra.as_object().unwrap() {
            settings[key] = value.clone();
        }
        DownloadClient::new("RTorrent", settings.as_object().unwrap(), true).unwrap()
    }

    fn calls(&self, method: &str) -> Vec<Vec<String>> {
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

#[tokio::test]
async fn a_magnet_is_loaded_with_label_priority_and_seed_goal() {
    let setup = Setup::new().await;
    let client = setup.client(json!({"recentTvPriority": 3, "tvDirectory": "/tv"}));
    let id = client
        .add(&AddRequest {
            hash: HASH.to_lowercase(),
            source: DownloadSource::Magnet("magnet:?xt=urn:btih:cbc2".to_owned()),
            recent: true,
            seed: SeedGoal {
                ratio: Some(2.0),
                idle_minutes: Some(60),
            },
            file_name: "Droned.torrent".to_owned(),
            series_tag_labels: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(id, HASH);
    assert_eq!(
        setup.calls("load.start"),
        [vec![
            String::new(),
            "magnet:?xt=urn:btih:cbc2".to_owned(),
            "d.custom1.set=tv-sonarr".to_owned(),
            "d.priority.set=3".to_owned(),
            "d.directory.set=/tv".to_owned(),
            "d.custom.set=sonarr_rs_seed,2|60".to_owned(),
        ]]
    );
    let items = client.items().await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].download_id, HASH);
    assert_eq!(items[0].status, DownloadItemStatus::Downloading);
    assert_eq!(items[0].output_path, "/downloads/Droned.S01E01");
    assert!(
        !items[0].can_be_removed,
        "a downloading torrent cannot be removed: {:?}",
        items[0]
    );

    // Finished past its ratio goal (2.5 of 2): removable.
    setup.fake.lock().unwrap().torrents[0].finished = true;
    let items = client.items().await.unwrap();
    assert_eq!(items[0].status, DownloadItemStatus::Completed);
    assert!(
        items[0].can_be_removed,
        "a finished torrent past its ratio goal can be removed: {:?}",
        items[0]
    );

    client.mark_imported(HASH).await.unwrap();
    assert_eq!(
        setup.calls("d.views.push_back_unique")[0][1],
        "sonarr_imported"
    );
    client.remove(HASH, RemoveData::Keep).await.unwrap();
    assert_eq!(setup.calls("d.erase"), [vec![HASH.to_owned()]]);
}

#[tokio::test]
async fn other_labels_are_left_out_and_the_test_reads_the_version() {
    let setup = Setup::new().await;
    setup.fake.lock().unwrap().torrents.push(Torrent {
        name: "Movie".to_owned(),
        hash: "AA".to_owned(),
        path: "/downloads/Movie".to_owned(),
        label: "movies".to_owned(),
        finished: true,
        seed: String::new(),
    });
    let client = setup.client(json!({}));
    assert!(
        client.items().await.unwrap().is_empty(),
        "torrents with other labels are left out"
    );
    assert!(
        client.test().await.is_empty(),
        "a reachable rTorrent passes the test"
    );
    setup.fake.lock().unwrap().credentials = Some("Basic eDp5".to_owned());
    let failures = client.test().await;
    assert_eq!(failures[0].property_name, "Host", "{failures:?}");
    let authorized = setup.client(json!({"username": "x", "password": "y"}));
    assert!(
        authorized.test().await.is_empty(),
        "the right credentials pass the test"
    );
}

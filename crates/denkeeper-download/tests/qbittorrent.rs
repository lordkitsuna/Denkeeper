//! qBittorrent against a fake Web API, with cases from upstream's
//! `QBittorrentFixture`.
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// `allow-unwrap-in-tests` doesn't cover integration test files.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use denkeeper_download::{
    AddRequest, DownloadClient, DownloadItemStatus, DownloadSource, RemoveData, SeedGoal,
};
use serde_json::{Map, Value, json};

const HASH: &str = "CBC2F069FE8BB2F544EAE707D75BCD3DE9DCF951";

#[derive(Default)]
struct Fake {
    api_version: String,
    preferences: Value,
    torrents: Vec<Value>,
    categories: Map<String, Value>,
    /// Logins answer "Fails." for others.
    credentials: Option<(String, String)>,
    /// Requests and their form or query, in order.
    calls: Vec<(String, HashMap<String, String>)>,
    logins: usize,
    /// Answer `/torrents/add` with this status.
    add_status: Option<StatusCode>,
}

type Shared = Arc<Mutex<Fake>>;

fn decode(text: &str) -> HashMap<String, String> {
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (unescape(key), unescape(value)))
        .collect()
}

fn unescape(text: &str) -> String {
    let bytes = text.replace('+', " ").into_bytes();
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

/// Multipart fields (the file's content as its file name).
fn multipart_fields(body: &[u8]) -> HashMap<String, String> {
    let text = String::from_utf8_lossy(body);
    let mut fields = HashMap::new();
    for part in text.split("------denkeeper-boundary-7d3a9c") {
        let Some((head, value)) = part.split_once("\r\n\r\n") else {
            continue;
        };
        let Some(name) = head
            .split("name=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
        else {
            continue;
        };
        let value = match head
            .split("filename=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
        {
            Some(file) => file.to_owned(),
            None => value.trim_end_matches("\r\n").to_owned(),
        };
        fields.insert(name.to_owned(), value);
    }
    fields
}

async fn api(
    State(fake): State<Shared>,
    Path(path): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut fake = fake.lock().unwrap();
    let content_type = headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let mut fields = decode(query.as_deref().unwrap_or_default());
    if content_type.starts_with("multipart/") {
        fields.extend(multipart_fields(&body));
    } else {
        fields.extend(decode(&String::from_utf8_lossy(&body)));
    }
    if path == "auth/login" {
        fake.logins += 1;
        let ok = fake.credentials.as_ref().is_none_or(|(user, password)| {
            fields.get("username") == Some(user) && fields.get("password") == Some(password)
        });
        return if ok {
            ([("set-cookie", "SID=fake; HttpOnly; path=/")], "Ok.").into_response()
        } else {
            "Fails.".into_response()
        };
    }
    if fake.credentials.is_some()
        && headers.get("cookie").and_then(|value| value.to_str().ok()) != Some("SID=fake")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    fake.calls.push((path.clone(), fields.clone()));
    match path.as_str() {
        "app/webapiVersion" => fake.api_version.clone().into_response(),
        "app/preferences" => fake.preferences.to_string().into_response(),
        "torrents/info" => {
            let category = fields.get("category");
            let listed: Vec<&Value> = fake
                .torrents
                .iter()
                .filter(|torrent| category.is_none_or(|c| torrent["category"] == c.as_str()))
                .collect();
            json!(listed).to_string().into_response()
        }
        "torrents/properties" => {
            let hash = fields.get("hash").cloned().unwrap_or_default();
            match fake.torrents.iter().find(|torrent| torrent["hash"] == hash.as_str()) {
                Some(torrent) => json!({"save_path": torrent["save_path"], "seeding_time": torrent["_seeding_time"]})
                    .to_string()
                    .into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }
        "torrents/categories" => Value::Object(fake.categories.clone())
            .to_string()
            .into_response(),
        "torrents/createCategory" => {
            let name = fields.get("category").cloned().unwrap_or_default();
            fake.categories
                .insert(name.clone(), json!({"name": name, "savePath": ""}));
            StatusCode::OK.into_response()
        }
        "torrents/add" => {
            if let Some(status) = fake.add_status {
                return status.into_response();
            }
            fake.torrents.push(json!({"hash": HASH.to_lowercase(), "name": "added", "category": fields.get("category"), "state": "downloading"}));
            "Ok.".into_response()
        }
        _ => StatusCode::OK.into_response(),
    }
}

struct Setup {
    fake: Shared,
    settings: Map<String, Value>,
}

impl Setup {
    async fn new() -> Self {
        let fake: Shared = Arc::new(Mutex::new(Fake {
            api_version: "2.11.2".to_owned(),
            preferences: json!({"save_path": "/downloads", "dht": true, "queueing_enabled": true}),
            categories: Map::new(),
            ..Fake::default()
        }));
        let router = Router::new()
            .route("/api/v2/{*path}", any(api))
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address: SocketAddr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let settings =
            json!({"host": "127.0.0.1", "port": address.port(), "tvCategory": "tv-sonarr"})
                .as_object()
                .unwrap()
                .clone();
        Self { fake, settings }
    }

    fn client(&self) -> DownloadClient {
        DownloadClient::new("QBittorrent", &self.settings, true).unwrap()
    }

    fn with(&self, change: impl FnOnce(&mut Fake)) {
        change(&mut self.fake.lock().unwrap());
    }

    fn calls(&self, path: &str) -> Vec<HashMap<String, String>> {
        self.fake
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(called, _)| called == path)
            .map(|(_, fields)| fields.clone())
            .collect()
    }

    fn set(&mut self, name: &str, value: Value) {
        self.settings.insert(name.to_owned(), value);
    }
}

fn torrent(state: &str) -> Value {
    json!({
        "hash": HASH.to_lowercase(), "name": "Droned.S01E01.Pilot.1080p.WEB-DL-DRONE",
        "size": 1000, "progress": 0.5, "eta": 60, "state": state, "category": "tv-sonarr",
        "save_path": "/downloads/tv-sonarr",
        "content_path": "/downloads/tv-sonarr/Droned.S01E01.Pilot.1080p.WEB-DL-DRONE",
        "root_path": "", "ratio": 0.5, "ratio_limit": -2, "seeding_time_limit": -2,
        "inactive_seeding_time_limit": -2, "last_activity": 0, "added_on": 1_700_000_000
    })
}

fn add_request(source: DownloadSource) -> AddRequest {
    AddRequest {
        hash: HASH.to_owned(),
        source,
        recent: true,
        seed: SeedGoal::default(),
        file_name: "Droned.S01E01.torrent".to_owned(),
        series_tag_labels: vec!["anime".to_owned()],
    }
}

#[tokio::test]
async fn states_map_as_upstream() {
    let setup = Setup::new().await;
    let cases = [
        ("downloading", DownloadItemStatus::Downloading),
        ("stalledDL", DownloadItemStatus::Warning),
        ("queuedDL", DownloadItemStatus::Queued),
        ("pausedDL", DownloadItemStatus::Paused),
        ("stoppedUP", DownloadItemStatus::Completed),
        ("uploading", DownloadItemStatus::Completed),
        ("error", DownloadItemStatus::Warning),
        ("missingFiles", DownloadItemStatus::Warning),
        ("metaDL", DownloadItemStatus::Queued),
        ("checkingUP", DownloadItemStatus::Queued),
    ];
    for (state, expected) in cases {
        setup.with(|fake| fake.torrents = vec![torrent(state)]);
        let items = setup.client().items().await.unwrap();
        assert_eq!(items[0].status, expected, "{state}");
    }
    setup.with(|fake| fake.torrents = vec![torrent("uploading")]);
    let item = &setup.client().items().await.unwrap()[0];
    assert_eq!(item.download_id, HASH);
    assert_eq!(
        item.output_path,
        "/downloads/tv-sonarr/Droned.S01E01.Pilot.1080p.WEB-DL-DRONE"
    );
    assert_eq!(
        item.remaining_time,
        Some(Duration::ZERO),
        "completed: no time left"
    );
    assert_eq!(item.remaining_size, 500);
}

#[tokio::test]
async fn a_completed_torrent_without_its_own_folder_warns() {
    let setup = Setup::new().await;
    let mut flat = torrent("uploading");
    flat["content_path"] = json!("/downloads/tv-sonarr");
    setup.with(|fake| fake.torrents = vec![flat]);
    let item = &setup.client().items().await.unwrap()[0];
    assert_eq!(item.status, DownloadItemStatus::Warning);
    assert!(
        item.message
            .as_deref()
            .unwrap()
            .starts_with("Unable to Import."),
        "a flat completed torrent warns that it cannot be imported: {:?}",
        item.message
    );
    // qBittorrent 5's root path wins.
    let mut wrapped = torrent("uploading");
    wrapped["content_path"] = json!("/downloads/tv-sonarr/Show/show.rar");
    wrapped["root_path"] = json!("/downloads/tv-sonarr/Show");
    setup.with(|fake| fake.torrents = vec![wrapped]);
    assert_eq!(
        setup.client().items().await.unwrap()[0].output_path,
        "/downloads/tv-sonarr/Show"
    );
}

#[tokio::test]
async fn a_finished_torrent_past_its_ratio_can_be_removed() {
    let setup = Setup::new().await;
    let mut done = torrent("stoppedUP");
    done["ratio"] = json!(2.0);
    done["ratio_limit"] = json!(1.0);
    let mut seeding = done.clone();
    seeding["state"] = json!("uploading");
    setup.with(|fake| fake.torrents = vec![done]);
    assert!(
        setup.client().items().await.unwrap()[0].can_be_removed,
        "a finished torrent past its ratio limit can be removed"
    );
    setup.with(|fake| fake.torrents = vec![seeding]);
    assert!(
        !setup.client().items().await.unwrap()[0].can_be_removed,
        "still seeding"
    );

    // The global seeding time, from the torrent's properties.
    let mut timed = torrent("stoppedUP");
    timed["_seeding_time"] = json!(7200);
    setup.with(|fake| {
        fake.torrents = vec![timed];
        fake.preferences["max_seeding_time_enabled"] = json!(true);
        fake.preferences["max_seeding_time"] = json!(60);
    });
    assert!(
        setup.client().items().await.unwrap()[0].can_be_removed,
        "a finished torrent past its seeding time can be removed"
    );
}

#[tokio::test]
async fn a_magnet_is_added_with_category_limits_priority_and_tags() {
    let mut setup = Setup::new().await;
    setup.set("recentTvPriority", json!(1));
    setup.set("addSeriesTags", json!(true));
    setup.set("contentLayout", json!(2));
    let mut request = add_request(DownloadSource::Magnet(
        "magnet:?xt=urn:btih:cbc2f069fe8bb2f544eae707d75bcd3de9dcf951&tr=udp://t".to_owned(),
    ));
    request.seed = SeedGoal {
        ratio: Some(2.0),
        idle_minutes: Some(60),
    };
    let id = setup.client().add(&request).await.unwrap();
    assert_eq!(id, HASH);
    let added = &setup.calls("torrents/add")[0];
    assert_eq!(
        added["urls"],
        "magnet:?xt=urn:btih:cbc2f069fe8bb2f544eae707d75bcd3de9dcf951&tr=udp://t"
    );
    assert_eq!(added["category"], "tv-sonarr");
    assert_eq!(
        added["stopped"], "false",
        "API 2.11: 'stopped' rather than 'paused'"
    );
    assert_eq!(added["contentLayout"], "Subfolder");
    assert_eq!(
        (
            added["ratioLimit"].as_str(),
            added["seedingTimeLimit"].as_str()
        ),
        ("2", "60")
    );
    assert_eq!(
        setup.calls("torrents/topPrio")[0]["hashes"],
        HASH.to_lowercase()
    );
    assert_eq!(setup.calls("torrents/addTags")[0]["tags"], "anime");
    assert!(
        setup.calls("torrents/setShareLimits").is_empty(),
        "the add set them"
    );
}

#[tokio::test]
async fn older_apis_get_limits_afterwards_and_paused() {
    let mut setup = Setup::new().await;
    setup.with(|fake| fake.api_version = "2.8.0".to_owned());
    setup.set("initialState", json!(2));
    setup.set("seedTimeType", json!(1));
    let mut request = add_request(DownloadSource::TorrentFile(b"d4:infod4:name1:xee".to_vec()));
    request.seed = SeedGoal {
        ratio: Some(1.5),
        idle_minutes: None,
    };
    setup.client().add(&request).await.unwrap();
    let added = &setup.calls("torrents/add")[0];
    assert_eq!(
        added["torrents"], "Droned.S01E01.torrent",
        "uploaded as a file"
    );
    assert_eq!(added["paused"], "true");
    assert!(
        !added.contains_key("ratioLimit"),
        "older APIs get the ratio limit in a later call: {added:?}"
    );
    let limits = &setup.calls("torrents/setShareLimits")[0];
    assert_eq!(
        (
            limits["ratioLimit"].as_str(),
            limits["seedingTimeLimit"].as_str()
        ),
        ("1.5", "-2"),
        "inactive needs API 2.9.2: total, and -2 for the goal not set"
    );
}

#[tokio::test]
async fn a_conflict_rejects_the_release() {
    let setup = Setup::new().await;
    setup.with(|fake| fake.add_status = Some(StatusCode::CONFLICT));
    let error = setup
        .client()
        .add(&add_request(DownloadSource::TorrentFile(vec![1])))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("conflict"), "{error}");
}

#[tokio::test]
async fn logins_are_cookies_renewed_when_refused() {
    let mut setup = Setup::new().await;
    setup.with(|fake| fake.credentials = Some(("me".to_owned(), "secret".to_owned())));
    setup.set("username", json!("me"));
    setup.set("password", json!("secret"));
    let client = setup.client();
    client.items().await.unwrap();
    client.items().await.unwrap();
    assert_eq!(setup.fake.lock().unwrap().logins, 1, "the cookie is kept");
    // A clone (what the server keeps between polls) shares the session.
    let kept = client.clone();
    kept.items().await.unwrap();
    assert_eq!(
        setup.fake.lock().unwrap().logins,
        1,
        "clones share the cookie"
    );

    setup.set("password", json!("wrong"));
    let failures = setup.client().test().await;
    assert_eq!(failures[0].property_name, "Username");
    assert_eq!(failures[0].message, "Authentication Failure");
}

#[tokio::test]
async fn the_test_creates_categories_and_flags_settings() {
    let mut setup = Setup::new().await;
    setup.set("tvImportedCategory", json!("tv-done"));
    assert!(
        setup.client().test().await.is_empty(),
        "a qBittorrent with default settings passes the test"
    );
    let categories: Vec<String> = setup
        .fake
        .lock()
        .unwrap()
        .categories
        .keys()
        .cloned()
        .collect();
    assert!(
        categories.contains(&"tv-sonarr".to_owned()) && categories.contains(&"tv-done".to_owned()),
        "the test creates both categories: {categories:?}"
    );

    setup.set("olderTvPriority", json!(1));
    setup.with(|fake| fake.preferences["queueing_enabled"] = json!(false));
    let failures = setup.client().test().await;
    assert_eq!(failures[0].property_name, "OlderTvPriority");
    assert_eq!(failures[0].message, "Queueing Not Enabled");

    setup.set("olderTvPriority", json!(0));
    setup.with(|fake| {
        fake.preferences["max_ratio_enabled"] = json!(true);
        fake.preferences["max_ratio_act"] = json!(1);
    });
    let failures = setup.client().test().await;
    assert!(
        failures[0]
            .message
            .starts_with("qBittorrent is configured to remove torrents"),
        "removing at the ratio limit is flagged: {failures:?}"
    );

    setup.set("tvCategory", json!(""));
    setup.with(|fake| fake.preferences["max_ratio_enabled"] = json!(false));
    let failures = setup.client().test().await;
    assert_eq!(
        (failures[0].message.as_str(), failures[0].is_warning),
        ("Category is recommended", true)
    );
}

#[tokio::test]
async fn removing_and_marking_imported() {
    let mut setup = Setup::new().await;
    setup.set("tvImportedCategory", json!("tv-done"));
    let client = setup.client();
    client.remove(HASH, RemoveData::Delete).await.unwrap();
    let removed = &setup.calls("torrents/delete")[0];
    assert_eq!(
        (removed["hashes"].as_str(), removed["deleteFiles"].as_str()),
        (HASH.to_lowercase().as_str(), "true")
    );
    client.mark_imported(HASH).await.unwrap();
    assert_eq!(
        setup.calls("torrents/setCategory")[0]["category"],
        "tv-done"
    );
}

/// A category without a save path of its own falls back to the default
/// save path, which holds every category: none is Denkeeper's alone.
#[tokio::test]
async fn a_category_without_its_own_save_path_has_no_completed_folder() {
    let setup = Setup::new().await;
    setup.with(|fake| {
        fake.categories.insert(
            "tv-sonarr".to_owned(),
            json!({"name": "tv-sonarr", "savePath": ""}),
        );
    });
    let folders = setup.client().folders().await.unwrap();
    assert_eq!(folders.completed, None, "the default save path isn't one");
}

#[tokio::test]
async fn folders_follow_the_category_save_path() {
    let setup = Setup::new().await;
    let mut other = torrent("uploading");
    other["category"] = json!("movies");
    other["name"] = json!("Some.Movie");
    setup.with(|fake| {
        fake.categories.insert(
            "tv-sonarr".to_owned(),
            json!({"name": "tv-sonarr", "savePath": "tv"}),
        );
        fake.torrents = vec![torrent("uploading"), other];
        fake.preferences["temp_path_enabled"] = json!(true);
        fake.preferences["temp_path"] = json!("/incomplete");
    });
    let folders = setup.client().folders().await.unwrap();
    assert_eq!(folders.completed.as_deref(), Some("/downloads/tv"));
    assert_eq!(folders.incomplete.as_deref(), Some("/incomplete"));
    assert_eq!(folders.all_names.len(), 2);
    assert!(
        folders.foreign_in_completed.is_empty(),
        "the movie is elsewhere"
    );
}

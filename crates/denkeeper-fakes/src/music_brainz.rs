//! A fake MusicBrainz for tests: JSON per path and query (without
//! `fmt`, parameters sorted), error statuses first when told, and every
//! request recorded with its User-Agent. Outside `/ws/2` it also stands
//! in for the Cover Art Archive and fanart.tv, with bytes per key.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::Value;

/// One request as the fake saw it: the route key and the User-Agent.
#[derive(Debug, Clone)]
pub struct Seen {
    pub key: String,
    pub user_agent: String,
}

#[derive(Default)]
struct State {
    routes: HashMap<String, Value>,
    bytes: HashMap<String, Vec<u8>>,
    script: VecDeque<StatusCode>,
    seen: Vec<Seen>,
}

#[derive(Clone)]
pub struct FakeMusicBrainz {
    pub base_url: String,
    state: Arc<Mutex<State>>,
}

/// `path?a=1&b=2`: the query decoded, without `fmt`, sorted.
///
/// # Panics
///
/// When the query has a `%` escape that isn't hex, or decodes to bytes
/// that aren't UTF-8.
pub fn route_key(path: &str, query: &str) -> String {
    let mut pairs: Vec<(String, String)> = url_pairs(query)
        .into_iter()
        .filter(|(name, _)| name != "fmt")
        .collect();
    pairs.sort();
    let query: Vec<String> = pairs
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    format!("{path}?{}", query.join("&"))
}

fn url_pairs(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(name), decode(value))
        })
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[at + 1..at + 3]).expect("a text escape");
            out.push(u8::from_str_radix(hex, 16).expect("a hex escape"));
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).expect("a UTF-8 query")
}

impl FakeMusicBrainz {
    /// Starts the fake on a free port of `127.0.0.1`; [`Self::base_url`]
    /// ends in `/ws/2`.
    ///
    /// # Panics
    ///
    /// When no local port can be bound.
    pub async fn start() -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap| {
            let state = shared.clone();
            async move { answer(&state, &uri, &headers) }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a local port for the fake MusicBrainz");
        let base_url = format!(
            "http://{}/ws/2",
            listener
                .local_addr()
                .expect("the fake MusicBrainz's address")
        );
        tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("the fake MusicBrainz serves");
        });
        Self { base_url, state }
    }

    /// Serves `body` for `key` (see [`route_key`]; the path without
    /// `/ws/2`).
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn serve(&self, key: &str, body: Value) {
        self.state
            .lock()
            .expect("fake state")
            .routes
            .insert(key.to_owned(), body);
    }

    /// Serves `body` as an image for `key` (the full path, `?`, the
    /// query).
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn serve_bytes(&self, key: &str, body: &[u8]) {
        self.state
            .lock()
            .expect("fake state")
            .bytes
            .insert(key.to_owned(), body.to_vec());
    }

    /// The fake's address without `/ws/2`, for the other services.
    pub fn root_url(&self) -> String {
        self.base_url.trim_end_matches("/ws/2").to_owned()
    }

    /// Answers the next requests with `statuses`, one each, before
    /// serving routes again.
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn fail_next(&self, statuses: &[StatusCode]) {
        self.state
            .lock()
            .expect("fake state")
            .script
            .extend(statuses.iter().copied());
    }

    /// Every request so far, oldest first.
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn seen(&self) -> Vec<Seen> {
        self.state.lock().expect("fake state").seen.clone()
    }

    /// Serves a release group (`group`, with its `id`) as a lookup
    /// answers it, and `releases` as one page of its releases' browse.
    ///
    /// # Panics
    ///
    /// When `group` has no text `id`.
    pub fn serve_release_group(&self, group: Value, releases: Vec<Value>) {
        let id = group["id"].as_str().expect("a release group id").to_owned();
        let count = releases.len();
        self.serve(&format!("/release-group/{id}?inc=artist-credits"), group);
        self.serve(
            &format!(
                "/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group={id}"
            ),
            serde_json::json!({"release-count": count, "release-offset": 0, "releases": releases}),
        );
    }

    /// Serves a release (with its `id`) as a lookup by id answers it.
    ///
    /// # Panics
    ///
    /// When `release` has no text `id`.
    pub fn serve_release(&self, release: Value) {
        let id = release["id"].as_str().expect("a release id").to_owned();
        self.serve(
            &format!("/release/{id}?inc=media+recordings+artist-credits+labels+release-groups"),
            release,
        );
    }

    /// Serves `groups` as the release group search for `query` (as the
    /// client sends it, escaped).
    pub fn serve_release_group_search(&self, query: &str, groups: Vec<Value>) {
        self.serve(
            &format!("/release-group?limit=25&query={query}"),
            serde_json::json!({ "release-groups": groups }),
        );
    }
}

fn answer(state: &Mutex<State>, uri: &Uri, headers: &HeaderMap) -> Response {
    let mut state = state.lock().expect("fake state");
    let path = uri.path().trim_start_matches("/ws/2");
    let key = route_key(path, uri.query().unwrap_or_default());
    state.seen.push(Seen {
        key: key.clone(),
        user_agent: headers
            .get("user-agent")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned(),
    });
    if let Some(status) = state.script.pop_front() {
        return (status, "{\"error\": \"slow down\"}").into_response();
    }
    if let Some(bytes) = state.bytes.get(&key) {
        return bytes.clone().into_response();
    }
    match state.routes.get(&key) {
        Some(body) => axum::Json(body.clone()).into_response(),
        None => (StatusCode::NOT_FOUND, "{\"error\": \"Not Found\"}").into_response(),
    }
}

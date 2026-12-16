//! A fake TMDB for tests: serves JSON from a map the test can change, can be
//! told to answer with error statuses first, and records every request.
// Shared by several test binaries; each uses only part of it.
#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::Value;

/// One request as the fake saw it.
#[derive(Debug, Clone)]
pub struct Seen {
    pub path: String,
    pub query: String,
    pub authorization: Option<String>,
}

#[derive(Default)]
struct State {
    routes: HashMap<String, Value>,
    /// Statuses to answer with before serving routes, one per request.
    script: VecDeque<StatusCode>,
    seen: Vec<Seen>,
}

#[derive(Clone)]
pub struct FakeTmdb {
    pub base_url: String,
    state: Arc<Mutex<State>>,
}

impl FakeTmdb {
    pub async fn start() -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap| {
            let state = shared.clone();
            async move { answer(&state, &uri, &headers) }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { base_url, state }
    }

    pub fn serve(&self, path: &str, body: Value) {
        self.state
            .lock()
            .unwrap()
            .routes
            .insert(path.to_owned(), body);
    }

    pub fn forget(&self, path: &str) {
        self.state.lock().unwrap().routes.remove(path);
    }

    pub fn fail_next(&self, statuses: &[StatusCode]) {
        self.state
            .lock()
            .unwrap()
            .script
            .extend(statuses.iter().copied());
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.state.lock().unwrap().seen.clone()
    }
}

fn answer(state: &Mutex<State>, uri: &Uri, headers: &HeaderMap) -> Response {
    let mut state = state.lock().unwrap();
    state.seen.push(Seen {
        path: uri.path().to_owned(),
        query: uri.query().unwrap_or_default().to_owned(),
        authorization: headers
            .get("authorization")
            .map(|value| value.to_str().unwrap().to_owned()),
    });
    if let Some(status) = state.script.pop_front() {
        let body = r#"{"status_code":25,"status_message":"Scripted failure."}"#;
        return (status, [("retry-after", "0")], body).into_response();
    }
    match state.routes.get(uri.path()) {
        Some(body) => axum::Json(body.clone()).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            r#"{"status_code":34,"status_message":"The resource you requested could not be found."}"#,
        )
            .into_response(),
    }
}

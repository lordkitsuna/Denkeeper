//! A fake webhook receiver: records every request and answers with a
//! status the test sets, or with JSON set for a path.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use serde_json::Value;

/// One request as received.
#[derive(Debug, Clone)]
pub struct Received {
    pub method: String,
    pub path: String,
    pub headers: HeaderMap,
    pub body: Value,
}

#[derive(Default)]
pub struct Fake {
    pub status: Option<StatusCode>,
    pub received: Vec<Received>,
    /// JSON answered for a path (`/Library/MediaFolders`), with 200.
    pub replies: HashMap<String, Value>,
}

pub type Shared = Arc<Mutex<Fake>>;

async fn receive(
    State(fake): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut fake = fake.lock().expect("fake state");
    fake.received.push(Received {
        method: method.to_string(),
        path: uri.path().to_owned(),
        headers,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    });
    if let Some(reply) = fake.replies.get(uri.path()) {
        return Json(reply.clone()).into_response();
    }
    fake.status
        .unwrap_or(StatusCode::NO_CONTENT)
        .into_response()
}

pub struct FakeReceiver {
    pub state: Shared,
    pub port: u16,
}

impl FakeReceiver {
    /// Starts the fake on a free port of `127.0.0.1`; it answers 204
    /// until told otherwise.
    ///
    /// # Panics
    ///
    /// When no local port can be bound.
    pub async fn start() -> Self {
        let state: Shared = Arc::default();
        let app = Router::new()
            .route("/{*path}", any(receive))
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address: SocketAddr = listener.local_addr().expect("address");
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self {
            state,
            port: address.port(),
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// Answers every request with `status` from now on.
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn answer(&self, status: StatusCode) {
        self.state.lock().expect("fake state").status = Some(status);
    }

    /// Answers `path` with `body` and 200 from now on.
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn reply(&self, path: &str, body: Value) {
        self.state
            .lock()
            .expect("fake state")
            .replies
            .insert(path.to_owned(), body);
    }

    /// Every request so far, oldest first.
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn received(&self) -> Vec<Received> {
        self.state.lock().expect("fake state").received.clone()
    }
}

//! A fake Transmission RPC server: the session-id handshake, basic auth
//! and the methods Denkeeper calls.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::Mutex;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing::post;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;

const SESSION: &str = "fake-session";

/// The fake's state: what it answers and what it was asked.
#[derive(Default)]
pub struct Fake {
    pub version: String,
    pub config: Map<String, Value>,
    pub torrents: Vec<Value>,
    /// `(user, password)` the fake requires, as basic auth.
    pub credentials: Option<(String, String)>,
    pub calls: Vec<(String, Value)>,
    pub handshakes: usize,
}

pub type Shared = Arc<Mutex<Fake>>;

async fn rpc(
    State(fake): State<Shared>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    let mut fake = fake.lock().expect("fake state");
    if let Some((user, password)) = &fake.credentials {
        let expected = format!("Basic {}", base64(&format!("{user}:{password}")));
        if headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            != Some(&expected)
        {
            return StatusCode::UNAUTHORIZED.into_response();
        }
    }
    if headers
        .get("x-transmission-session-id")
        .and_then(|value| value.to_str().ok())
        != Some(SESSION)
    {
        fake.handshakes += 1;
        return (
            StatusCode::CONFLICT,
            [("X-Transmission-Session-Id", SESSION)],
        )
            .into_response();
    }
    let Some(Json(body)) = body else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let method = body["method"].as_str().unwrap_or_default().to_owned();
    let arguments = body.get("arguments").cloned().unwrap_or(Value::Null);
    fake.calls.push((method.clone(), arguments.clone()));
    let answer = match method.as_str() {
        "session-get" => {
            let mut config = fake.config.clone();
            config.insert("version".to_owned(), json!(fake.version));
            Value::Object(config)
        }
        "torrent-get" => {
            let ids: Vec<String> = arguments["ids"]
                .as_array()
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| id.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let torrents: Vec<Value> = fake
                .torrents
                .iter()
                .filter(|torrent| {
                    ids.is_empty()
                        || ids
                            .iter()
                            .any(|id| torrent["hashString"].as_str() == Some(id))
                })
                .cloned()
                .collect();
            json!({ "torrents": torrents })
        }
        "torrent-add" | "torrent-remove" | "torrent-set" | "queue-move-top" => json!({}),
        _ => return Json(json!({ "result": "method name not recognized" })).into_response(),
    };
    Json(json!({ "result": "success", "arguments": answer })).into_response()
}

fn base64(text: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let data = text.as_bytes();
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let bytes = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let joined = (u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]);
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(char::from(
                    ALPHABET[((joined >> (18 - 6 * index)) & 0x3f) as usize],
                ));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A running fake, answering on `127.0.0.1:port` under `/transmission/rpc`,
/// as Transmission 4.0.6 with download dir `C:/Downloads/Finished/transmission`.
pub struct FakeTransmission {
    pub state: Shared,
    pub port: u16,
}

impl FakeTransmission {
    /// Starts the fake on a free port of `127.0.0.1`.
    ///
    /// # Panics
    ///
    /// When no local port can be bound.
    pub async fn start() -> Self {
        let mut config = Map::new();
        config.insert(
            "download-dir".to_owned(),
            json!("C:/Downloads/Finished/transmission"),
        );
        config.insert("incomplete-dir".to_owned(), Value::Null);
        config.insert("incomplete-dir-enabled".to_owned(), json!(false));
        let state = Arc::new(Mutex::new(Fake {
            version: "4.0.6".to_owned(),
            config,
            ..Fake::default()
        }));
        let app = Router::new()
            .route("/transmission/rpc", post(rpc))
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

    /// Changes what the fake answers, or reads what it was asked.
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn with(&self, change: impl FnOnce(&mut Fake)) {
        change(&mut self.state.lock().expect("fake state"));
    }

    /// The arguments of every call to `method`, in order.
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn calls(&self, method: &str) -> Vec<Value> {
        let fake = self.state.lock().expect("fake state");
        fake.calls
            .iter()
            .filter(|(name, _)| name == method)
            .map(|(_, arguments)| arguments.clone())
            .collect()
    }

    /// Settings for a client of this fake, with the category blank.
    ///
    /// # Panics
    ///
    /// Never: the settings are written as a JSON object.
    pub fn settings(&self) -> Map<String, Value> {
        let settings = json!({
            "host": "127.0.0.1",
            "port": self.port,
            "urlBase": "/transmission/",
            "tvCategory": "",
        });
        settings.as_object().expect("an object").clone()
    }
}

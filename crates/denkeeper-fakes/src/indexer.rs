//! A fake Newznab/Torznab indexer: on any path, answers `t=caps` with its caps document
//! and every other request with its feed, and records each request.

use std::sync::Arc;
use std::sync::Mutex;

use axum::Router;
use axum::extract::RawQuery;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing::get;

#[derive(Default)]
pub struct FakeState {
    pub caps: String,
    pub feed: String,
    /// Feeds by a query fragment they answer (`season=1`), tried in order
    /// before `feed`.
    pub feeds_for: Vec<(String, String)>,
    /// Requests' query strings, in order.
    pub requests: Vec<String>,
    /// A status to answer everything with instead.
    pub status: Option<u16>,
    /// Torrent files served under `/download/{name}`; any other name
    /// answers 404.
    pub files: Vec<(String, Vec<u8>)>,
    /// A status to answer every `/download/{name}` with instead.
    pub download_status: Option<u16>,
}

pub struct FakeIndexer {
    pub state: Arc<Mutex<FakeState>>,
    pub port: u16,
}

pub const DEFAULT_CAPS: &str = r#"<caps>
  <limits max="100" default="100"/>
  <searching>
    <search available="yes" supportedParams="q"/>
    <tv-search available="yes" supportedParams="q,season,ep,tvdbid,tmdbid,imdbid"/>
  </searching>
  <categories>
    <category id="5000" name="TV"><subcat id="5040" name="HD"/><subcat id="5070" name="Anime"/></category>
  </categories>
</caps>"#;

async fn api(State(state): State<Arc<Mutex<FakeState>>>, RawQuery(query): RawQuery) -> Response {
    let query = query.unwrap_or_default();
    let mut state = state.lock().expect("fake state");
    state.requests.push(query.clone());
    if let Some(status) = state.status {
        let status = StatusCode::from_u16(status).expect("a status");
        return (status, "unavailable").into_response();
    }
    let body = if query.contains("t=caps") {
        state.caps.clone()
    } else {
        state
            .feeds_for
            .iter()
            .find(|(fragment, _)| query.contains(fragment.as_str()))
            .map_or_else(|| state.feed.clone(), |(_, feed)| feed.clone())
    };
    (
        [("content-type", "application/rss+xml; charset=utf-8")],
        body,
    )
        .into_response()
}

async fn download(
    State(state): State<Arc<Mutex<FakeState>>>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Response {
    let state = state.lock().expect("fake state");
    if let Some(status) = state.download_status {
        let status = StatusCode::from_u16(status).expect("a status");
        return (status, "unavailable").into_response();
    }
    match state.files.iter().find(|(file, _)| *file == name) {
        Some((_, bytes)) => (
            [("content-type", "application/x-bittorrent")],
            bytes.clone(),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

impl FakeIndexer {
    /// Starts the fake on a free port of `127.0.0.1`, with
    /// [`DEFAULT_CAPS`] and an empty feed.
    ///
    /// # Panics
    ///
    /// When no local port can be bound.
    pub async fn start() -> Self {
        let state = Arc::new(Mutex::new(FakeState {
            caps: DEFAULT_CAPS.to_owned(),
            ..FakeState::default()
        }));
        let app = Router::new()
            .route("/download/{name}", get(download))
            .fallback(api)
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("address").port();
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { state, port }
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Changes what the fake answers, or reads what it was asked.
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn with(&self, change: impl FnOnce(&mut FakeState)) {
        change(&mut self.state.lock().expect("fake state"));
    }

    /// Every request's query string so far, oldest first.
    ///
    /// # Panics
    ///
    /// When a request handler panicked while holding the fake's state.
    pub fn requests(&self) -> Vec<String> {
        self.state.lock().expect("fake state").requests.clone()
    }
}

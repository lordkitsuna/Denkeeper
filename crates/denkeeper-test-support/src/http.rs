//! API requests as the server's tests send them: one request through the
//! router in process, with a JSON body if any, and the answer with its
//! body read as JSON.

use axum::Router;
use axum::body::{self, Body};
use axum::http::{Request, StatusCode, header};
use serde_json::Value;
use tower::ServiceExt;

use crate::app::KEY;

/// The most of an answer's body read, in bytes.
const BODY_LIMIT: usize = 1 << 20;

/// An API answer.
pub struct Reply {
    pub status: StatusCode,
    pub location: Option<String>,
    /// `Value::Null` for an empty body.
    pub body: Value,
}

/// Who a request comes from: the API key it presents and, when set, the
/// `User-Agent` it sends (commands record it as `clientUserAgent`, queue
/// removals as their source).
#[derive(Debug, Clone, Copy)]
pub struct Caller {
    pub api_key: &'static str,
    pub user_agent: Option<&'static str>,
}

impl Caller {
    /// [`KEY`], and no `User-Agent`.
    pub const DEFAULT: Self = Self {
        api_key: KEY,
        user_agent: None,
    };

    /// Sends `method uri`, with `body` as JSON if any, and reads the
    /// answer.
    ///
    /// # Panics
    ///
    /// When the request can't be built, the router fails, or the answer's
    /// body is over 1 MiB or isn't JSON (the message shows the body).
    pub async fn send(self, app: &Router, method: &str, uri: &str, body: Option<Value>) -> Reply {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header("X-Api-Key", self.api_key);
        if let Some(agent) = self.user_agent {
            request = request.header(header::USER_AGENT, agent);
        }
        let body = match body {
            Some(json) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        let response = app
            .clone()
            .oneshot(request.body(body).expect("a valid request"))
            .await
            .expect("the router answers");
        let status = response.status();
        let location = response
            .headers()
            .get(header::LOCATION)
            .map(|value| value.to_str().expect("a text Location").to_owned());
        let bytes = body::to_bytes(response.into_body(), BODY_LIMIT)
            .await
            .expect("a body within the limit");
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                panic!(
                    "{status}: not JSON ({error}): {}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        Reply {
            status,
            location,
            body,
        }
    }
}

/// [`Caller::send`] as [`Caller::DEFAULT`].
///
/// # Panics
///
/// As [`Caller::send`].
pub async fn send(app: &Router, method: &str, uri: &str, body: Option<Value>) -> Reply {
    Caller::DEFAULT.send(app, method, uri, body).await
}

/// The status `key` gets for `method uri`, with a JSON `body` if any; the
/// request is marked JSON either way.
///
/// # Panics
///
/// When the request can't be built or the router fails.
pub async fn status_with(
    app: &Router,
    key: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> StatusCode {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Api-Key", key)
        .header(header::CONTENT_TYPE, "application/json");
    let body = body.map_or_else(Body::empty, |json| Body::from(json.to_string()));
    app.clone()
        .oneshot(request.body(body).expect("a valid request"))
        .await
        .expect("the router answers")
        .status()
}

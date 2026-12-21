//! API key check for every `/api` route, as Sonarr's `ApiKeyAuthenticationHandler`.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use denkeeper_db::Secret;

/// Lets the request through only with the right key; otherwise an empty 401,
/// as upstream answers.
pub async fn require(State(key): State<Arc<Secret>>, request: Request, next: Next) -> Response {
    use axum::response::IntoResponse;
    use subtle::ConstantTimeEq;

    let authorized = provided_key(&request)
        .is_some_and(|given| bool::from(given.as_bytes().ct_eq(key.expose().as_bytes())));
    if authorized {
        next.run(request).await
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

/// Upstream's order: the `apikey` query parameter (name in any case, as
/// ASP.NET's query lookup), then `X-Api-Key`, then `Authorization` with any
/// `Bearer ` prefix removed. Upstream stops at an empty query value; here a
/// blank value moves on to the next source.
fn provided_key(request: &Request) -> Option<String> {
    if let Some(query) = request.uri().query()
        && let Ok(pairs) = serde_urlencoded::from_str::<Vec<(String, String)>>(query)
    {
        for (name, value) in pairs {
            if name.eq_ignore_ascii_case("apikey") && !value.trim().is_empty() {
                return Some(value);
            }
        }
    }
    if let Some(key) = header_text(request, "x-api-key") {
        return Some(key);
    }
    let authorization = header_text(request, "authorization")?;
    let key = authorization
        .strip_prefix("Bearer ")
        .unwrap_or(&authorization)
        .trim()
        .to_owned();
    (!key.is_empty()).then_some(key)
}

fn header_text(request: &Request, name: &str) -> Option<String> {
    let value = request.headers().get(name)?.to_str().ok()?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ApiState, router};
    use axum::body::{self, Body};
    use axum::http;
    use denkeeper_db::commands::Registry;
    use denkeeper_db::sqlx::postgres::PgPoolOptions;
    use tower::ServiceExt;

    const KEY: &str = "0123456789abcdef0123456789abcdef";

    /// Only `GET /api` is used, which never touches the database.
    fn api() -> axum::Router {
        router(ApiState {
            api_key: Arc::new(Secret::new(KEY.to_owned())),
            pool: PgPoolOptions::new()
                .connect_lazy("postgres://127.0.0.1:1/unused")
                .unwrap(),
            registry: Arc::new(Registry::new()),
            url_base: "".into(),
            tmdb: None,
            musicbrainz: None,
            releases: Arc::default(),
            log_files: None,
            lifecycle: Default::default(),
        })
    }

    async fn status_of(request: http::Request<Body>) -> (StatusCode, String) {
        let response = api().oneshot(request).await.unwrap();
        let status = response.status();
        let body = body::to_bytes(response.into_body(), 1 << 16).await.unwrap();
        (status, String::from_utf8(body.to_vec()).unwrap())
    }

    fn get(uri: &str) -> http::request::Builder {
        http::Request::builder().uri(uri)
    }

    #[tokio::test]
    async fn every_upstream_way_of_sending_the_key_works() {
        let cases = [
            get("/api").header("X-Api-Key", KEY),
            get("/api").header("x-api-key", KEY),
            get(&format!("/api?apikey={KEY}")),
            get(&format!("/api?ApiKey={KEY}")),
            get("/api").header("Authorization", format!("Bearer {KEY}")),
            get("/api").header("Authorization", KEY),
            // A blank query value doesn't hide a good header.
            get("/api?apikey=").header("X-Api-Key", KEY),
        ];
        for request in cases {
            let request = request.body(Body::empty()).unwrap();
            let shown = format!("{:?} {:?}", request.uri(), request.headers());
            let (status, body) = status_of(request).await;
            assert_eq!(status, StatusCode::OK, "rejected: {shown}");
            assert_eq!(body, r#"{"current":"v5","deprecated":[]}"#);
        }
    }

    #[tokio::test]
    async fn missing_or_wrong_keys_get_an_empty_401() {
        let cases = [
            get("/api"),
            get("/api").header("X-Api-Key", "wrong"),
            get("/api").header("X-Api-Key", &KEY[..31]),
            get(&format!("/api?apikey={KEY}x")),
            get("/api").header("Authorization", "Bearer "),
            get("/api/v5/command"),
        ];
        for request in cases {
            let request = request.body(Body::empty()).unwrap();
            let shown = format!("{:?} {:?}", request.uri(), request.headers());
            let (status, body) = status_of(request).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "accepted: {shown}");
            assert_eq!(body, "", "401 body should be empty: {shown}");
        }
    }
}

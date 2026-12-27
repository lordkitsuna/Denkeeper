//! API key check for every `/api` route, as Sonarr's `ApiKeyAuthenticationHandler`.

use axum::body::{self, Body};
use axum::extract::{MatchedPath, Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::api::api_state::ApiState;
use crate::api::limited_key::{self, Allowance};

/// The most of a command body read to see whether it names a search.
const COMMAND_BODY_LIMIT: usize = 64 * 1024;

/// Lets the request through with the API key, or with the limited key
/// (D199) where that key may go; otherwise an empty 401, as upstream
/// answers, or an empty 403 for the limited key outside its routes.
pub async fn require(State(api): State<ApiState>, request: Request, next: Next) -> Response {
    use subtle::ConstantTimeEq;

    let Some(given) = provided_key(&request) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if bool::from(given.as_bytes().ct_eq(api.api_key.expose().as_bytes())) {
        return next.run(request).await;
    }
    if !api.limited_key.matches(&given).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let matched = request
        .extensions()
        .get::<MatchedPath>()
        .map(|path| path.as_str().to_owned())
        .unwrap_or_default();
    match limited_key::allowance(request.method(), &matched) {
        Allowance::Allowed => next.run(request).await,
        Allowance::IfSearch => {
            let (parts, body) = request.into_parts();
            let Ok(bytes) = body::to_bytes(body, COMMAND_BODY_LIMIT).await else {
                return StatusCode::FORBIDDEN.into_response();
            };
            if limited_key::is_search(&bytes) {
                next.run(Request::from_parts(parts, Body::from(bytes)))
                    .await
            } else {
                tracing::debug!(route = %matched, "limited API key: not a search");
                StatusCode::FORBIDDEN.into_response()
            }
        }
        Allowance::Refused => {
            tracing::debug!(method = %request.method(), route = %matched, "limited API key refused");
            StatusCode::FORBIDDEN.into_response()
        }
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
    use crate::api::limited_key::LimitedKey;
    use crate::api::{ApiState, router};
    use axum::http;
    use denkeeper_db::Secret;
    use denkeeper_db::commands::Registry;
    use denkeeper_db::sqlx::postgres::PgPoolOptions;
    use std::sync::Arc;
    use tower::ServiceExt;

    const KEY: &str = "0123456789abcdef0123456789abcdef";
    const LIMITED: &str = "fedcba9876543210fedcba9876543210";

    /// Only `GET /api` is used, which never touches the database.
    fn api() -> axum::Router {
        router(ApiState {
            api_key: Arc::new(Secret::new(KEY.to_owned())),
            limited_key: LimitedKey::new(Some(Secret::new(LIMITED.to_owned()))),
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
            // Never written: `GET /api` reads no files.
            folders: crate::folders::Folders::under(std::path::Path::new("/nonexistent")),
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

    #[tokio::test]
    async fn the_limited_key_reads_but_is_refused_elsewhere() {
        let (status, _) = status_of(
            get("/api")
                .header("X-Api-Key", LIMITED)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the limited key reads /api");

        let refused = [
            get("/api/v5/command").header("X-Api-Key", LIMITED),
            get(&format!("/api/v3/config/host?apikey={LIMITED}")),
            get("/api/v5/system/backup").header("Authorization", format!("Bearer {LIMITED}")),
        ];
        for request in refused {
            let request = request.body(Body::empty()).unwrap();
            let shown = format!("{:?}", request.uri());
            let (status, body) = status_of(request).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "allowed: {shown}");
            assert_eq!(body, "", "403 body should be empty: {shown}");
        }

        let rename = http::Request::builder()
            .method("POST")
            .uri("/api/v5/command")
            .header("X-Api-Key", LIMITED)
            .header("Content-Type", "application/json")
            .body(Body::from(r#"{"name":"RenameFiles","seriesId":1}"#))
            .unwrap();
        let (status, _) = status_of(rename).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "the limited key queued a rename"
        );
    }
}

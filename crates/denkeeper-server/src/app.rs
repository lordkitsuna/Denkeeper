//! The axum router shared by every listener.

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::uri::PathAndQuery;
use axum::http::{StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing;

use crate::api;
use crate::app_state::AppState;
use crate::client_info::{self, TrustedProxies};
use crate::config::ServerConfig;
use crate::ping::{self, PingState};
use crate::ui;

/// Builds the application router for `config`.
pub fn router(config: &ServerConfig, state: AppState) -> Router {
    use tower::Layer;

    let trusted = Arc::new(TrustedProxies::new(config.trusted_networks.clone()));
    let api_client = ui::api_client::ApiClient::new(
        api::router(state.api.clone()),
        state.api.api_key.clone(),
        state.api.limited_key.clone(),
        state.api.releases.clone(),
    );
    let log_files = state.api.log_files.clone();
    let folders = state.api.folders.clone();
    let routes = Router::new()
        .route("/ping", routing::get(ping::ping))
        .with_state(Arc::new(PingState::new(state.health)))
        .merge(api::router(state.api))
        // Unknown API paths stay a bare 404; everything else is the UI's.
        .route("/api/{*rest}", routing::any(not_found))
        .route("/sonarr/api/v3/{*rest}", routing::any(not_found))
        .merge(ui::ui_router::router(ui::ui_state::UiState {
            url_base: config.url_base.as_str().into(),
            allowed_hosts: config.allowed_hosts.clone().into(),
            api: Some(api_client),
            log_files,
            folders: Some(folders),
            ..state.ui
        }))
        .layer(middleware::from_fn_with_state(trusted, client_info::layer))
        .layer(middleware::from_fn(default_headers));
    // Each program's API also under its own prefix (D230), rewritten before
    // routing, as the URL base is below.
    let routes =
        Router::new().fallback_service(middleware::from_fn(program_prefix_layer).layer(routes));

    if config.url_base.is_empty() {
        return routes;
    }

    // Not `Router::nest`: it doesn't match the base with a trailing slash, so
    // `/sonarr/` fell through to the redirect and went to `/sonarr/sonarr/`. The
    // base is stripped before routing instead, as Sonarr's `UsePathBase` does.
    let base: Arc<str> = config.url_base.as_str().into();
    let with_base = middleware::from_fn_with_state(base, url_base_layer).layer(routes);
    Router::new().fallback_service(with_base)
}

/// What every response carries unless it says otherwise (the audit's S3):
/// never cached (API answers hold API keys and settings, downloads hold
/// backups and logs; upstream sends `no-cache, no-store` on its API), and
/// never sniffed into another type. Covers and assets set their own
/// caching, which stays.
async fn default_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(header::HeaderValue::from_static("no-store"));
    headers
        .entry(header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(header::HeaderValue::from_static("nosniff"));
    response
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

/// The path `path` is routed as, for the program prefixes (D230):
/// `/sonarr`, `/radarr` and `/lidarr` before `/api` or `/feed` name that
/// program's API, for clients that need one base URL per program.
/// Sonarr's v3 is routed under its prefix as it stands (`/api/v3` is
/// Radarr's, D98); every other prefixed path drops the prefix, so
/// `/sonarr/api/v5`, `/radarr/api/v3` and `/lidarr/api/v1` are the plain
/// paths. `None` for a path without one.
fn unprefixed(path: &str) -> Option<&str> {
    let (program, rest) = ["/sonarr", "/radarr", "/lidarr"]
        .iter()
        .find_map(|program| path.strip_prefix(program).map(|rest| (*program, rest)))?;
    let names = |area: &str| {
        rest.strip_prefix(area)
            .is_some_and(|after| after.is_empty() || after.starts_with('/'))
    };
    if !names("/api") && !names("/feed") {
        return None;
    }
    let sonarr_v3 = ["/api/v3", "/feed/v3"].iter().any(|area| {
        rest.strip_prefix(area)
            .is_some_and(|after| after.is_empty() || after.starts_with('/'))
    });
    if program == "/sonarr" && sonarr_v3 {
        return None;
    }
    Some(rest)
}

/// Rewrites a program-prefixed path ([`unprefixed`]), and a Sonarr v3
/// path to its route's spelling (`sonarr_v3::normal_path`), before
/// routing.
async fn program_prefix_layer(mut request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let Some(rest) = unprefixed(path)
        .map(str::to_owned)
        .or_else(|| crate::api::sonarr_v3::normal_path(path))
    else {
        return next.run(request).await;
    };
    let path_and_query = match request.uri().query() {
        Some(query) => format!("{rest}?{query}"),
        None => rest.to_owned(),
    };
    let mut parts = request.uri().clone().into_parts();
    let rewritten = path_and_query
        .parse::<PathAndQuery>()
        .ok()
        .and_then(|path_and_query| {
            parts.path_and_query = Some(path_and_query);
            Uri::from_parts(parts).ok()
        });
    match rewritten {
        Some(uri) => {
            *request.uri_mut() = uri;
            next.run(request).await
        }
        None => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// Strips the URL base before routing. A request outside the base gets a 307 to
/// the same path and query under it (Sonarr's `UrlBaseMiddleware`). The
/// `Location` is relative to the host, so it is right whatever host and scheme
/// nginx served.
async fn url_base_layer(
    State(base): State<Arc<str>>,
    mut request: Request,
    next: Next,
) -> Response {
    let uri = request.uri();
    let inside = uri
        .path()
        .strip_prefix(&*base)
        .filter(|rest| rest.is_empty() || rest.starts_with('/'));

    let Some(rest) = inside else {
        let path_and_query = uri.path_and_query().map_or("/", PathAndQuery::as_str);
        return (
            StatusCode::TEMPORARY_REDIRECT,
            [(header::LOCATION, format!("{base}{path_and_query}"))],
        )
            .into_response();
    };

    let rest = if rest.is_empty() { "/" } else { rest };
    let path_and_query = match uri.query() {
        Some(query) => format!("{rest}?{query}"),
        None => rest.to_owned(),
    };
    let mut parts = uri.clone().into_parts();
    let rewritten = path_and_query
        .parse::<PathAndQuery>()
        .ok()
        .and_then(|path_and_query| {
            parts.path_and_query = Some(path_and_query);
            Uri::from_parts(parts).ok()
        });
    match rewritten {
        Some(uri) => {
            *request.uri_mut() = uri;
            next.run(request).await
        }
        // Can't happen for a URI that parsed once; answer rather than panic.
        None => StatusCode::BAD_REQUEST.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ApiState;
    use crate::client_info::{ClientInfo, Peer};
    use crate::config::Config;
    use crate::ping::FixedHealth;
    use crate::ui::ui_state::UiState;
    use axum::body::{self, Body};
    use axum::extract::ConnectInfo;
    use axum::http::Request;
    use denkeeper_db::Secret;
    use denkeeper_db::commands::Registry;
    use denkeeper_db::sqlx::postgres::PgPoolOptions;
    use tower::{Layer, ServiceExt};

    fn config(url_base: &str) -> ServerConfig {
        let env = [("DENKEEPER_URL_BASE", url_base.to_owned())];
        Config::from_sources(None, |name| {
            env.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone())
        })
        .unwrap()
        .server
    }

    /// State for routes that don't reach the database; the pool never connects.
    fn state(health: FixedHealth) -> AppState {
        let pool = PgPoolOptions::new()
            .connect_lazy("postgres://127.0.0.1:1/unused")
            .unwrap();
        AppState {
            health: Arc::new(health),
            ui: UiState::new(pool.clone()),
            api: ApiState {
                api_key: Arc::new(Secret::new("test-api-key".to_owned())),
                limited_key: Default::default(),
                pool,
                registry: Arc::new(Registry::new()),
                url_base: "".into(),
                tmdb: None,
                musicbrainz: None,
                releases: Arc::default(),
                log_files: None,
                lifecycle: Default::default(),
                // Never written: these routes read no files.
                folders: crate::folders::Folders::under(std::path::Path::new("/nonexistent")),
            },
        }
    }

    fn app(url_base: &str) -> Router {
        router(&config(url_base), state(FixedHealth::Healthy))
    }

    struct Sent {
        status: StatusCode,
        location: Option<String>,
        body: String,
    }

    async fn send(router: Router, method: &str, uri: &str) -> Sent {
        let response = router
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let location = response
            .headers()
            .get(header::LOCATION)
            .map(|v| v.to_str().unwrap().to_owned());
        let body = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
        Sent {
            status,
            location,
            body: String::from_utf8(body.to_vec()).unwrap(),
        }
    }

    #[tokio::test]
    async fn ping_answers_ok_json() {
        let Sent { status, body, .. } = send(app(""), "GET", "/ping").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, r#"{"status":"OK"}"#);
    }

    #[tokio::test]
    async fn head_ping_has_no_body() {
        let Sent { status, body, .. } = send(app(""), "HEAD", "/ping").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "");
    }

    #[tokio::test]
    async fn ping_is_500_error_when_unhealthy() {
        let app = router(&config(""), state(FixedHealth::Unhealthy));
        let Sent { status, body, .. } = send(app, "GET", "/ping").await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body, r#"{"status":"Error"}"#);
    }

    #[tokio::test]
    async fn only_api_routes_ask_for_the_key() {
        let Sent { status, .. } = send(app(""), "GET", "/ping").await;
        assert_eq!(status, StatusCode::OK, "/ping is anonymous, as upstream");
        let Sent { status, .. } = send(app(""), "GET", "/api").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        // Routing comes before authorization upstream too.
        let Sent { status, .. } = send(app(""), "GET", "/api/v5/nothing-here").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let Sent { status, .. } = send(app("/sonarr"), "GET", "/sonarr/api").await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "API routes live under the URL base"
        );
    }

    #[tokio::test]
    async fn unknown_path_is_404() {
        let Sent { status, body, .. } = send(app(""), "GET", "/api/v5/nope").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, "", "unknown API paths get a bare 404");
        // Other paths are the UI's (its 404 page needs a signed-in viewer and
        // the database; tests/api_v5/ covers it). Static files need neither.
        let Sent { status, .. } = send(app(""), "GET", "/static/nope.css").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn url_base_serves_under_the_base() {
        let Sent { status, body, .. } = send(app("/sonarr"), "GET", "/sonarr/ping").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, r#"{"status":"OK"}"#);
    }

    #[tokio::test]
    async fn url_base_unknown_path_under_base_is_404_not_redirect() {
        let Sent {
            status, location, ..
        } = send(app("/sonarr"), "GET", "/sonarr/api/nope").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(location, None);
    }

    #[tokio::test]
    async fn url_base_redirects_requests_outside_it() {
        let Sent {
            status, location, ..
        } = send(app("/sonarr"), "GET", "/ping?x=1").await;
        assert_eq!(status, StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(location.as_deref(), Some("/sonarr/ping?x=1"));

        // A path that merely starts with the base's letters is outside it.
        let Sent {
            status, location, ..
        } = send(app("/sonarr"), "GET", "/sonarrx/ping").await;
        assert_eq!(status, StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(location.as_deref(), Some("/sonarr/sonarrx/ping"));
    }

    #[tokio::test]
    async fn url_base_itself_is_inside_the_base() {
        // Regression: `/sonarr/` used to redirect to `/sonarr/sonarr/`.
        for path in ["/sonarr", "/sonarr/"] {
            let Sent {
                status, location, ..
            } = send(app("/sonarr"), "GET", path).await;
            assert_eq!(
                location.as_deref(),
                Some("/sonarr/series"),
                "{path} is the home page, which shows the series"
            );
            assert_eq!(status, StatusCode::SEE_OTHER);
        }
    }

    #[tokio::test]
    async fn url_base_keeps_the_query_string() {
        let echo = Router::new().route(
            "/q",
            routing::get(|uri: Uri| async move { uri.to_string() }),
        );
        let base: Arc<str> = "/tv".into();
        let app = Router::new()
            .fallback_service(middleware::from_fn_with_state(base, url_base_layer).layer(echo));
        let Sent { status, body, .. } = send(app, "GET", "/tv/q?a=1&b=2").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, "/q?a=1&b=2");
    }

    #[test]
    fn program_prefixes_name_each_programs_api() {
        assert_eq!(unprefixed("/radarr/api/v3/movie"), Some("/api/v3/movie"));
        assert_eq!(unprefixed("/lidarr/api/v1/artist"), Some("/api/v1/artist"));
        assert_eq!(unprefixed("/sonarr/api/v5/series"), Some("/api/v5/series"));
        assert_eq!(unprefixed("/sonarr/api"), Some("/api"));
        assert_eq!(
            unprefixed("/radarr/feed/v3/calendar/radarr.ics"),
            Some("/feed/v3/calendar/radarr.ics")
        );
        assert_eq!(unprefixed("/sonarr/api/v3/series"), None, "routed as it is");
        assert_eq!(unprefixed("/sonarr/feed/v3/calendar/sonarr.ics"), None);
        assert_eq!(unprefixed("/sonarr/series"), None, "not an API path");
        assert_eq!(unprefixed("/radarrs/api/v3"), None);
        assert_eq!(unprefixed("/radarr/apis"), None);
        assert_eq!(unprefixed("/api/v3/movie"), None);
    }

    #[tokio::test]
    async fn a_prefixed_api_path_is_the_plain_one() {
        let Sent { status, .. } = send(app(""), "GET", "/radarr/api/v3/nothing-here").await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "unknown, as /api/v3/nothing-here"
        );
        let Sent { status, .. } = send(app(""), "GET", "/sonarr/api/v3/nothing-here").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "a bare 404, not the UI");
        let Sent { status, .. } = send(app("/tv"), "GET", "/tv/lidarr/api/v1/nothing").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "under the URL base too");
        // A real route answers as the plain path does: asks for the key.
        for path in [
            "/radarr/api/v3/system/status",
            "/lidarr/api/v1/system/status",
            "/sonarr/api/v5/system/status",
        ] {
            let Sent { status, .. } = send(app(""), "GET", path).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        }
    }

    #[tokio::test]
    async fn client_info_is_attached_to_every_request() {
        let echo = Router::new()
            .route(
                "/who",
                routing::get(
                    |axum::Extension(info): axum::Extension<ClientInfo>| async move {
                        format!("{:?} {}", info.ip, info.scheme)
                    },
                ),
            )
            .layer(middleware::from_fn_with_state(
                Arc::new(TrustedProxies::default()),
                client_info::layer,
            ));
        let mut request = Request::builder()
            .uri("/who")
            .header("x-forwarded-for", "198.51.100.7")
            .header("x-forwarded-proto", "https")
            .body(Body::empty())
            .unwrap();
        request.extensions_mut().insert(ConnectInfo(Peer::Unix));
        let response = echo.oneshot(request).await.unwrap();
        let body = body::to_bytes(response.into_body(), 1024).await.unwrap();
        assert_eq!(&body[..], b"Some(198.51.100.7) https");
    }
}

//! The application as the server's tests build it: [`TestApp`] is the one
//! place that writes an `AppState`, so a new field is one edit here, not
//! one per test binary. Each binary says only what it varies.

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::MatchedPath;
use axum::http::{HeaderValue, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use denkeeper_db::Secret;
use denkeeper_db::commands::{CommandFlags, Registry};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_server::api::ApiState;
use denkeeper_server::api::limited_key::LimitedKey;
use denkeeper_server::app_state::AppState;
use denkeeper_server::config::Config;
use denkeeper_server::lifecycle::Lifecycle;
use denkeeper_server::logs::log_files::LogFiles;
use denkeeper_server::ping::FixedHealth;
use denkeeper_server::ui::ui_state::UiState;

/// The API key an app built here takes unless
/// [`TestApp::with_api_key`] sets another.
pub const KEY: &str = "0123456789abcdef0123456789abcdef";

/// The header in which [`api_router_alone`] names the route that
/// answered.
pub const MATCHED_ROUTE: &str = "x-matched-route";

/// An app for one test: by default [`KEY`], no limited key, no commands,
/// no URL base, the default configuration, no TMDB or MusicBrainz client,
/// no log files, a lifecycle wired to nothing and a fresh UI state.
pub struct TestApp {
    pool: PgPool,
    api_key: String,
    limited_key: LimitedKey,
    registry: Registry,
    /// `DENKEEPER_URL_BASE` and the API's `url_base`; `None` leaves the
    /// variable unset.
    url_base: Option<String>,
    /// `DENKEEPER_ALLOWED_HOSTS`; `None` leaves it unset.
    allowed_hosts: Option<String>,
    tmdb: Option<Arc<TmdbClient>>,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
    log_files: Option<LogFiles>,
    lifecycle: Lifecycle,
    /// `None`: `UiState::new` on the pool.
    ui: Option<UiState>,
}

impl TestApp {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            api_key: KEY.to_owned(),
            limited_key: LimitedKey::default(),
            registry: Registry::new(),
            url_base: None,
            allowed_hosts: None,
            tmdb: None,
            musicbrainz: None,
            log_files: None,
            lifecycle: Lifecycle::default(),
            ui: None,
        }
    }

    #[must_use]
    pub fn with_api_key(mut self, key: &str) -> Self {
        self.api_key = key.to_owned();
        self
    }

    /// The limited key (D199) the API also takes.
    #[must_use]
    pub fn with_limited_key(mut self, key: &str) -> Self {
        self.limited_key = LimitedKey::new(Some(Secret::new(key.to_owned())));
        self
    }

    /// The command registry, replacing the one built so far; for real
    /// handlers (`music_artists::register`, ...).
    #[must_use]
    pub fn with_registry(mut self, registry: Registry) -> Self {
        self.registry = registry;
        self
    }

    /// Registers each of `names` with default flags and a handler that
    /// does nothing and succeeds: `POST /command` takes them, and the
    /// tests check what is queued.
    #[must_use]
    pub fn with_stub_commands(mut self, names: &[&str]) -> Self {
        for name in names {
            self.registry
                .register(name, CommandFlags::default(), |_| async { Ok(None) });
        }
        self
    }

    /// The URL base, as `DENKEEPER_URL_BASE` sets it for the router and as
    /// the API's `url_base` for `Location` headers.
    #[must_use]
    pub fn with_url_base(mut self, url_base: &str) -> Self {
        self.url_base = Some(url_base.to_owned());
        self
    }

    /// `DENKEEPER_ALLOWED_HOSTS`, for the UI's host check.
    #[must_use]
    pub fn with_allowed_hosts(mut self, hosts: &str) -> Self {
        self.allowed_hosts = Some(hosts.to_owned());
        self
    }

    #[must_use]
    pub fn with_tmdb(mut self, tmdb: Option<Arc<TmdbClient>>) -> Self {
        self.tmdb = tmdb;
        self
    }

    #[must_use]
    pub fn with_musicbrainz(mut self, musicbrainz: Option<Arc<MusicBrainzClient>>) -> Self {
        self.musicbrainz = musicbrainz;
        self
    }

    #[must_use]
    pub fn with_log_files(mut self, log_files: Option<LogFiles>) -> Self {
        self.log_files = log_files;
        self
    }

    #[must_use]
    pub fn with_lifecycle(mut self, lifecycle: Lifecycle) -> Self {
        self.lifecycle = lifecycle;
        self
    }

    /// The UI state the router starts from (`app::router` still sets its
    /// URL base, hosts, API client and log files).
    #[must_use]
    pub fn with_ui(mut self, ui: UiState) -> Self {
        self.ui = Some(ui);
        self
    }

    /// The state alone, for a test that serves it itself.
    pub fn state(self) -> AppState {
        let ui = match self.ui {
            Some(ui) => ui,
            None => UiState::new(self.pool.clone()),
        };
        AppState {
            health: Arc::new(FixedHealth::Healthy),
            ui,
            api: ApiState {
                api_key: Arc::new(Secret::new(self.api_key)),
                limited_key: self.limited_key,
                pool: self.pool,
                registry: Arc::new(self.registry),
                url_base: self.url_base.as_deref().unwrap_or_default().into(),
                tmdb: self.tmdb,
                musicbrainz: self.musicbrainz,
                releases: Arc::default(),
                log_files: self.log_files,
                lifecycle: self.lifecycle,
            },
        }
    }

    /// The whole application router (`denkeeper_server::app::router`):
    /// `/ping`, the APIs and the UI, configured from the environment this
    /// app sets and nothing else.
    ///
    /// # Panics
    ///
    /// When the configuration is refused (a URL base or host list the
    /// server doesn't take).
    pub fn router(self) -> Router {
        let mut env = Vec::new();
        if let Some(url_base) = &self.url_base {
            env.push(("DENKEEPER_URL_BASE", url_base.clone()));
        }
        if let Some(hosts) = &self.allowed_hosts {
            env.push(("DENKEEPER_ALLOWED_HOSTS", hosts.clone()));
        }
        let config = Config::from_sources(None, |name| {
            env.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.clone())
        })
        .expect("the test configuration is valid");
        denkeeper_server::app::router(&config.server, self.state())
    }
}

/// The API router alone (`denkeeper_server::api::router`, without `/ping`
/// or the UI), of a default [`TestApp`], with fallbacks that answer 418,
/// which no handler does, for a path no route takes and for a method its
/// route doesn't serve. Every routed answer names its route in
/// [`MATCHED_ROUTE`].
///
/// # Panics
///
/// The router panics on a route whose path isn't a valid header value;
/// none is.
pub fn api_router_alone(pool: PgPool) -> Router {
    async fn unrouted() -> StatusCode {
        StatusCode::IM_A_TEAPOT
    }
    async fn name_the_route(request: Request<Body>, next: Next) -> Response {
        let matched = request.extensions().get::<MatchedPath>().map(|route| {
            HeaderValue::from_str(route.as_str()).expect("a route's path is a header value")
        });
        let mut response = next.run(request).await;
        if let Some(matched) = matched {
            response.headers_mut().insert(MATCHED_ROUTE, matched);
        }
        response
    }
    denkeeper_server::api::router(TestApp::new(pool).state().api)
        .method_not_allowed_fallback(unrouted)
        .fallback(unrouted)
        .route_layer(middleware::from_fn(name_the_route))
}

//! [`UiState`]: what the web UI's handlers share.

use std::sync::Arc;

use axum::extract::FromRef;
use denkeeper_db::sqlx::PgPool;

use crate::folders::Folders;
use crate::logs::log_files::LogFiles;
use crate::ui::api_client::ApiClient;
use crate::ui::live_events::LiveEvents;
use crate::ui::login_lockout::LoginLockout;

#[derive(Debug, Clone)]
pub struct UiState {
    pub pool: PgPool,
    /// Prefix for links and redirects: `ServerConfig::url_base`, set by
    /// `app::router`.
    pub url_base: Arc<str>,
    pub lockout: Arc<LoginLockout>,
    /// Database notifications for `/events`; `main` runs its listener.
    pub live: Arc<LiveEvents>,
    /// The API v5 routes in process (D30); set by `app::router`.
    pub api: Option<ApiClient>,
    /// The log folder (D33), from the API state; set by `app::router`.
    pub log_files: Option<LogFiles>,
    /// `ServerConfig::allowed_hosts`, set by `app::router`.
    pub allowed_hosts: Arc<[String]>,
    /// The API state's folders (covers, restore staging); set by
    /// `app::router`.
    pub folders: Option<Folders>,
}

impl UiState {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            url_base: "".into(),
            lockout: Arc::default(),
            live: Arc::default(),
            api: None,
            log_files: None,
            allowed_hosts: Arc::from([]),
            folders: None,
        }
    }

    /// The API client.
    ///
    /// # Panics
    /// Before `app::router` has set it: a wiring bug.
    pub fn api(&self) -> &ApiClient {
        self.api
            .as_ref()
            .expect("app::router sets the UI's API client")
    }

    /// Where the covers are kept and restores are staged.
    ///
    /// # Panics
    /// Before `app::router` has set them: a wiring bug.
    pub fn folders(&self) -> &Folders {
        self.folders
            .as_ref()
            .expect("app::router sets the UI's folders")
    }
}

/// For the handlers the UI shares with the API (`media_cover_routes`).
///
/// # Panics
/// Before `app::router` has set the folders: a wiring bug.
impl FromRef<UiState> for Folders {
    fn from_ref(ui: &UiState) -> Self {
        ui.folders().clone()
    }
}

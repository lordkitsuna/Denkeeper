//! [`UiState`]: what the web UI's handlers share.

use std::sync::Arc;

use sonarr_db::sqlx::PgPool;

use crate::ui::login_lockout::LoginLockout;

#[derive(Debug, Clone)]
pub struct UiState {
    pub pool: PgPool,
    /// Prefix for links and redirects: `ServerConfig::url_base`, set by
    /// `app::router`.
    pub url_base: Arc<str>,
    pub lockout: Arc<LoginLockout>,
}

impl UiState {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            url_base: "".into(),
            lockout: Arc::default(),
        }
    }
}

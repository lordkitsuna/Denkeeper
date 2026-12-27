//! [`ApiState`]: what the API handlers share.

use std::sync::Arc;

use axum::extract::FromRef;
use denkeeper_db::Secret;
use denkeeper_db::commands::Registry;
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::tmdb::TmdbClient;

use crate::api::limited_key::LimitedKey;
use crate::folders::Folders;
use crate::lifecycle::Lifecycle;
use crate::logs::log_files::LogFiles;
use crate::search::release_cache::ReleaseCache;

#[derive(Debug, Clone)]
pub struct ApiState {
    /// The key clients must present (D11).
    pub api_key: Arc<Secret>,
    /// The limited key (D199), which reads the library and queues searches.
    pub limited_key: LimitedKey,
    pub pool: PgPool,
    /// Decides which command names `POST /api/v5/command` accepts.
    pub registry: Arc<Registry>,
    /// Prefix for `Location` headers, as in `ServerConfig::url_base`.
    pub url_base: Arc<str>,
    /// For series lookup; `None` without a TMDB key, and lookups then fail
    /// with 503.
    pub tmdb: Option<Arc<TmdbClient>>,
    /// For artist lookups and adds (D177); `None` in tests that don't
    /// serve a fake MusicBrainz, and those requests then fail with 503.
    pub musicbrainz: Option<Arc<MusicBrainzClient>>,
    /// Interactive search results, for grabbing.
    pub releases: Arc<ReleaseCache>,
    /// The log folder (D33); `None` when log files are off.
    pub log_files: Option<LogFiles>,
    /// Stops or restarts the server (`/system/shutdown`, `/system/restart`).
    pub lifecycle: Lifecycle,
    /// Where the covers are kept and restores are staged.
    pub folders: Folders,
}

/// For the handlers the API and the UI share (`media_cover_routes`).
impl FromRef<ApiState> for Folders {
    fn from_ref(api: &ApiState) -> Self {
        api.folders.clone()
    }
}

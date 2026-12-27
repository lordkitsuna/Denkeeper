//! The limited API key (D199): what a client holding it may do. It reads
//! the library and queues searches, for a media server such as Foxden; it
//! never sees settings, providers' secrets, backups or logs, and never
//! changes anything but the command queue.

use std::sync::Arc;

use axum::http::Method;
use denkeeper_db::Secret;
use denkeeper_db::commands::command_names;
use tokio::sync::RwLock;

/// The routes, as the router names them, a limited key may `GET` (and
/// `HEAD`). Lookups and release searches are left out: they reach TMDB,
/// MusicBrainz and the indexers.
pub const READABLE: &[&str] = &[
    "/api",
    "/api/v5/system/status",
    "/api/v5/series",
    "/api/v5/series/{id}",
    "/api/v5/episode",
    "/api/v5/episode/{id}",
    "/api/v5/episodefile",
    "/api/v5/episodefile/{id}",
    "/api/v5/calendar",
    "/api/v5/calendar/{id}",
    "/api/v5/wanted/missing",
    "/api/v5/wanted/missing/{id}",
    "/api/v5/wanted/cutoff",
    "/api/v5/wanted/cutoff/{id}",
    "/api/v5/queue",
    "/api/v5/queue/details",
    "/api/v5/queue/status",
    "/api/v5/command/{id}",
    "/api/v5/mediacover/{series_id}/{filename}",
    "/feed/v5/calendar/sonarr.ics",
    "/feed/v5/calendar/Sonarr.ics",
    "/api/v3/system/status",
    "/api/v3/movie",
    "/api/v3/movie/{id}",
    "/api/v3/moviefile",
    "/api/v3/moviefile/{id}",
    "/api/v3/calendar",
    "/api/v3/wanted/missing",
    "/api/v3/wanted/cutoff",
    "/api/v3/queue",
    "/api/v3/queue/details",
    "/api/v3/queue/status",
    "/api/v3/command/{id}",
    "/api/v3/mediacover/{movie_id}/{filename}",
    "/feed/v3/calendar/radarr.ics",
    "/feed/v3/calendar/Radarr.ics",
    "/api/v1/system/status",
    "/api/v1/artist",
    "/api/v1/artist/{id}",
    "/api/v1/album",
    "/api/v1/album/{id}",
    "/api/v1/track",
    "/api/v1/track/{id}",
    "/api/v1/trackfile",
    "/api/v1/trackfile/{id}",
    "/api/v1/calendar",
    "/api/v1/calendar/{id}",
    "/api/v1/wanted/missing",
    "/api/v1/wanted/missing/{id}",
    "/api/v1/wanted/cutoff",
    "/api/v1/wanted/cutoff/{id}",
    "/api/v1/queue",
    "/api/v1/queue/details",
    "/api/v1/queue/status",
    "/api/v1/command/{id}",
    "/api/v1/mediacover/album/{album_id}/{filename}",
    "/api/v1/mediacover/artist/{artist_id}/{filename}",
    "/feed/v1/calendar/lidarr.ics",
    "/feed/v1/calendar/Lidarr.ics",
];

/// The command routes a limited key may `POST` a search to.
const COMMAND_ROUTES: &[&str] = &["/api/v5/command", "/api/v3/command", "/api/v1/command"];

/// The commands a limited key may queue, in any letter case as the
/// registry matches them.
const SEARCHES: &[&str] = &[
    command_names::EPISODE_SEARCH,
    command_names::SEASON_SEARCH,
    command_names::SERIES_SEARCH,
    command_names::MOVIES_SEARCH,
    command_names::ALBUM_SEARCH,
    command_names::ARTIST_SEARCH,
];

/// What a limited key's request needs before it may go on.
#[derive(Debug, PartialEq, Eq)]
pub enum Allowance {
    Allowed,
    /// A command post: allowed only when its body names a search.
    IfSearch,
    Refused,
}

/// Whether a limited key may send `method` to the route `matched`.
#[must_use]
pub fn allowance(method: &Method, matched: &str) -> Allowance {
    if (method == Method::GET || method == Method::HEAD) && READABLE.contains(&matched) {
        Allowance::Allowed
    } else if method == Method::POST && COMMAND_ROUTES.contains(&matched) {
        Allowance::IfSearch
    } else {
        Allowance::Refused
    }
}

/// Whether a command body (JSON) names one of the searches. A body that
/// isn't JSON or has no name is not a search.
#[must_use]
pub fn is_search(body: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    value
        .get("name")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|name| {
            SEARCHES
                .iter()
                .any(|search| search.eq_ignore_ascii_case(name))
        })
}

/// The limited key as stored, kept here so the API needn't ask the
/// database on every request. Loaded at start; Settings > General
/// replaces it here as it writes it, so a change applies at once.
#[derive(Clone, Default)]
pub struct LimitedKey(Arc<RwLock<Option<Secret>>>);

impl std::fmt::Debug for LimitedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LimitedKey([redacted])")
    }
}

impl LimitedKey {
    #[must_use]
    pub fn new(key: Option<Secret>) -> Self {
        Self(Arc::new(RwLock::new(key)))
    }

    /// Whether `given` is the key, compared in constant time.
    pub async fn matches(&self, given: &str) -> bool {
        use subtle::ConstantTimeEq;

        self.0
            .read()
            .await
            .as_ref()
            .is_some_and(|key| bool::from(given.as_bytes().ct_eq(key.expose().as_bytes())))
    }

    /// The key now, for Settings > General to show.
    pub async fn current(&self) -> Option<Secret> {
        self.0.read().await.clone()
    }

    /// After the database has the new key, or none.
    pub async fn replace(&self, key: Option<Secret>) {
        *self.0.write().await = key;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_reads_are_allowed_and_settings_are_not() {
        let cases = [
            (Method::GET, "/api/v5/episode", Allowance::Allowed),
            (Method::HEAD, "/api/v5/series/{id}", Allowance::Allowed),
            (Method::GET, "/api/v3/movie", Allowance::Allowed),
            (Method::GET, "/api/v1/album/{id}", Allowance::Allowed),
            (
                Method::GET,
                "/feed/v5/calendar/sonarr.ics",
                Allowance::Allowed,
            ),
            (Method::POST, "/api/v5/command", Allowance::IfSearch),
            (Method::POST, "/api/v1/command", Allowance::IfSearch),
            (Method::PUT, "/api/v5/episode/{id}", Allowance::Refused),
            (Method::DELETE, "/api/v5/series/{id}", Allowance::Refused),
            (Method::GET, "/api/v3/config/host", Allowance::Refused),
            (Method::GET, "/api/v5/indexer", Allowance::Refused),
            (Method::GET, "/api/v5/system/backup", Allowance::Refused),
            (Method::GET, "/api/v5/series/lookup", Allowance::Refused),
            (Method::GET, "/api/v5/release", Allowance::Refused),
            (Method::GET, "/api/v5/command", Allowance::Refused),
        ];
        for (method, route, expected) in cases {
            assert_eq!(allowance(&method, route), expected, "{method} {route}");
        }
    }

    #[test]
    fn only_searches_may_be_queued() {
        assert!(
            is_search(br#"{"name":"EpisodeSearch","episodeIds":[1]}"#),
            "EpisodeSearch"
        );
        assert!(is_search(br#"{"name":"moviessearch"}"#), "any letter case");
        assert!(
            !is_search(br#"{"name":"RenameFiles"}"#),
            "a rename isn't a search"
        );
        assert!(
            !is_search(br#"{"name":"Backup"}"#),
            "a backup isn't a search"
        );
        assert!(!is_search(br#"{"episodeIds":[1]}"#), "no name");
        assert!(!is_search(b"EpisodeSearch"), "not JSON");
    }

    #[tokio::test]
    async fn the_key_matches_until_it_is_replaced() {
        let key = LimitedKey::new(Some(Secret::new("limited".to_owned())));
        assert!(key.matches("limited").await, "the stored key");
        assert!(!key.matches("limite").await, "a prefix");
        key.replace(None).await;
        assert!(!key.matches("limited").await, "removed");
        assert!(
            !LimitedKey::default().matches("").await,
            "none matches nothing"
        );
    }
}

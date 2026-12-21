//! [`ClientCache`]: one download client and one indexer connection per
//! stored provider, kept between polls, searches and grabs until the
//! provider's implementation or settings change. Building them per call
//! meant a new HTTP client each time, so no connection was reused and
//! qBittorrent signed in again on every poll. Memory only: rebuilt after a
//! restart (D48).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use denkeeper_download::{DownloadClient, DownloadClientError};
use denkeeper_indexers::{Indexer, IndexerError};
use serde_json::{Map, Value};

/// Built clients by provider id, each with what it was built from.
pub struct ClientCache<T> {
    entries: Mutex<HashMap<i32, (Value, T)>>,
}

impl<T: Clone> ClientCache<T> {
    fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// The client kept for `id` when it was built from `fingerprint`;
    /// otherwise `build`'s, kept from now on. A failed build keeps nothing.
    /// A poisoned lock (a panic while holding it) only skips the cache.
    fn get_or_build<E>(
        &self,
        id: i32,
        fingerprint: Value,
        build: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        if let Ok(entries) = self.entries.lock()
            && let Some((built_from, client)) = entries.get(&id)
            && *built_from == fingerprint
        {
            return Ok(client.clone());
        }
        let client = build()?;
        if let Ok(mut entries) = self.entries.lock() {
            entries.insert(id, (fingerprint, client.clone()));
        }
        Ok(client)
    }
}

static DOWNLOAD_CLIENTS: LazyLock<ClientCache<DownloadClient>> = LazyLock::new(ClientCache::new);
static INDEXERS: LazyLock<ClientCache<Arc<Indexer>>> = LazyLock::new(ClientCache::new);

/// The download client `id`, as [`DownloadClient::new`] builds it, shared
/// with earlier callers while its definition is unchanged. Remote path
/// mappings are added by the caller per use.
///
/// # Errors
/// [`DownloadClient::new`]'s.
pub fn download_client(
    id: i32,
    implementation: &str,
    settings: &Map<String, Value>,
    remove_completed_downloads: bool,
) -> Result<DownloadClient, DownloadClientError> {
    let fingerprint = serde_json::json!([implementation, settings, remove_completed_downloads]);
    DOWNLOAD_CLIENTS.get_or_build(id, fingerprint, || {
        DownloadClient::new(implementation, settings, remove_completed_downloads)
    })
}

/// The indexer `id`, as [`Indexer::new`] builds it, shared while its
/// definition is unchanged.
///
/// # Errors
/// [`Indexer::new`]'s.
pub fn indexer(
    id: i32,
    implementation: &str,
    settings: &Map<String, Value>,
) -> Result<Arc<Indexer>, IndexerError> {
    let fingerprint = serde_json::json!([implementation, settings]);
    INDEXERS.get_or_build(id, fingerprint, || {
        Indexer::new(implementation, settings).map(Arc::new)
    })
}

/// The movie copy of an indexer (D129), built with the movies' defaults;
/// ids are per row, so it never meets a shows' copy in the cache.
///
/// # Errors
/// [`Indexer::new_for`]'s.
pub fn movie_indexer(
    id: i32,
    implementation: &str,
    settings: &Map<String, Value>,
) -> Result<Arc<Indexer>, IndexerError> {
    let fingerprint = serde_json::json!(["movies", implementation, settings]);
    INDEXERS.get_or_build(id, fingerprint, || {
        Indexer::new_for(
            denkeeper_profiles::Library::Movies,
            implementation,
            settings,
        )
        .map(Arc::new)
    })
}

/// The music copy of an indexer (D177), built with the music's defaults.
///
/// # Errors
/// [`Indexer::new_for`]'s.
pub fn music_indexer(
    id: i32,
    implementation: &str,
    settings: &Map<String, Value>,
) -> Result<Arc<Indexer>, IndexerError> {
    let fingerprint = serde_json::json!(["music", implementation, settings]);
    INDEXERS.get_or_build(id, fingerprint, || {
        Indexer::new_for(denkeeper_profiles::Library::Music, implementation, settings).map(Arc::new)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_is_kept_until_its_definition_changes() {
        let cache: ClientCache<Arc<String>> = ClientCache::new();
        let mut builds = 0;
        let mut get = |fingerprint: Value| {
            cache
                .get_or_build(1, fingerprint, || {
                    builds += 1;
                    Ok::<_, ()>(Arc::new(format!("build {builds}")))
                })
                .expect("the build doesn't fail")
        };
        let first = get(serde_json::json!({"host": "a"}));
        let again = get(serde_json::json!({"host": "a"}));
        assert!(Arc::ptr_eq(&first, &again), "same definition, same client");
        let changed = get(serde_json::json!({"host": "b"}));
        assert_eq!(*changed, "build 2", "a changed definition builds anew");
        let failed = cache.get_or_build(2, Value::Null, || Err::<Arc<String>, _>("bad"));
        assert_eq!(failed, Err("bad"));
        let entries = cache.entries.lock().expect("not poisoned in this test");
        assert!(!entries.contains_key(&2), "a failed build keeps nothing");
    }
}

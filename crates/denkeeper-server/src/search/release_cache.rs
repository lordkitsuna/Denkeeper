//! [`ReleaseCache`]: search results kept for grabbing (upstream's
//! `remoteEpisodes` cache, 30 minutes). Lost on restart, as upstream: a
//! grab after that answers "search again".

use std::collections::HashMap;
use std::time::Duration;
use std::time::Instant;

use tokio::sync::Mutex;

use crate::search::release_search::ReleaseDecision;

const KEEP: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Default)]
pub struct ReleaseCache {
    entries: Mutex<HashMap<(i32, String), (Instant, ReleaseDecision)>>,
}

impl ReleaseCache {
    /// Keeps `decisions` under their indexer and guid; expired entries go.
    pub async fn store(&self, decisions: &[ReleaseDecision]) {
        let mut entries = self.entries.lock().await;
        entries.retain(|_, (stored, _)| stored.elapsed() < KEEP);
        let now = Instant::now();
        for decision in decisions {
            entries.insert(
                (decision.indexer_id, decision.release.guid.clone()),
                (now, decision.clone()),
            );
        }
    }

    /// The release found by indexer and guid in the last 30 minutes.
    pub async fn find(&self, indexer_id: i32, guid: &str) -> Option<ReleaseDecision> {
        let entries = self.entries.lock().await;
        entries
            .get(&(indexer_id, guid.to_owned()))
            .filter(|(stored, _)| stored.elapsed() < KEEP)
            .map(|(_, decision)| decision.clone())
    }
}

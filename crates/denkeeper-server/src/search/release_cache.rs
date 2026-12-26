//! [`ReleaseCache`]: search results kept for grabbing (upstream's
//! `remoteEpisodes` cache, Radarr's `remoteMovies` and Lidarr's
//! `remoteAlbums`, 30 minutes). Lost on
//! restart, as upstream: a grab after that answers "search again".

use std::collections::HashMap;
use std::time::Duration;
use std::time::Instant;

use tokio::sync::Mutex;

use crate::movie_search::movie_decision::MovieDecision;
use crate::music_search::music_decision::MusicDecision;
use crate::search::release_search::ReleaseDecision;

const KEEP: Duration = Duration::from_secs(30 * 60);

/// One library's decisions under their indexer id and guid, each with
/// when it was stored.
#[derive(Debug)]
struct Timed<D> {
    entries: Mutex<HashMap<(i32, String), (Instant, D)>>,
}

/// Written out: a derive would ask `D: Default` of the decisions.
impl<D> Default for Timed<D> {
    fn default() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }
}

impl<D: Clone> Timed<D> {
    /// Keeps `decisions` under the indexer id and guid `key` gives; expired
    /// entries go.
    async fn store(&self, decisions: &[D], key: impl Fn(&D) -> (i32, String)) {
        let mut entries = self.entries.lock().await;
        entries.retain(|_, (stored, _)| stored.elapsed() < KEEP);
        let now = Instant::now();
        for decision in decisions {
            entries.insert(key(decision), (now, decision.clone()));
        }
    }

    /// The decision found by indexer and guid in the last 30 minutes.
    async fn find(&self, indexer_id: i32, guid: &str) -> Option<D> {
        let entries = self.entries.lock().await;
        entries
            .get(&(indexer_id, guid.to_owned()))
            .filter(|(stored, _)| stored.elapsed() < KEEP)
            .map(|(_, decision)| decision.clone())
    }
}

#[derive(Debug, Default)]
pub struct ReleaseCache {
    entries: Timed<ReleaseDecision>,
    movies: Timed<MovieDecision>,
    music: Timed<MusicDecision>,
}

impl ReleaseCache {
    /// Keeps `decisions` under their indexer and guid; expired entries go.
    pub async fn store(&self, decisions: &[ReleaseDecision]) {
        self.entries
            .store(decisions, |decision| {
                (decision.indexer_id, decision.release.guid.clone())
            })
            .await;
    }

    /// The release found by indexer and guid in the last 30 minutes.
    pub async fn find(&self, indexer_id: i32, guid: &str) -> Option<ReleaseDecision> {
        self.entries.find(indexer_id, guid).await
    }

    /// [`ReleaseCache::store`] for movie releases.
    pub async fn store_movies(&self, decisions: &[MovieDecision]) {
        self.movies
            .store(decisions, |decision| {
                (decision.source.id, decision.release.guid.clone())
            })
            .await;
    }

    /// The movie release found by indexer and guid in the last 30 minutes.
    pub async fn find_movie(&self, indexer_id: i32, guid: &str) -> Option<MovieDecision> {
        self.movies.find(indexer_id, guid).await
    }

    /// Keeps music `decisions` under their indexer and guid; expired
    /// entries go.
    pub async fn store_music(&self, decisions: &[MusicDecision]) {
        self.music
            .store(decisions, |decision| {
                (decision.source.id, decision.release.guid.clone())
            })
            .await;
    }

    /// The music release found by indexer and guid in the last 30
    /// minutes.
    pub async fn find_music(&self, indexer_id: i32, guid: &str) -> Option<MusicDecision> {
        self.music.find(indexer_id, guid).await
    }
}

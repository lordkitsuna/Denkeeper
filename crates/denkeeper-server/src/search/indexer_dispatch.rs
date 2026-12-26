//! Upstream's `DispatchIndexer` for every library: which indexers a search
//! asks, and asking them all at once, one failing logged and contributing
//! nothing. The shows, the movies and the music differ only in their
//! criteria and in how a release's source is made.

use std::sync::Arc;

use denkeeper_db::indexers::{self, IndexerRow};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::{
    Indexer, IndexerError, MovieSearchCriteria, MusicSearchCriteria, ReleaseInfo, SearchCriteria,
    SearchMemo,
};
use denkeeper_profiles::Library;
use tokio::task::JoinSet;

use crate::client_cache;
use crate::search::release_search::SearchMemos;

/// `library`'s copy of an indexer row (D129), built with that library's
/// defaults and cached.
///
/// # Errors
/// The indexer's settings don't build one.
pub fn library_indexer(library: Library, row: &IndexerRow) -> Result<Arc<Indexer>, IndexerError> {
    let definition = &row.definition;
    match library {
        Library::Series => {
            client_cache::indexer(row.id, &definition.implementation, &definition.settings)
        }
        Library::Movies => {
            client_cache::movie_indexer(row.id, &definition.implementation, &definition.settings)
        }
        Library::Music => {
            client_cache::music_indexer(row.id, &definition.implementation, &definition.settings)
        }
    }
}

/// `library`'s indexers enabled for the search kind that share a tag with
/// the searched item (`tags`), or have none, and aren't backing off
/// (upstream's `DispatchIndexer` filter).
///
/// # Errors
/// The database's.
pub async fn search_indexers(
    pool: &PgPool,
    library: Library,
    tags: &[i32],
    interactive: bool,
) -> Result<Vec<IndexerRow>, sqlx::Error> {
    let rows: Vec<IndexerRow> = indexers::indexers(pool, library)
        .await?
        .into_iter()
        .filter(|row| {
            if interactive {
                row.definition.enable_interactive_search
            } else {
                row.definition.enable_automatic_search
            }
        })
        .filter(|row| {
            row.definition.tags.is_empty()
                || row.definition.tags.iter().any(|tag| tags.contains(tag))
        })
        .collect();
    Ok(crate::search::indexer_health::available(pool, rows).await)
}

/// A search's criteria; the variant is the library searched.
#[derive(Debug, Clone)]
pub enum IndexerQuery {
    Series(SearchCriteria),
    Movies(MovieSearchCriteria),
    Music(MusicSearchCriteria),
}

impl IndexerQuery {
    fn library(&self) -> Library {
        match self {
            Self::Series(_) => Library::Series,
            Self::Movies(_) => Library::Movies,
            Self::Music(_) => Library::Music,
        }
    }

    /// The search on `indexer`, answering pages `memo` already holds.
    async fn search(
        &self,
        indexer: &Indexer,
        memo: Option<&SearchMemo>,
    ) -> Result<Vec<ReleaseInfo>, IndexerError> {
        match self {
            Self::Series(criteria) => indexer.search_memoized(criteria, memo).await,
            Self::Movies(criteria) => indexer.search_movie(criteria, memo).await,
            Self::Music(criteria) => indexer.search_music(criteria, memo).await,
        }
    }
}

/// Every indexer of `indexers` at once with `query`, each with its memo
/// and its outcome recorded for back-off; one that can't be built or
/// fails is logged and contributes nothing, as upstream's
/// `DispatchIndexer`. `source_of` makes the releases' source from the row
/// and its built indexer.
pub async fn dispatch<S>(
    pool: &PgPool,
    indexers: &[IndexerRow],
    query: &IndexerQuery,
    memos: &SearchMemos,
    source_of: fn(&IndexerRow, &Indexer) -> S,
) -> Vec<(S, ReleaseInfo)>
where
    S: Clone + Send + 'static,
{
    let library = query.library();
    let mut tasks = JoinSet::new();
    for row in indexers {
        let row = row.clone();
        let query = query.clone();
        let memos = Arc::clone(memos);
        let pool = pool.clone();
        tasks.spawn(async move {
            let name = &row.definition.name;
            let indexer = match library_indexer(library, &row) {
                Ok(indexer) => indexer,
                Err(error) => {
                    tracing::warn!(indexer = %name, %error, "indexer can't be built");
                    return Vec::new();
                }
            };
            let source = source_of(&row, &indexer);
            let outcome = query.search(&indexer, memos.get(&row.id)).await;
            crate::search::indexer_health::record(&pool, row.id, name, &outcome).await;
            match outcome {
                Ok(releases) => releases
                    .into_iter()
                    .map(|release| (source.clone(), release))
                    .collect(),
                Err(error) => {
                    tracing::warn!(indexer = %name, %error, "indexer search failed");
                    Vec::new()
                }
            }
        });
    }
    let mut releases = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(found) => releases.extend(found),
            Err(error) => tracing::error!(%error, "indexer search task failed"),
        }
    }
    releases
}

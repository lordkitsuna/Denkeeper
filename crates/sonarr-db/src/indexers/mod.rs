//! Indexer rows (docs/DECISIONS.md D23).

mod indexer;

pub use indexer::{
    IndexerDefinition, IndexerRow, delete_indexers, indexer, indexers, insert_indexer,
    update_indexer,
};

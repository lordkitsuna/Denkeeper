//! Indexer rows (docs/DECISIONS.md D23) and their back-off status (D26).

mod indexer;
mod indexer_status;

pub use indexer::{
    IndexerDefinition, IndexerRow, delete_indexers, indexer, indexers, insert_indexer,
    update_indexer,
};
pub use indexer_status::{
    BACK_OFF_PERIODS, Failure, IndexerStatus, indexer_statuses, record_indexer_failure,
    record_indexer_success,
};

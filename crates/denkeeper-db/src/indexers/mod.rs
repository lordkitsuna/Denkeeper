//! Indexer rows (docs/DECISIONS.md D23), their back-off status (D26) and
//! RSS marks (D192).

mod indexer;
mod indexer_status;

pub use indexer::{
    IndexerDefinition, IndexerRow, delete_indexers, indexer, indexers, insert_indexer,
    update_indexer,
};
pub use indexer_status::{
    BACK_OFF_PERIODS, Failure, IndexerStatus, RssSyncRelease, indexer_statuses, last_rss_release,
    record_indexer_failure, record_indexer_success, record_rss_release,
};

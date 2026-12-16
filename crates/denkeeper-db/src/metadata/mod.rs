//! Metadata consumers (upstream's `Metadata` providers; migration 45, D70).

mod consumer;

pub use consumer::{
    MetadataDefinition, MetadataRow, delete_metadata_consumers, insert_metadata_consumer,
    metadata_consumer, metadata_consumers, update_metadata_consumer,
};

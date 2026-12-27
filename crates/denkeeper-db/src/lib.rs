//! PostgreSQL access for Denkeeper: connection pool, embedded migrations and the
//! persistent command queue (docs/DECISIONS.md D3, D6).

pub mod auth;
pub mod blocklist;
pub mod client_settings;
pub mod commands;
pub mod connections;
pub mod constraint;
pub mod custom_filter;
mod database;
pub mod downloads;
pub mod health_dismissals;
pub mod history;
pub mod host_settings;
pub mod import_lists;
pub mod imports;
pub mod indexers;
pub mod library;
pub mod log_events;
pub mod metadata;
pub mod movies;
pub mod music;
pub mod naming_settings;
pub mod planned_action;
pub mod profiles;
mod save_provider_error;
mod secret;

pub use database::{
    Database, DatabaseError, DatabaseOptions, MIGRATOR, MIN_SERVER_VERSION_NUM, SESSION_SETTINGS,
    migration_count, server_version,
};
pub use save_provider_error::SaveProviderError;
pub use secret::Secret;
pub use sqlx;

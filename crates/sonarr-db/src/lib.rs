//! PostgreSQL access for sonarr-rs: connection pool, embedded migrations and the
//! persistent command queue (docs/DECISIONS.md D3, D6).

pub mod commands;
mod database;
pub mod downloads;
pub mod host_settings;
pub mod library;
mod secret;

pub use database::{Database, DatabaseError, DatabaseOptions, MIGRATOR, MIN_SERVER_VERSION_NUM};
pub use secret::Secret;
pub use sqlx;

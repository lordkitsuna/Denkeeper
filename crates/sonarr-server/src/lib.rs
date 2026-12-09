//! sonarr-rs server: configuration, listeners and the HTTP application.

pub mod api;
pub mod app;
pub mod app_state;
pub mod client_cache;
pub mod client_info;
pub mod commands;
pub mod config;
pub mod config_file;
pub mod disk;
pub mod downloads;
pub mod health;
pub mod import;
pub mod import_lists;
pub mod listen;
pub mod logs;
pub mod media_settings;
pub mod naming;
pub mod naming_inputs;
pub mod notifications;
pub mod ping;
pub mod scheduler;
pub mod search;
pub(crate) mod series_adding;
pub mod server;
pub mod sonarr_import;
pub mod ui;

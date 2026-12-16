//! qBittorrent, over its Web API v2 (upstream
//! `Download/Clients/QBittorrent`; API v1, qBittorrent before 4.1, isn't
//! ported).

mod qbittorrent_api;
mod qbittorrent_client;
mod qbittorrent_settings;

pub use qbittorrent_client::QBittorrent;
pub(crate) use qbittorrent_settings::{fields, validate};

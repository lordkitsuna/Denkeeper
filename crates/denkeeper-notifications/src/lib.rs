//! Connections (upstream's notifications, `/api/v5/connection`): each
//! implementation's settings fields and validator, the test message, and
//! sending a payload.

mod connection;
mod discord;
mod discord_messages;
mod events;
mod http;
mod implementation;
mod media_browser;
mod notice;
mod telegram;
mod upstream_message;
mod webhook;
mod webhook_messages;

pub use connection::{Connection, ConnectionError};
pub use events::{Event, Supports};
pub use implementation::{Implementation, find_implementation, implementations};
pub use notice::{
    Notice, NoticeDownload, NoticeEpisode, NoticeFile, NoticeHealth, NoticeRelease, NoticeSeries,
};

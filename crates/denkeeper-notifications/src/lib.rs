//! Connections (upstream's notifications, `/api/v5/connection`): each
//! implementation's settings fields and validator, the test message, and
//! sending a payload.

mod connection;
mod discord;
mod discord_messages;
mod discord_movie_messages;
mod discord_music_messages;
mod events;
mod http;
mod implementation;
mod media_browser;
mod movie_connections;
mod music_connections;
mod music_messages;
mod notice;
mod telegram;
mod upstream_message;
mod webhook;
mod webhook_messages;

pub use connection::{Connection, ConnectionError};
pub use events::{Event, Supports};
pub use implementation::{Implementation, find_implementation, implementations};
pub use movie_connections::LIBRARY_SETTINGS;
pub use notice::{
    Notice, NoticeAlbum, NoticeArtist, NoticeDownload, NoticeEpisode, NoticeFile, NoticeHealth,
    NoticeMovie, NoticeRelease, NoticeSeries, NoticeTagChange, NoticeTrack,
};

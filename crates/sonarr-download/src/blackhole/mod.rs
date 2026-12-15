//! Torrent and Usenet Blackhole: files dropped into a folder for another
//! program, and a watch folder scanned for what it finished (upstream
//! `Download/Clients/Blackhole`; D82).

mod blackhole_client;
mod blackhole_settings;
mod watch_folder;

pub use blackhole_client::{Blackhole, BlackholeKind};
pub(crate) use blackhole_settings::{
    torrent_fields, torrent_validate, usenet_fields, usenet_validate,
};

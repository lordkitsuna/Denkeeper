//! rTorrent (and ruTorrent's RPC), over XML-RPC (upstream
//! `Download/Clients/rTorrent`; D81).

mod rtorrent_client;
mod rtorrent_rpc;
mod rtorrent_settings;
mod xml_rpc;

pub use rtorrent_client::RTorrent;
pub(crate) use rtorrent_settings::{fields, validate};

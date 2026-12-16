//! Deluge, over its web UI's JSON RPC (upstream `Download/Clients/Deluge`;
//! D80).

mod deluge_client;
mod deluge_rpc;
mod deluge_settings;

pub use deluge_client::Deluge;
pub(crate) use deluge_settings::{fields, validate};

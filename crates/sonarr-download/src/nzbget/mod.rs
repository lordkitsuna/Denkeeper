//! NZBGet, over its JSON-RPC (upstream `Download/Clients/Nzbget`; NZBGet
//! 16 and newer).

mod nzbget_client;
mod nzbget_rpc;
mod nzbget_settings;

pub use nzbget_client::Nzbget;
pub(crate) use nzbget_settings::{fields, validate};

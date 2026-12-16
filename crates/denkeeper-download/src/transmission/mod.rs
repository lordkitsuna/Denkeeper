//! Transmission, over its JSON RPC (upstream `Download/Clients/Transmission`).

mod transmission_client;
mod transmission_rpc;
mod transmission_settings;

pub use transmission_client::Transmission;
pub(crate) use transmission_client::base64;
pub(crate) use transmission_rpc::install_ring_provider;
pub(crate) use transmission_settings::{fields, validate};

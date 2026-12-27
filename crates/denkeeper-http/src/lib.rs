//! Outbound HTTP settings shared by every client Denkeeper builds: the
//! crypto provider, the User-Agent and the general settings' proxy (D97).

mod client_builder;
mod outbound_proxy;

pub use client_builder::{USER_AGENT, client_builder, install_crypto_provider};
pub use outbound_proxy::{ProxyKind, ProxySettings, current, proxy, set_proxy};

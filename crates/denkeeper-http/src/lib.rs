//! Outbound HTTP settings shared by every client Denkeeper builds: the
//! general settings' proxy (D97).

mod outbound_proxy;

pub use outbound_proxy::{ProxyKind, ProxySettings, current, proxy, set_proxy};

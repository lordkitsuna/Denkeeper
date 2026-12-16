//! SABnzbd, over its JSON API (upstream `Download/Clients/Sabnzbd`).

mod sabnzbd_api;
mod sabnzbd_client;
mod sabnzbd_settings;

pub use sabnzbd_client::Sabnzbd;
pub(crate) use sabnzbd_settings::{fields, validate};

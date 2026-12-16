//! Metadata files for media servers (upstream's `Extras/Metadata`; D71):
//! the Kodi (XBMC) / Emby consumer's NFOs and images in series folders.

pub mod kodi;
mod nfo_xml;
mod writer;

pub use writer::{move_after_rename, write_imported, write_series};

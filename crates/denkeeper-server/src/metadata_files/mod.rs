//! Metadata files for media servers (upstream's `Extras/Metadata`; D71):
//! the Kodi (XBMC) / Emby consumer's NFOs and images in series folders, and
//! the Roksbox, WDTV and Plex consumers' files (D91).

pub mod kodi;
mod nfo_xml;
pub mod other_consumers;
mod writer;

pub use writer::{move_after_rename, write_imported, write_series};

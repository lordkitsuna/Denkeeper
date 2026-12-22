//! Metadata files for media servers (upstream's `Extras/Metadata`; D71):
//! the Kodi (XBMC) / Emby consumer's NFOs and images in series folders, and
//! the Roksbox, WDTV and Plex consumers' files (D91); Radarr's consumers'
//! files in movie folders (D149, D150); Lidarr's in artist folders
//! (D177).

pub mod kodi;
pub mod movie_consumers;
pub mod movie_kodi;
mod movie_writer;
pub mod music_consumers;
pub(crate) mod music_writer;
mod nfo_xml;
pub mod other_consumers;
mod writer;

pub use movie_writer::{
    move_movie_metadata_after_rename, write_imported_movie, write_movie, write_movie_images,
};
pub use writer::{move_after_rename, write_imported, write_series};

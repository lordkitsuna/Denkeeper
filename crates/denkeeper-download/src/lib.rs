//! Download clients (D22): what a client holds, adding and removing
//! downloads, and each implementation's settings fields.

mod blackhole;
mod deluge;
mod download_client;
mod download_client_error;
mod download_client_item;
mod fetch_error;
mod implementation;
mod movie_settings;
mod music_settings;
mod nzb_fetch;
mod nzbget;
mod os_path;
mod qbittorrent;
mod remote_path;
mod rtorrent;
mod sabnzbd;
mod torrent_fetch;
mod torrent_info;
mod transmission;

pub use blackhole::{Blackhole, BlackholeKind};
pub use deluge::Deluge;
pub use nzb_fetch::{fetch_nzb, validate_nzb};
pub use nzbget::Nzbget;
pub use qbittorrent::QBittorrent;
pub use rtorrent::RTorrent;
pub use sabnzbd::Sabnzbd;
pub use transmission::Transmission;

pub use denkeeper_profiles::DownloadProtocol;
pub use download_client::{AddRequest, DownloadClient, DownloadSource, RemoveData, SeedGoal};
pub use download_client_error::DownloadClientError;
pub use download_client_item::{
    ClientFolders, DownloadClientItem, DownloadItemStatus, UnknownItemStatus,
};
pub use fetch_error::FetchError;
pub use implementation::{Implementation, find_implementation, implementations};
pub use movie_settings::{
    LIBRARY_SETTINGS, SERIES_ONLY_SETTINGS, is_library_setting, movie_failures, series_settings,
};
pub use music_settings::{MUSIC_SETTINGS, music_failures};
pub use remote_path::{RemotePathMapping, as_directory, remap_remote_to_local};
pub use torrent_fetch::fetch_torrent;
pub use torrent_info::{
    TorrentInfoError, file_names_from_torrent, info_hash_from_magnet, info_hash_from_torrent,
};

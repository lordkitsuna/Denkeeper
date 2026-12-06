//! Download clients (D22): what a client holds, adding and removing
//! downloads, and each implementation's settings fields.

mod download_client;
mod download_client_error;
mod download_client_item;
mod implementation;
mod os_path;
mod transmission;

pub use transmission::Transmission;

pub use download_client::{AddRequest, DownloadClient, DownloadSource, RemoveData};
pub use download_client_error::DownloadClientError;
pub use download_client_item::{DownloadClientItem, DownloadItemStatus};
pub use implementation::{DownloadProtocol, Implementation, find_implementation, implementations};

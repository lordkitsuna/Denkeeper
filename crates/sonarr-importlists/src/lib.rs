//! Import lists (upstream's `NzbDrone.Core/ImportLists`; D45): the lists
//! series are added from. Each implementation has upstream's settings,
//! validator and test, and fetches the list's items; matching them to
//! series and adding them is the server's.

mod custom_list;
mod implementation;
mod import_list;
mod import_list_error;
mod import_list_item;
mod list_http;
mod plex_rss_list;
mod sonarr_list;

pub use implementation::{Implementation, ListType, find_implementation, implementations};
pub use import_list::ImportList;
pub use import_list_error::ImportListError;
pub use import_list_item::{ImportListItem, SeasonMonitoring};

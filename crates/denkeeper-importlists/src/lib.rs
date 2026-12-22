//! Import lists (upstream's `NzbDrone.Core/ImportLists`; D45): the lists
//! series are added from, Radarr's lists movies are added from (D160; its TMDb lists, D165),
//! and Lidarr's lists artists and albums are added from (D177). Each implementation has upstream's settings,
//! validator and test, and fetches the list's items; matching them to
//! series and adding them is the server's.

mod custom_list;
mod implementation;
mod import_list;
mod import_list_error;
mod import_list_item;
mod list_http;
mod movie_feed_lists;
mod movie_import_list;
mod movie_list_item;
mod music_import_list;
mod music_list_item;
mod music_lists;
mod plex_rss_list;
mod radarr_list;
mod sonarr_list;
mod tmdb_lists;

pub use implementation::{
    Implementation, ListType, find_implementation, find_movie_implementation,
    find_music_implementation, implementations, movie_implementations, music_implementations,
};
pub use import_list::ImportList;
pub use import_list_error::ImportListError;
pub use import_list_item::{ImportListItem, SeasonMonitoring};
pub use movie_import_list::MovieImportList;
pub use movie_list_item::MovieListItem;
pub use music_import_list::{MusicImportList, distinct};
pub use music_list_item::MusicListItem;
pub use tmdb_lists::{TMDB_MAX_PAGES, TmdbPaging, TmdbPlan};

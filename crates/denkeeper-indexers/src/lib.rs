//! Newznab and Torznab indexers (upstream `Indexers/Newznab`,
//! `Indexers/Torznab`): capabilities, search requests, feed parsing and the
//! settings fields (D23).

mod cleanse_message;
mod implementation;
mod indexer_error;
mod newznab_capabilities;
mod newznab_indexer;
mod newznab_settings;
mod release_info;
mod request_generator;
mod rss_mark;
mod rss_parser;
mod search_criteria;
mod xml_dates;

pub use cleanse_message::cleanse_message;
pub use denkeeper_profiles::DownloadProtocol;
pub use implementation::{Implementation, find_implementation, implementations};
pub use indexer_error::IndexerError;
pub use newznab_capabilities::{Capabilities, Category, parse_capabilities};
pub use newznab_indexer::{Indexer, SearchMemo, page_size};
pub use newznab_settings::{Flavor, NewznabSettings, SHARED_SETTINGS, movie_language_options};
pub use release_info::{IndexerFlags, ReleaseInfo};
pub use request_generator::{
    PagedRequest, RequestChain, movie_recent_requests, movie_search_requests,
    music_recent_requests, music_search_requests, recent_requests, search_requests,
};
pub use rss_mark::{RecentReleases, RssMark};
pub use rss_parser::parse_feed;
pub use search_criteria::{
    AlbumQuery, MovieSearchCriteria, MusicSearchCriteria, SearchCriteria, SearchKind, SeriesIds,
    clean_scene_title, music_query_title,
};

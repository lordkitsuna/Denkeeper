//! Metadata providers for Denkeeper: the TMDB client, the series refresh,
//! TheXEM's scene numbering and movies (docs/DECISIONS.md D13, D14, D77, D99).

mod lookup;
mod movie_collection;
mod movie_metadata;
mod refresh;
pub mod tmdb;
pub mod xem;

pub use lookup::{LookupTerm, SeriesCandidate, lookup_series, parse_term, title_slug};
pub use movie_collection::{collection_info, fetch_collection};
pub use movie_metadata::{
    DEFAULT_CERTIFICATION_COUNTRY, DiscoverSource, MovieCandidate, MovieRefreshError, MovieTerm,
    discover_movies, lookup_movies, movie_metadata, movie_title_slug, parse_movie_term,
    refresh_movie, sort_title as movie_sort_title,
};
pub use refresh::{RefreshError, RefreshReport, metadata_from_details, refresh_series};

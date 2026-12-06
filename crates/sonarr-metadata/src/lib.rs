//! Metadata providers for sonarr-rs: the TMDB client and the series refresh
//! (docs/DECISIONS.md D13, D14).

mod lookup;
mod refresh;
pub mod tmdb;

pub use lookup::{LookupTerm, SeriesCandidate, lookup_series, parse_term, title_slug};
pub use refresh::{RefreshError, RefreshReport, metadata_from_details, refresh_series};

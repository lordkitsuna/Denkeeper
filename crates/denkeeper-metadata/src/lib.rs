//! Metadata providers for Denkeeper: the TMDB client, the series refresh
//! and TheXEM's scene numbering (docs/DECISIONS.md D13, D14, D77).

mod lookup;
mod refresh;
pub mod tmdb;
pub mod xem;

pub use lookup::{LookupTerm, SeriesCandidate, lookup_series, parse_term, title_slug};
pub use refresh::{RefreshError, RefreshReport, metadata_from_details, refresh_series};

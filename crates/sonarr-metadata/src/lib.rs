//! Metadata providers for sonarr-rs: the TMDB client and the series refresh
//! (docs/DECISIONS.md D13, D14).

mod refresh;
pub mod tmdb;

pub use refresh::{RefreshError, RefreshReport, refresh_series};

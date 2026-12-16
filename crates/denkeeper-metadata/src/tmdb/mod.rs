//! The Movie Database (TMDB) API v3, the default metadata source (D13).

pub mod models;
pub(crate) mod tmdb_client;

pub use tmdb_client::{TMDB_API_BASE, TMDB_IMAGE_BASE, TmdbClient, TmdbError};

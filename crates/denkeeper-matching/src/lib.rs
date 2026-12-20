//! From a parsed release to a series and its episodes (docs/DECISIONS.md D14,
//! D21), ported in part from Sonarr's `ParsingService` (GPLv3, Copyright Team
//! Sonarr), or to a movie (D128, from Radarr's). Pure functions over data the
//! caller loads; nothing here does I/O.

pub mod episode_match;
pub mod find_movie;
pub mod find_series;
pub mod library;
mod season_parts;

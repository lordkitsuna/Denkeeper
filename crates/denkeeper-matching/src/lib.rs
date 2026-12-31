//! From a parsed release to a series and its episodes (docs/DECISIONS.md D14,
//! D21), ported in part from Sonarr's `ParsingService` (GPLv3, Copyright Team
//! Sonarr), or to a movie (D128, from Radarr's). Pure functions over data the
//! caller loads; nothing here does I/O. Music (D177) follows Lidarr's
//! parsing service and its fuzzy artist and album finding, and its
//! identification of files (distances, the track mapping).

pub mod episode_match;
pub mod file_match;
pub mod find_movie;
pub mod find_music;
pub mod find_series;
pub mod fuzzy;
pub mod iso_countries;
pub mod library;
pub mod munkres;
pub mod music_distance;
pub mod music_filename;
pub mod music_grouping;
mod season_parts;
pub mod title_season;

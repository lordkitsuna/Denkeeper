//! Naming episode files, season and series folders, movie files and
//! folders (`movie_file_name_builder`, Radarr's; D141), and track files
//! and artist folders (`track_file_name_builder`, Lidarr's; D177), and
//! extra versions' names (`versions`; D186) (upstream's
//! `NzbDrone.Core/Organizer`: `FileNameBuilder`, `NamingConfig`, the
//! sample and validation services; D42). Ported from Sonarr (GPLv3,
//! Copyright Team Sonarr). Pure functions: the caller supplies the series,
//! episodes and file.

pub mod file_name_builder;
pub mod file_name_sample;
pub mod file_name_validation;
pub mod movie_file_name_builder;
pub mod naming_config;
mod naming_input;
mod title_forms;
mod token_match;
pub mod track_file_name_builder;
pub mod versions;

pub use file_name_builder::NamingFormatError;
pub use naming_config::{ColonReplacement, MultiEpisodeStyle, NamingConfig};
pub use naming_input::{NamingEpisode, NamingFile, NamingFormat, NamingSeries, NamingSeriesType};

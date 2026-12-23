//! Release and file name parsing, ported from Sonarr's `NzbDrone.Core/Parser`
//! (GPLv3, Copyright Team Sonarr). Pure functions over strings; nothing here
//! touches the database or the network (docs/DECISIONS.md D20).

pub mod cue_sheet;
pub mod language;
pub mod language_parser;
pub mod movie_language;
pub mod movie_language_parser;
pub mod movie_quality;
pub mod movie_quality_parser;
pub mod movie_release_group_parser;
pub mod movie_title_parser;
pub mod music_quality;
pub mod music_quality_parser;
pub mod music_title;
pub mod music_title_parser;
pub mod parsed_episode_info;
pub mod parsed_movie_info;
mod patterns;
pub mod quality;
pub mod quality_parser;
pub mod release_group_parser;
mod text;
pub mod title_parser;
pub mod upstream_regex;

pub use text::{remove_accent, remove_diacritics};

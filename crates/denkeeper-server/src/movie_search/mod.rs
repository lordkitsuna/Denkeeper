//! Finding movies (17g): Radarr's release decisions for a movie (D133),
//! its searches (D134), grabs (D135), and processing decisions with
//! pending releases (D137), the search commands (D139) and RSS sync (D140).

pub mod movie_decision;
pub mod movie_grab;
pub mod movie_json;
pub mod movie_languages;
pub mod movie_process;
pub mod movie_release_search;
pub mod movie_rss_sync;
pub mod movie_search_commands;
pub mod movie_specs;
pub mod movie_version_search;

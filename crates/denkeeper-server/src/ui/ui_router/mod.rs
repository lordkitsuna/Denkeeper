//! The web UI's routes (D29): sign-in and static files open, every page
//! behind [`ui_access::require_viewer`], every POST behind
//! [`ui_access::same_origin`], and the pages whose GETs start outside
//! work (interactive searches, D192; the add pages' TMDB and MusicBrainz
//! lookups, the import pages' folder scans, Cleanup's client lists,
//! D235) behind [`ui_access::same_origin_navigation`]. One file per area of
//! the sidebar; `app.rs` puts them together.
//!
//! [`ui_access::require_viewer`]: crate::ui::ui_access::require_viewer
//! [`ui_access::same_origin`]: crate::ui::ui_access::same_origin
//! [`ui_access::same_origin_navigation`]: crate::ui::ui_access::same_origin_navigation

mod activity;
mod app;
mod movie_settings;
mod movies;
mod music;
mod music_settings;
mod series;
mod settings;
mod shared;
mod system;

pub use app::router;

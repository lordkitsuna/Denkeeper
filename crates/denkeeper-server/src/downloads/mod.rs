//! Watching download clients (D8, D22): matching what they hold, the
//! tracked download states, and the poll that keeps the rows current,
//! the movies' too (D138).

pub mod awaiting_removal;
pub mod cleanup;
pub mod failed;
pub(crate) mod failed_common;
pub mod monitor;
pub mod movie_failed;
pub mod movie_poll;
pub mod music_failed;
pub mod music_poll;
pub mod path_mappings;
pub(crate) mod poll_common;
pub mod release_match;
pub mod stalled;
pub mod tracked_state;

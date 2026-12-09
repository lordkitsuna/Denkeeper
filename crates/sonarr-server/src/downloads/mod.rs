//! Watching download clients (D8, D22): matching what they hold, the
//! tracked download states, and the poll that keeps the rows current.

pub mod cleanup;
pub mod failed;
pub mod monitor;
pub mod path_mappings;
pub mod release_match;
pub mod tracked_state;

//! Importing an existing Sonarr database (D35): reading `sonarr.db`
//! through the system `sqlite3` program.

pub mod sonarr_model;
pub mod sqlite_reader;
#[cfg(test)]
pub(crate) mod test_fixture;

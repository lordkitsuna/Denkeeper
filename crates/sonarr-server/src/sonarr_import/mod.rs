//! Importing an existing Sonarr database (D35): reading `sonarr.db`
//! through the system `sqlite3` program.

pub mod apply_settings;
pub mod dry_run;
pub mod import_plan;
pub mod sonarr_model;
pub mod sqlite_reader;
#[cfg(any(test, feature = "db-tests"))]
#[doc(hidden)]
pub mod test_fixture;

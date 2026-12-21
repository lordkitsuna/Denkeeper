//! Importing an existing Radarr database (D176) into the movies' library,
//! read as the Sonarr import reads `sonarr.db` (D35).

pub mod radarr_library;
pub mod radarr_model;
pub mod radarr_plan;
pub mod radarr_providers;
pub mod radarr_run;
#[cfg(any(test, feature = "db-tests"))]
#[doc(hidden)]
pub mod test_fixture;

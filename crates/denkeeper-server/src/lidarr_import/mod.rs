//! Importing an existing Lidarr database (D177, 19l) into the music
//! library, read as the Sonarr and Radarr imports read theirs (D35,
//! D176).

pub mod lidarr_library;
pub mod lidarr_model;
pub mod lidarr_plan;
pub mod lidarr_providers;
pub mod lidarr_run;
#[cfg(any(test, feature = "db-tests"))]
#[doc(hidden)]
pub mod test_fixture;

//! Music > Library Import (D196, 22h): artists added from folders already
//! on disk, once the user has reviewed who each folder is by. Who a
//! folder is by, and the background commands that identify the folders
//! and add the confirmed artists.

pub mod add_job;
pub mod folder_identity;
pub mod identify_job;

//! TheXEM (thexem.info): scene numbering for series XEM maps, keyed by TVDB
//! id (upstream's `DataAugmentation/Xem`; D77). Sonarr's own mapping
//! service isn't used (the owner's choice).

mod scene_numbers;
mod update;
mod xem_client;

pub use scene_numbers::{OfficialNumber, scene_entries};
pub use update::{SceneUpdate, update_scene_numbering};
pub use xem_client::{XEM_BASE, XemClient, XemError, XemMapping, XemName, XemNames, XemNumbers};

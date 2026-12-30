//! Media info read with ffprobe when the system has it (D241).

pub mod augment;
pub mod infos;
pub mod model;
pub mod probe;

pub use infos::MediaInfos;
pub use model::MediaInfoModel;

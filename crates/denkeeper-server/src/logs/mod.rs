//! Log files: the daily files `tracing` writes, and `archive.log.zst`,
//! where old days are kept compressed (D33).

pub mod database_log;
pub mod log_archive;
pub mod log_files;
pub mod zstd_frames;

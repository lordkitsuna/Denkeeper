//! Importing tracks (19h; D177): reading audio tags, identifying files
//! as library releases, judging them for import, importing them with their extra files,
//! deleting track files; cue sheet images cut into tracks (D191).

pub mod asf_tag;
pub mod audio_tag;
pub mod audio_tag_write;
pub mod cue_import;
pub mod cue_split;
pub mod downloaded_albums_scan;
pub mod fingerprint;
pub mod identification;
pub mod music_disk_scan;
pub(crate) mod music_extras;
pub mod music_import_approved;
pub mod music_import_decision;
pub mod music_import_download;
pub mod music_manual_import;
pub mod track_file_deletion;
pub(crate) mod track_naming;
pub mod track_rename;
pub mod track_retag;

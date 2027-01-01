//! Download clients, tracked downloads and remote path mappings
//! (docs/DECISIONS.md D8, D22, D41).

mod awaiting_removal;
mod cleanup;
mod deleted_downloads;
mod download_client;
mod download_file;
mod pending_release;
mod reflinked_source;
mod remote_path_mapping;
mod season_downloads;
mod season_replacement;
mod stalled;
mod tracked_download;
mod tracked_state;

pub use awaiting_removal::{
    AwaitingRemoval, RemoveLater, awaiting_removal, awaiting_removals, awaiting_removals_of_client,
    remove_awaiting_on_seed_goal, save_remove_awaiting_on_seed_goal, set_awaiting_removal,
    set_remove_later,
};
pub use cleanup::{DownloadOutcome, download_outcomes, library_file_paths, tracked_output_paths};
pub use deleted_downloads::{
    ItemDownload, item_download_ids, item_downloads, item_file_paths, remove_deleted_downloads,
    save_remove_deleted_downloads,
};
pub use download_client::{
    DownloadClientDefinition, DownloadClientRow, client_folders, delete_download_clients,
    download_client, download_clients, folders_due, indexers_naming_clients,
    insert_download_client, record_folders, record_poll, update_download_client,
};
pub use download_file::{DownloadFile, download_files, set_download_file};
pub use pending_release::{
    NewPendingRelease, PendingRelease, delete_pending_releases, hold_release, pending_releases,
    series_pending_releases,
};
pub use reflinked_source::{
    ReflinkedSource, forget_reflinked_sources, record_reflinked_source, reflinked_sources,
};
pub use remote_path_mapping::{
    RemotePathMappingRow, SaveMappingError, delete_remote_path_mapping, insert_remote_path_mapping,
    remote_path_mapping, remote_path_mappings, update_remote_path_mapping,
};
pub use season_downloads::{SeasonDownload, season_file_downloads};
pub use season_replacement::{
    GrabbedPack, ReplacedSingle, SeasonGap, SeasonReplacement, grabbed_packs,
    grabbed_season_replacement, latest_season_replacement, record_season_pack_search,
    replaced_singles_of_client, replacement_singles, season_gaps, set_replaced_single_removed,
    set_season_replacement_failed, set_season_replacement_grabbed, set_season_replacement_imported,
    stale_season_replacements, start_season_replacement,
};
pub use stalled::{
    mark_stalled_downloads, restart_stall_clocks, save_stalled_download_minutes,
    stalled_download_minutes,
};
pub use tracked_download::{
    ClientView, Grab, GrabbedFrom, GrabbedVersion, ImportedMark, MatchUpdate, MovieGrab, MusicGrab,
    StatusMessage, TrackedDownload, TrackedUpdate, apply_poll, blocked_downloads_to_announce,
    claim_imported_marks, claim_manual_interaction_notice, database_now,
    delete_gone_tracked_downloads, imported_marks_due, movie_queue_downloads, movie_queue_listing,
    music_queue_downloads, queue_downloads, queue_listing, record_grab, record_movie_grab,
    record_music_grab, set_import_outcome, set_tracked_state, stop_tracking, tracked_download,
    tracked_download_by_download_id, tracked_downloads_for_poll, tracked_downloads_in_state,
    tracked_downloads_of_client,
};
pub use tracked_state::TrackedState;

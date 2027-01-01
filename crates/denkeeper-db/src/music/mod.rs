//! The music library (D177): Lidarr's quality definitions, quality
//! profiles, metadata profiles, delay and release profiles; artists,
//! albums, releases and tracks; what matching and decisions read of them;
//! downloads' history, blocklist and pending releases; track files and
//! their extra files; Music > Library Import's albums, local albums and
//! the files it left behind; the library's reset.

mod music_album;
mod music_album_card;
mod music_artist;
mod music_blocklist;
mod music_candidates;
mod music_delay_profile;
mod music_exclusion;
mod music_extra_file;
mod music_folder_album;
mod music_history;
mod music_history_event;
mod music_import_list;
mod music_leftover;
mod music_library_reset;
mod music_local_album;
mod music_match_data;
mod music_naming;
mod music_pending;
mod music_profile;
mod music_release_profile;
mod music_root_folder;
mod track_file;

pub use music_album::{
    AlbumChoice, AlbumEdit, AlbumSelection, AlbumView, NextLastAlbums, ReleaseView, TrackSelection,
    TrackView, album_choices, album_ids, album_views, delete_album, delete_album_in,
    next_and_last_albums, set_album_any_release_ok, set_album_last_search, set_album_monitoring,
    track_views, update_album,
};
pub use music_album_card::{AlbumCard, AlbumCardQuery, AlbumCards, AlbumOrigin, album_cards};
pub use music_artist::{
    AlbumForRefresh, AlbumInput, AlbumMerge, ArtistBrief, ArtistEdit, ArtistForRefresh,
    ArtistMetadataInput, ArtistView, LOCAL_ID_PREFIX, MergedAlbum, NewArtist, ReleaseInput,
    StoredAlbum, TrackInput, add_artist, album_for_refresh, album_id_by_foreign,
    albums_merged_by_release, artist_albums, artist_briefs, artist_for_refresh,
    artist_id_by_foreign, artist_path_for_move, artist_views, artist_views_of, change_artist_tags,
    clear_artist_add_options, delete_album_row, delete_albums_except, delete_artist,
    finish_artist_move, finish_artist_refresh, insert_artist, is_local_id, kept_albums,
    lock_deletable_album, mark_album_added, merge_album, note_credited_artist, removable_albums,
    removed_artists, repath_track_files, set_albums_monitored, set_artist_added, set_artist_images,
    set_artist_metadata_status, set_artist_pending_path, stored_albums, take_albums_to_search,
    update_artist, update_artist_metadata, upsert_artist_metadata, write_album,
};
pub use music_blocklist::{
    MusicBlocklistRow, MusicBlocklistSort, NewMusicBlocklist, delete_music_blocklist,
    music_blocklist_count, music_blocklist_of, music_blocklist_page,
};
pub use music_candidates::{
    AlbumImportFacts, AlbumNfoFacts, LibraryRelease, RecordingRelease, ReleaseIds, ReleaseNaming,
    TrackNfoRow, album_import_facts, album_nfo_facts, album_release_counts,
    delete_unmapped_track_file_at, library_releases, release_by_foreign_id, release_naming,
    release_of_track, releases_by_recording_ids, set_monitored_release, set_track_file_path,
    track_file_at, track_nfo_rows,
};
pub use music_delay_profile::{
    delete_music_delay_profile, insert_music_delay_profile, music_delay_profile,
    music_delay_profiles, reorder_music_delay_profiles, update_music_delay_profile,
};
pub use music_exclusion::{
    MusicExclusionRow, conflicting_music_exclusion, delete_music_exclusion, exclude_music,
    excluded_music_ids, insert_music_exclusion, music_exclusion, music_exclusions, unexclude_music,
    update_music_exclusion,
};
pub use music_extra_file::{
    MusicExtraFile, NewMusicExtraFile, attach_music_extra_files, delete_music_extra_files,
    detach_music_extra_files, move_music_extra_file, music_extra_files,
    set_music_extra_file_extension,
};
pub use music_folder_album::{
    AddedAlbumLink, FolderAlbumIdentification, FolderAlbumStatusCount, FoundFolderAlbum,
    MusicFolderAlbum, MusicFolderAlbumCounts, added_album_links, albums_in_library,
    any_folder_albums_to_add, claim_next_folder_albums, confirm_folder_album,
    confirm_folder_albums_with_status, finish_folder_album, folder_album, folder_album_counts,
    folder_album_roots_identifying, folder_album_status_counts, folder_albums,
    include_folder_album, music_folder_job_active, music_root_unreadable_folders,
    next_pending_folder_album, queue_confirmed_folder_albums, requeue_adding_folder_albums,
    search_folder_album, skip_folder_album, sync_folder_albums, track_file_paths_under,
    write_folder_album_identification,
};
pub use music_history::{
    MusicHistoryFilter, MusicHistoryRow, MusicHistorySort, NewMusicHistory, album_history_of,
    music_grabs_of_download, music_grabs_of_downloads, music_history_count, music_history_entry,
    music_history_of, music_history_of_download, music_history_page, music_history_since,
    music_latest_grabs, music_outcomes_of_downloads,
};
pub use music_history_event::MusicHistoryEvent;
pub use music_import_list::{
    MusicImportListDefinition, MusicImportListRow, delete_music_import_lists,
    insert_music_import_list, music_import_list, music_import_lists,
    music_import_lists_paused_by_reset, music_list_statuses, pause_music_import_lists_for_reset,
    record_music_list_failure, record_music_list_synced, resume_music_import_lists_paused_by_reset,
    update_music_import_list,
};
pub use music_leftover::{
    MusicLeftover, NewMusicLeftover, add_music_leftovers, delete_music_leftovers, music_leftover,
    music_leftovers,
};
pub use music_library_reset::{
    MusicLibraryCounts, MusicResetError, RESET_CANCELS, music_library_counts, reset_music_library,
};
pub use music_local_album::{
    LocalAlbum, LocalAlbumArtist, LocalTrack, NewLocalArtist, StoredLocalAlbum, new_local_id,
    set_album_images, store_local_album,
};
pub use music_match_data::{
    AlbumMatchRow, ArtistJudgeRow, MissingAlbum, WantedAlbum, album_artist, artist_album_matches,
    artist_judge_row, cutoff_unmet_albums, is_local_album, missing_albums, music_artist_identities,
    wanted_missing_albums,
};
pub use music_naming::{music_naming_config, save_music_naming_config};
pub use music_pending::{
    MusicPendingRelease, NewMusicPendingRelease, delete_music_pending_releases, hold_music_release,
    music_pending_of, music_pending_releases,
};
pub use music_profile::{
    DeleteMusicProfileError, MusicMetadataProfileInput, MusicMetadataProfileRow,
    MusicQualityDefinitionInput, MusicQualityDefinitionRow, MusicQualityProfileInput,
    MusicQualityProfileRow, delete_music_metadata_profile, delete_music_quality_profile,
    insert_music_metadata_profile, insert_music_quality_profile, music_metadata_profiles,
    music_quality_definitions, music_quality_profiles, update_music_metadata_profile,
    update_music_quality_definitions, update_music_quality_profile,
};
pub use music_release_profile::{
    MusicReleaseProfile, delete_music_release_profile, insert_music_release_profile,
    music_release_profile, music_release_profiles, update_music_release_profile,
};
pub use music_root_folder::{
    MusicRootFolder, MusicRootFolderSettings, artist_paths, delete_music_root_folder,
    insert_music_root_folder, music_root_folder, music_root_folders, update_music_root_folder,
};
pub use track_file::{
    ForeignTrack, NewTrackFile, ScannedTrackFile, TrackFileEdit, TrackFileRow, TrackFileSelection,
    TrackTagFacts, albums_missing_tracks, delete_track_files, set_track_file_date_added,
    set_track_file_size, track_files, track_tag_facts, tracks_by_foreign_ids,
    unlink_album_track_files, update_track_files,
};

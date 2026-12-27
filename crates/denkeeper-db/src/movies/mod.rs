//! The movie library (D98, D99, D100): movies, their tags, alternative
//! titles and translations (D127), what matching reads (D128), movie
//! quality definitions and profiles, delay and release profiles (D105),
//! history and blocklist (D135, D136), pending releases (D137), movie
//! files and Radarr's naming settings (D141), their extra files (D146),
//! cast and crew (D147), Radarr's metadata settings (D155), collections
//! (D157), import list exclusions (D159), import lists (D160) and
//! what their sync keeps (D161, D162), and extra versions with their
//! files (D186).

mod movie;
mod movie_blocklist;
mod movie_collection;
mod movie_credit;
mod movie_delay_profile;
mod movie_exclusion;
mod movie_extra_file;
mod movie_file;
mod movie_history;
mod movie_history_event;
mod movie_import_list;
mod movie_list_sync;
mod movie_match_data;
mod movie_naming;
mod movie_pending;
mod movie_quality;
mod movie_release_profile;
mod movie_version;

pub use movie::{
    MovieMetadata, MovieRow, MovieSettings, MovieTranslation, NewMovie, TitleChoices,
    alternative_title, alternative_titles, delete_movie, finish_movie_move, insert_movie, movie,
    movie_by_slug, movie_by_tmdb_id, movie_path_for_move, movies, movies_by_file, movies_by_ids,
    movies_released_between, removed_movies, set_movie_added, set_movie_last_search_time,
    set_movie_monitored, set_movie_pending_path, set_movie_status, set_title_choice,
    take_movie_add_options, title_choices, translations, update_movie_metadata,
    update_movie_settings,
};
pub use movie_blocklist::{
    MovieBlocklistFilter, MovieBlocklistRow, MovieBlocklistSort, NewMovieBlocklist,
    delete_movie_blocklist, movie_blocklist_count, movie_blocklist_of, movie_blocklist_page,
};
pub use movie_collection::{
    CollectionInfo, CollectionPart, CollectionPartInfo, CollectionSettings, MovieCollectionRow,
    add_movie_collection, delete_movie_collection, movie_collection_id, movie_collection_parts,
    movie_collections, set_collection_movies_monitored, update_movie_collection,
    update_movie_collection_info,
};
pub use movie_credit::{
    MovieCredit, NewMovieCredit, movie_credit, movie_credits, replace_movie_credits,
};
pub use movie_delay_profile::{
    delete_movie_delay_profile, insert_movie_delay_profile, movie_delay_profile,
    movie_delay_profiles, reorder_movie_delay_profiles, update_movie_delay_profile,
};
pub use movie_exclusion::{
    MovieExclusionRow, MovieExclusionSort, add_movie_exclusions, conflicting_movie_exclusion,
    delete_movie_exclusions, movie_exclusion, movie_exclusion_count, movie_exclusion_page,
    movie_exclusions, update_movie_exclusion,
};
pub use movie_extra_file::{
    MovieExtraFile, NewMovieExtraFile, delete_movie_extra_files, move_movie_extra_file,
    movie_extra_files, movie_files_extras, upsert_movie_extra_file,
};
pub use movie_file::{
    MovieFileEdit, MovieFileRow, NewMovieFile, delete_movie_files, movie_files,
    set_movie_file_date_added, set_movie_file_path, set_movie_file_size, update_movie_file,
};
pub use movie_history::{
    MovieHistoryFilter, MovieHistoryRow, MovieHistorySort, NewMovieHistory, movie_grab_of_download,
    movie_grabs_of_downloads, movie_history_count, movie_history_entry, movie_history_of,
    movie_history_page, movie_history_since, movie_outcomes_of_downloads,
};
pub use movie_history_event::MovieHistoryEvent;
pub use movie_import_list::{
    MovieImportListDefinition, MovieImportListRow, delete_movie_import_lists,
    insert_movie_import_list, movie_import_list, movie_import_lists, movie_list_sync_level,
    save_movie_list_sync_level, update_movie_import_list,
};
pub use movie_list_sync::{
    ListedMovieMetadata, MovieListItemRow, movie_list_items, movie_list_metadata,
    movie_list_statuses, record_movie_list_failure, record_movie_list_synced,
    replace_movie_list_items, save_movie_list_metadata, trim_movie_list_metadata,
};
pub use movie_match_data::movie_identities;
pub use movie_naming::{
    movie_certification_country, movie_naming_config, save_movie_certification_country,
    save_movie_naming_config,
};
pub use movie_pending::{
    MoviePendingRelease, NewMoviePendingRelease, delete_movie_pending_releases, hold_movie_release,
    movie_pending_of, movie_pending_releases,
};
pub use movie_quality::{
    DeleteMovieProfileError, MovieQualityDefinitionInput, MovieQualityDefinitionRow,
    MovieQualityProfileInput, MovieQualityProfileRow, delete_movie_quality_profile,
    insert_movie_quality_profile, movie_quality_definitions, movie_quality_profiles,
    update_movie_quality_definitions, update_movie_quality_profile,
};
pub use movie_release_profile::{
    MovieReleaseProfile, delete_movie_release_profile, insert_movie_release_profile,
    movie_release_profile, movie_release_profiles, update_movie_release_profile,
};
pub use movie_version::{
    DownloadOwner, MovieVersionDeletion, MovieVersionFile, MovieVersionRow, SaveMovieVersionError,
    TrackedMovieDownload, add_movie_version, delete_movie_version, delete_movie_version_files,
    download_versions, history_versions, insert_movie_version_file, link_download_version,
    link_history_version, movie_tracked_downloads, movie_version, movie_version_files,
    movie_version_history, movie_versions, set_movie_version_file_path,
    set_movie_version_file_size, tracked_download_owner, update_movie_version,
    version_downloads_in_queue,
};

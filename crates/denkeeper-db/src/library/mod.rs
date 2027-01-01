//! The library: series, episodes, orderings and files (docs/DECISIONS.md D13, D14).

mod auto_tag;
mod calendar;
mod episode;
mod episode_file;
mod extra_file;
mod library_view;
mod match_data;
mod monitoring;
mod ordering;
mod pending_add;
mod root_folder;
mod scene_numbering;
mod series;
mod series_version;
mod tag;
mod wanted;

pub use auto_tag::{
    AutoTagRow, NewAutoTag, SaveAutoTagError, auto_tag, auto_tags, auto_tags_in, change_movie_tags,
    change_series_tags, delete_auto_tag, insert_auto_tag, update_auto_tag,
};
pub use calendar::{CalendarEntry, calendar_entries};
pub use episode::{
    DisplayedEpisode, NewEpisode, TmdbEpisode, delete_episodes_without_files, displayed_episodes,
    episodes_by_external_id, episodes_numbered, insert_episode, set_episode_external_id,
    tmdb_episodes, update_episode,
};
pub use episode_file::{
    Coverage, EpisodeFileEdit, EpisodeFileRow, FileQuality, ImportedFile, NewEpisodeFile,
    StoredFile, delete_episode_files, episode_file_qualities, episode_file_rows,
    insert_episode_file, placed_by_hand, relink_episode_files, replace_episode_files, series_files,
    set_episode_file_date_added, set_episode_file_path, set_placed_by_hand, update_episode_file,
};
pub use extra_file::{
    ExtraFile, NewExtraFile, delete_extra_files, episode_files_extras, move_extra_file,
    series_extra_files, upsert_extra_file,
};
pub use library_view::{
    EpisodeFilter, EpisodeView, SeasonStatistics, SeasonTypeView, SeasonView, SeriesView,
    episode_views, season_statistics, season_type_views, season_views, series_views,
};
pub use match_data::{
    SeriesSearchInfo, series_identities, series_library, series_location, series_search_info,
};
pub use monitoring::{
    SeasonEdit, display_ordering_kind, monitor_added_episodes, new_items_monitored,
    numbering_chosen, ordering_kinds, set_episodes_monitored, set_last_search_time,
    set_numbering_chosen, set_season_monitored,
};
pub use ordering::{
    NewOrdering, NewOrderingEntry, Ordering, OrderingProvider, OrderingSeason, delete_ordering,
    insert_entry, insert_ordering, ordering_seasons, orderings_of, replace_entries,
    set_display_ordering, sync_ordering_seasons, upsert_ordering,
};
pub use pending_add::{
    AppliedAdd, MonitorRow, MonitorType, PendingAdd, SeasonChoice, apply_pending_add,
    apply_season_pass, has_pending_add, plan_monitoring, set_pending_add,
};
pub use root_folder::{
    AddRootFolderError, RootFolder, delete_movie_root_folder, delete_root_folder,
    insert_movie_root_folder, insert_root_folder, item_folders, movie_folders, movie_paths,
    movie_root_folder, movie_root_folders, root_folder, root_folders, series_paths,
};
pub use scene_numbering::{
    OrderingNumber, SceneEntry, SceneSource, SceneTitle, ordering_numbers, replace_scene_entries,
    replace_scene_titles, set_use_scene_numbering,
};
pub use series::{
    ExternalProvider, MetadataProvider, NewSeries, Series, SeriesChoices, SeriesEdit,
    SeriesMetadata, SeriesName, SeriesRefreshFacts, SeriesStatus, SeriesType, delete_series,
    external_ids, finish_series_move, get_series, insert_series, missing_tags,
    series_by_external_id, series_external_id, series_id_by_slug, series_ids_by_provider,
    series_names, series_path_for_move, series_quality_profiles, series_refresh_facts,
    set_series_added, set_series_choices, set_series_external_id, set_series_pending_path,
    set_series_status, set_series_tags, update_series, update_series_metadata,
};
pub use series_version::{
    EpisodeVersionFile, RecordedSeriesDownload, SaveSeriesVersionError, SeriesVersionDeletion,
    SeriesVersionRow, TrackedSeriesDownload, add_series_version, delete_episode_version_files,
    delete_series_version, episode_version_files, link_series_download_version,
    link_series_history_version, recorded_series_download, replace_episode_version_files,
    series_download_versions, series_history_versions, series_tracked_downloads, series_version,
    series_version_downloads_in_queue, series_versions, set_episode_version_file_path,
    update_series_version,
};
pub use tag::{
    Tag, TagChangeError, TagUsage, add_tag, delete_tag, ensure_tag, rename_tag, tag, tag_usage,
    tags,
};
pub use wanted::{
    CutoffQualities, WantedFilter, WantedOrder, WantedPage, WantedSort, cutoff_page, missing_page,
};

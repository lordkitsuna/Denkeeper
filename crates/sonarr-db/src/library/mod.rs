//! The library: series, episodes, orderings and files (docs/DECISIONS.md D13, D14).

mod episode;
mod episode_file;
mod library_view;
mod ordering;
mod root_folder;
mod series;

pub use episode::{
    DisplayedEpisode, NewEpisode, delete_episodes_without_files, displayed_episodes,
    episodes_by_external_id, episodes_numbered, insert_episode, set_episode_external_id,
    update_episode,
};
pub use episode_file::{Coverage, NewEpisodeFile, insert_episode_file};
pub use library_view::{
    EpisodeFilter, EpisodeView, SeasonStatistics, SeasonTypeView, SeasonView, SeriesView,
    episode_views, season_statistics, season_type_views, season_views, series_views,
};
pub use ordering::{
    NewOrdering, NewOrderingEntry, Ordering, OrderingProvider, OrderingSeason, delete_ordering,
    insert_entry, insert_ordering, orderings_of, replace_entries, set_display_ordering,
    sync_ordering_seasons, upsert_ordering,
};
pub use root_folder::{
    AddRootFolderError, RootFolder, delete_root_folder, insert_root_folder, root_folder,
    root_folders, series_paths,
};
pub use series::{
    ExternalProvider, MetadataProvider, NewSeries, Series, SeriesMetadata, SeriesStatus,
    SeriesType, get_series, insert_series, series_by_external_id, series_external_id,
    series_ids_by_provider, set_series_external_id, update_series_metadata,
};

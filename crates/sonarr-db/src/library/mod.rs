//! The library: series, episodes, orderings and files (docs/DECISIONS.md D13, D14).

mod episode;
mod episode_file;
mod ordering;
mod series;

pub use episode::{
    DisplayedEpisode, NewEpisode, displayed_episodes, episodes_numbered, insert_episode,
    set_episode_external_id,
};
pub use episode_file::{Coverage, NewEpisodeFile, insert_episode_file};
pub use ordering::{
    NewOrdering, NewOrderingEntry, OrderingProvider, insert_entry, insert_ordering,
    set_display_ordering,
};
pub use series::{
    ExternalProvider, MetadataProvider, NewSeries, Series, SeriesStatus, SeriesType, get_series,
    insert_series, series_by_external_id, set_series_external_id,
};

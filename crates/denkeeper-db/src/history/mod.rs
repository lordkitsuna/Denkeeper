//! Episode history (upstream's `History`).

mod history_entry;

pub use history_entry::{
    HistoryEntry, HistoryFilter, LatestEvent, NewHistory, archive_history, grabbed_history,
    history, history_count, history_entry, history_since, latest_events, latest_events_for,
};

//! Episode history (upstream's `History`).

mod history_entry;

pub use history_entry::{
    HistoryEntry, HistoryFilter, NewHistory, history, history_count, history_since,
};

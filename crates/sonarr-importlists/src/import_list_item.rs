//! [`ImportListItem`]: one series a list names (upstream's
//! `ImportListItemInfo`).

/// A season's monitoring, as a list that syncs it gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeasonMonitoring {
    pub season_number: i32,
    pub monitored: bool,
}

/// A series on a list, by whichever ids the list has (0 or `None` when
/// absent).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportListItem {
    pub title: String,
    pub tvdb_id: i32,
    pub imdb_id: Option<String>,
    pub tmdb_id: i32,
    pub mal_id: i32,
    pub anilist_id: i32,
    pub year: i32,
    /// Empty unless the list syncs season monitoring.
    pub seasons: Vec<SeasonMonitoring>,
}

impl ImportListItem {
    /// Upstream's `CleanupListItems`: one of each title and ids.
    #[must_use]
    pub fn deduplicated(items: Vec<Self>) -> Vec<Self> {
        let mut kept: Vec<Self> = Vec::with_capacity(items.len());
        for item in items {
            let same = kept.iter().any(|known| {
                known.title == item.title
                    && known.tvdb_id == item.tvdb_id
                    && known.tmdb_id == item.tmdb_id
                    && known.imdb_id == item.imdb_id
            });
            if !same {
                kept.push(item);
            }
        }
        kept
    }
}

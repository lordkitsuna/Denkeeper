//! [`MovieListItem`]: one movie a list names (Radarr's `ImportListMovie`
//! as a fetch gives it; D160).

/// A movie on a list, by whichever ids the list has (0 or `None` when
/// absent).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovieListItem {
    pub title: String,
    pub tmdb_id: i32,
    pub imdb_id: Option<String>,
    /// 0 when unknown.
    pub year: i32,
}

//! [`MusicListItem`]: an artist or album a music list names (Lidarr's
//! `ImportListItemInfo` as a fetch gives it; D177).

/// An artist, or an album with its artist, by whichever names and
/// MusicBrainz ids the list has (`None` when absent). An item with an
/// album is an album; else an artist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MusicListItem {
    pub artist: Option<String>,
    pub artist_mbid: Option<String>,
    pub album: Option<String>,
    /// A release group's id.
    pub album_mbid: Option<String>,
}

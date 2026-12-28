//! Metadata providers for Denkeeper: the TMDB client, the series refresh,
//! TheXEM's scene numbering, movies and music from MusicBrainz
//! (docs/DECISIONS.md D13, D14, D77, D99, D177).

pub mod acoustid;
pub mod cover_art;
mod lookup;
mod movie_collection;
mod movie_metadata;
mod music_metadata;
mod music_refresh;
pub mod musicbrainz;
mod refresh;
pub mod tmdb;
pub mod xem;

pub use lookup::{LookupTerm, SeriesCandidate, lookup_series, parse_term, title_slug};
pub use movie_collection::{collection_info, fetch_collection};
pub use movie_metadata::{
    DEFAULT_CERTIFICATION_COUNTRY, DiscoverSource, MovieCandidate, MovieRefreshError, MovieTerm,
    RELEASE_AFTER_CINEMAS, discover_movies, lookup_movies, movie_metadata, movie_title_slug,
    parse_movie_term, physical_release_date, refresh_movie, sort_title as movie_sort_title,
};
pub use music_metadata::{
    AlbumDetails, AlbumFilter, AlbumHit, ArtistDetails, ArtistTerm, IdKind, MusicAlbum,
    MusicArtist, MusicMedium, MusicRelease, MusicTrack, SearchHit, SeriesAlbum, album_details,
    artist_details, map_album, map_artist, map_release, parse_artist_term, partial_date,
    search_albums, search_albums_by, search_all, search_artists, series_albums,
};
pub use music_refresh::{
    AddedAlbum, AlbumRefreshOutcome, ArtistRefreshError, ArtistRefreshReport, RemovedAlbums,
    metadata_input, refresh_album, refresh_artist, should_monitor_new_album, write_album_details,
    write_album_details_in,
};
pub use refresh::{
    DisplayOrderingChange, RefreshError, RefreshReport, metadata_from_details, refresh_series,
};

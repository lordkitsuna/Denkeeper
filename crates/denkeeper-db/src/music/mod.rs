//! The music library (D177): Lidarr's quality definitions, quality
//! profiles and metadata profiles; artists, albums, releases and tracks.

mod music_artist;
mod music_profile;

pub use music_artist::{
    AlbumInput, ArtistForRefresh, ArtistMetadataInput, NewArtist, ReleaseInput, StoredAlbum,
    TrackInput, add_artist, artist_for_refresh, delete_albums_except, finish_artist_refresh,
    note_credited_artist, stored_albums, update_artist_metadata, upsert_artist_metadata,
    write_album,
};

pub use music_profile::{
    MusicMetadataProfileRow, MusicQualityDefinitionRow, MusicQualityProfileRow,
    music_metadata_profiles, music_quality_definitions, music_quality_profiles,
};

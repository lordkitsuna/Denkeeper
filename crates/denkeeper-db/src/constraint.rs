//! Telling a violated constraint by its name. A table often has more than
//! one constraint of a kind (a primary key beside a unique name, a
//! partial unique index beside another, two foreign keys), so the kind
//! alone (`is_unique_violation`) can't say which rule a statement broke.
//!
//! The names are the migrations': given ones as written, PostgreSQL's
//! defaults (`<table>_<columns>_key`, `<table>_<column>_fkey`) otherwise.
//! For a unique index PostgreSQL reports the index's name.

/// Whether `error` is a database error raised by the constraint (or
/// unique index) named `constraint`.
#[must_use]
pub fn violates(error: &sqlx::Error, constraint: &str) -> bool {
    error
        .as_database_error()
        .is_some_and(|database| database.constraint() == Some(constraint))
}

/// A series' versions: one name per series, ignoring case (D186).
pub const SERIES_VERSION_NAME: &str = "series_versions_name";
/// A movie's versions: one name per movie, ignoring case (D186).
pub const MOVIE_VERSION_NAME: &str = "movie_versions_name";
/// Auto tagging rules: one name per library (D173).
pub const AUTO_TAG_NAME: &str = "auto_tags_library_name_key";
/// An auto tagging rule's tags name existing tags.
pub const AUTO_TAG_TAG: &str = "auto_tag_tags_tag_id_fkey";
/// Custom formats: one name per library.
pub const CUSTOM_FORMAT_NAME: &str = "custom_formats_library_name_key";
/// Remote path mappings: one per host and remote path.
pub const REMOTE_PATH_MAPPING: &str = "remote_path_mappings_host_remote_path_key";
/// Root folders: one per path, across the libraries.
pub const ROOT_FOLDER_PATH: &str = "root_folders_path_key";
/// Tags: one per label, ignoring case.
pub const TAG_LABEL: &str = "tags_label_unique";
/// A provider id (TMDB, TVDB, ...) names one series of the library.
pub const SERIES_EXTERNAL_ID_TAKEN: &str = "series_external_ids_one_series_per_id";
/// Lidarr's metadata profiles: one per name.
pub const MUSIC_METADATA_PROFILE_NAME: &str = "music_metadata_profiles_name_key";

/// The shows' import list exclusions: one per TVDB id and one per TMDB id
/// (D46).
pub const SERIES_EXCLUSION_TVDB: &str = "import_list_exclusions_tvdb";
pub const SERIES_EXCLUSION_TMDB: &str = "import_list_exclusions_tmdb";
/// The movies' exclusions: one per TMDB id (D159).
pub const MOVIE_EXCLUSION_TMDB: &str = "movie_import_list_exclusions_tmdb_id_key";
/// The music exclusions: one per MusicBrainz id (D177).
pub const MUSIC_EXCLUSION_FOREIGN_ID: &str = "music_import_list_exclusions_foreign_id_key";

// Providers: one name per library, ignoring case (D129 to D131).
pub const CONNECTION_NAME: &str = "connections_name_unique";
pub const DOWNLOAD_CLIENT_NAME: &str = "download_clients_name_unique";
pub const IMPORT_LIST_NAME: &str = "import_lists_name_unique";
pub const INDEXER_NAME: &str = "indexers_name_unique";
pub const METADATA_CONSUMER_NAME: &str = "metadata_consumers_name_unique";
pub const MOVIE_IMPORT_LIST_NAME: &str = "movie_import_lists_name_unique";
pub const MUSIC_IMPORT_LIST_NAME: &str = "music_import_lists_name_unique";

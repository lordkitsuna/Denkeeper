//! Radarr API v3 movie resources (`Radarr.Api.V3/Movies`; D98, D101).
//! Upstream's serializer leaves out nulls, so optional objects are skipped
//! when absent.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `MovieResource`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieResource {
    pub id: i32,
    pub title: String,
    pub original_title: Option<String>,
    /// `{id, name}`.
    pub original_language: Value,
    pub alternate_titles: Vec<AlternativeTitleResource>,
    pub secondary_year: Option<i32>,
    pub secondary_year_source_id: i32,
    pub sort_title: String,
    /// Bytes.
    pub size_on_disk: i64,
    pub status: String,
    pub overview: Option<String>,
    pub in_cinemas: Option<DateTime<Utc>>,
    pub physical_release: Option<DateTime<Utc>>,
    pub digital_release: Option<DateTime<Utc>>,
    pub release_date: Option<DateTime<Utc>>,
    pub physical_release_note: Option<String>,
    /// `MediaCover` objects.
    pub images: Value,
    pub website: Option<String>,
    pub remote_poster: Option<String>,
    pub year: i32,
    pub you_tube_trailer_id: Option<String>,
    pub studio: Option<String>,
    pub path: Option<String>,
    pub quality_profile_id: i32,
    pub has_file: bool,
    pub movie_file_id: i32,
    pub monitored: bool,
    pub minimum_availability: String,
    pub is_available: bool,
    pub folder_name: Option<String>,
    /// Minutes.
    pub runtime: i32,
    pub clean_title: String,
    pub imdb_id: Option<String>,
    pub tmdb_id: i32,
    pub title_slug: String,
    pub root_folder_path: Option<String>,
    pub folder: Option<String>,
    pub certification: Option<String>,
    pub genres: Vec<String>,
    pub keywords: Vec<String>,
    pub tags: Vec<i32>,
    pub added: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub add_options: Option<Value>,
    pub ratings: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub movie_file: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection: Option<MovieCollectionResource>,
    pub popularity: f32,
    pub last_search_time: Option<DateTime<Utc>>,
    pub statistics: MovieStatisticsResource,
}

/// `AlternativeTitleResource`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlternativeTitleResource {
    pub id: i32,
    /// `tmdb`, `mappings`, `user` or `indexer`.
    pub source_type: String,
    /// The movie's id: Denkeeper keeps no separate metadata rows.
    pub movie_metadata_id: i32,
    pub title: String,
    pub clean_title: String,
}

/// Radarr's `MetadataConfigResource` (D155): `certificationCountry` is a
/// lower-case `TMDbCountryCode` name; reading, a name in any case or its
/// number.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MovieMetadataConfigResource {
    pub id: i32,
    pub certification_country: Value,
}

/// Radarr's `ImportListMoviesResource` (D162): a movie the lists, or
/// TMDB's trending or popular movies, name, for discover.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportListMoviesResource {
    pub id: i32,
    pub title: String,
    pub sort_title: String,
    pub original_language: Value,
    pub status: String,
    pub overview: Option<String>,
    pub in_cinemas: Option<DateTime<Utc>>,
    pub physical_release: Option<DateTime<Utc>>,
    pub digital_release: Option<DateTime<Utc>>,
    pub images: Value,
    pub website: Option<String>,
    pub remote_poster: Option<String>,
    pub year: i32,
    pub you_tube_trailer_id: Option<String>,
    pub studio: Option<String>,
    pub runtime: i32,
    pub imdb_id: Option<String>,
    pub tmdb_id: i32,
    pub folder: Option<String>,
    pub certification: Option<String>,
    pub popularity: f32,
    pub genres: Vec<String>,
    pub ratings: Value,
    /// Radarr always gives one, its title and id null without a
    /// collection.
    pub collection: Value,
    pub is_excluded: bool,
    pub is_existing: bool,
    pub is_trending: bool,
    pub is_popular: bool,
    pub is_recommendation: bool,
    /// The ids of the lists naming the movie.
    pub lists: Vec<i32>,
}

impl ImportListMoviesResource {
    /// Radarr's `DiscoverMoviesResourceMapper.ToResource` over a movie
    /// resource; the flags and lists are the caller's.
    #[must_use]
    pub fn from_movie(movie: MovieResource) -> Self {
        Self {
            id: 0,
            title: movie.title,
            sort_title: movie.sort_title,
            original_language: movie.original_language,
            status: movie.status,
            overview: movie.overview,
            in_cinemas: movie.in_cinemas,
            physical_release: movie.physical_release,
            digital_release: movie.digital_release,
            images: movie.images,
            website: movie.website,
            remote_poster: movie.remote_poster,
            year: movie.year,
            you_tube_trailer_id: movie.you_tube_trailer_id,
            studio: movie.studio,
            runtime: movie.runtime,
            imdb_id: movie.imdb_id,
            tmdb_id: movie.tmdb_id,
            folder: movie.folder,
            certification: movie.certification,
            popularity: movie.popularity,
            genres: movie.genres,
            ratings: movie.ratings,
            collection: movie.collection.map_or_else(
                || serde_json::json!({"title": null, "tmdbId": 0}),
                |collection| serde_json::json!(collection),
            ),
            is_excluded: false,
            is_existing: false,
            is_trending: false,
            is_popular: false,
            is_recommendation: false,
            lists: Vec::new(),
        }
    }
}

/// Radarr's `ImportListConfigResource` (D160): `listSyncLevel` is one of
/// `disabled`, `logOnly`, `keepAndUnmonitor`, `removeAndKeep` and
/// `removeAndDelete`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MovieImportListConfigResource {
    pub id: i32,
    pub list_sync_level: Option<String>,
}

/// Radarr's `CreditResource` (D147): a role in a movie's cast or crew.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditResource {
    pub id: i32,
    pub person_name: String,
    pub credit_tmdb_id: String,
    pub person_tmdb_id: i32,
    /// The movie's id: Denkeeper keeps no separate metadata rows.
    pub movie_metadata_id: i32,
    /// `MediaCover`s: the person's `headshot`, when TMDB has one.
    pub images: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub department: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character: Option<String>,
    pub order: i32,
    /// `cast` or `crew`.
    #[serde(rename = "type")]
    pub kind: String,
}

/// `MovieCollectionResource`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieCollectionResource {
    pub title: String,
    pub tmdb_id: i32,
}

/// Radarr's `CollectionResource` (D157): a collection, its settings and
/// its movies.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionResource {
    pub id: i32,
    pub title: String,
    pub sort_title: String,
    pub tmdb_id: i32,
    pub images: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overview: Option<String>,
    pub monitored: bool,
    pub root_folder_path: String,
    pub quality_profile_id: i32,
    pub search_on_add: bool,
    pub minimum_availability: String,
    pub movies: Vec<CollectionMovieResource>,
    /// Movies neither in the library nor excluded.
    pub missing_movies: i32,
    pub tags: Vec<i32>,
}

/// Radarr's `CollectionMovieResource`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionMovieResource {
    pub tmdb_id: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imdb_id: Option<String>,
    pub title: String,
    pub clean_title: String,
    pub sort_title: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overview: Option<String>,
    pub runtime: i32,
    pub images: Vec<Value>,
    pub year: i32,
    pub ratings: Value,
    pub genres: Vec<String>,
    /// The movie folder format's name for it.
    pub folder: String,
    pub is_existing: bool,
    pub is_excluded: bool,
}

/// `MovieStatisticsResource`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieStatisticsResource {
    pub movie_file_count: i32,
    /// Bytes.
    pub size_on_disk: i64,
    pub release_groups: Vec<String>,
}

/// What `POST` and `PUT /api/v3/movie` read; other fields are ignored, as
/// upstream's mapping ignores the read-only ones.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovieRequest {
    #[serde(default)]
    pub id: Option<i32>,
    #[serde(default)]
    pub tmdb_id: Option<i32>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub root_folder_path: Option<String>,
    #[serde(default)]
    pub quality_profile_id: Option<i32>,
    #[serde(default)]
    pub monitored: Option<bool>,
    #[serde(default)]
    pub minimum_availability: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<i32>>,
    #[serde(default)]
    pub add_options: Option<AddMovieOptions>,
}

/// `AddMovieOptions`; `monitor` and `addMethod` default as upstream's
/// (`movieOnly`, `manual`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddMovieOptions {
    #[serde(default)]
    pub ignore_episodes_with_files: bool,
    #[serde(default)]
    pub ignore_episodes_without_files: bool,
    /// `movieOnly`, `movieAndCollection` or `none`.
    #[serde(default = "movie_only")]
    pub monitor: String,
    #[serde(default)]
    pub search_for_movie: bool,
    /// `manual`, `list` or `collection`.
    #[serde(default = "manual")]
    pub add_method: String,
}

fn movie_only() -> String {
    "movieOnly".to_owned()
}

fn manual() -> String {
    "manual".to_owned()
}

/// The API v3 statuses a movie's minimum availability may take.
#[must_use]
pub fn parse_minimum_availability(text: &str) -> Option<&'static str> {
    ["tba", "announced", "inCinemas", "released"]
        .into_iter()
        .find(|status| status.eq_ignore_ascii_case(text))
}

//! What a notification says about a series and its episodes (D37), read
//! inside the transaction that queues it.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::Value;
use sqlx::PgConnection;

/// A series as a notification shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesForNotice {
    pub id: i32,
    pub title: String,
    pub title_slug: String,
    pub path: String,
    pub year: Option<i32>,
    pub series_type: String,
    pub genres: Vec<String>,
    /// `[{coverType, remoteUrl}]`.
    pub images: Value,
    /// `{value, votes}`.
    pub ratings: Value,
    pub original_language: Option<String>,
    pub original_country: Option<String>,
    pub tvdb_id: Option<String>,
    pub tmdb_id: Option<String>,
    pub imdb_id: Option<String>,
    pub tvmaze_id: Option<String>,
    pub tags: Vec<String>,
}

pub async fn series_for_notice(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<Option<SeriesForNotice>, sqlx::Error> {
    sqlx::query_as!(
        SeriesForNotice,
        r#"
        SELECT s.id, s.title, s.title_slug, s.path, s.year, s.series_type,
               s.genres AS "genres!", s.images, s.ratings, s.original_language, s.original_country,
               (SELECT x.external_id FROM series_external_ids x
                WHERE x.series_id = s.id AND x.provider = 'tvdb' LIMIT 1) AS tvdb_id,
               (SELECT x.external_id FROM series_external_ids x
                WHERE x.series_id = s.id AND x.provider = 'tmdb' LIMIT 1) AS tmdb_id,
               (SELECT x.external_id FROM series_external_ids x
                WHERE x.series_id = s.id AND x.provider = 'imdb' LIMIT 1) AS imdb_id,
               (SELECT x.external_id FROM series_external_ids x
                WHERE x.series_id = s.id AND x.provider = 'tvmaze' LIMIT 1) AS tvmaze_id,
               coalesce((SELECT array_agg(t.label ORDER BY t.label)
                         FROM series_tags st JOIN tags t ON t.id = st.tag_id
                         WHERE st.series_id = s.id), '{}') AS "tags!"
        FROM series s WHERE s.id = $1
        "#,
        series_id
    )
    .fetch_optional(connection)
    .await
}

/// A movie as a notification shows it (D166).
#[derive(Debug, Clone, PartialEq)]
pub struct MovieForNotice {
    pub id: i32,
    pub title: String,
    pub title_slug: String,
    pub path: String,
    pub year: i32,
    pub tmdb_id: i32,
    pub imdb_id: Option<String>,
    pub overview: Option<String>,
    pub genres: Vec<String>,
    /// `[{coverType, remoteUrl}]`.
    pub images: Value,
    /// Radarr's `{tmdb: {value, votes}, ...}`.
    pub ratings: Value,
    pub original_language: Option<String>,
    pub in_cinemas: Option<DateTime<Utc>>,
    pub physical_release: Option<DateTime<Utc>>,
    pub youtube_trailer_id: Option<String>,
    pub website: Option<String>,
    pub tags: Vec<String>,
}

pub async fn movie_for_notice(
    connection: &mut PgConnection,
    movie_id: i32,
) -> Result<Option<MovieForNotice>, sqlx::Error> {
    sqlx::query_as!(
        MovieForNotice,
        r#"
        SELECT m.id, m.title, m.title_slug, m.path, m.year, m.tmdb_id, m.imdb_id, m.overview,
               m.genres AS "genres!", m.images, m.ratings, m.original_language,
               m.in_cinemas, m.physical_release, m.youtube_trailer_id, m.website,
               coalesce((SELECT array_agg(t.label ORDER BY t.label)
                         FROM movie_tags mt JOIN tags t ON t.id = mt.tag_id
                         WHERE mt.movie_id = m.id), '{}') AS "tags!"
        FROM movies m WHERE m.id = $1
        "#,
        movie_id
    )
    .fetch_optional(connection)
    .await
}

/// An episode as a notification shows it, numbered by the display ordering.
#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeForNotice {
    pub id: i32,
    pub series_id: i32,
    pub season_number: i32,
    pub episode_number: i32,
    pub title: Option<String>,
    pub overview: Option<String>,
    pub air_date: Option<NaiveDate>,
    pub air_date_utc: Option<DateTime<Utc>>,
    pub tvdb_id: Option<String>,
    pub finale_type: Option<String>,
}

/// `ids`' episodes in season and episode order; unnumbered ones last.
pub async fn episodes_for_notice(
    connection: &mut PgConnection,
    ids: &[i32],
) -> Result<Vec<EpisodeForNotice>, sqlx::Error> {
    sqlx::query_as!(
        EpisodeForNotice,
        r#"
        SELECT e.id, e.series_id,
               coalesce(e.display_season_number, 0) AS "season_number!",
               coalesce(e.display_episode_number, 0) AS "episode_number!",
               e.title, e.overview, e.air_date, e.air_date_utc, e.finale_type,
               (SELECT x.external_id FROM episode_external_ids x
                WHERE x.episode_id = e.id AND x.provider = 'tvdb') AS tvdb_id
        FROM episodes e
        WHERE e.id = ANY($1)
        ORDER BY e.display_season_number NULLS LAST, e.display_episode_number NULLS LAST, e.id
        "#,
        ids
    )
    .fetch_all(connection)
    .await
}

/// An artist as a notification shows it (D177).
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistForNotice {
    pub id: i32,
    pub name: String,
    pub disambiguation: String,
    pub path: String,
    pub foreign_artist_id: String,
    pub artist_type: Option<String>,
    pub genres: Vec<String>,
    /// `[{coverType, remoteUrl}]`.
    pub images: Value,
    pub tags: Vec<String>,
}

pub async fn artist_for_notice(
    connection: &mut PgConnection,
    artist_id: i32,
) -> Result<Option<ArtistForNotice>, sqlx::Error> {
    sqlx::query_as!(
        ArtistForNotice,
        r#"
        SELECT a.id, m.name, m.disambiguation, a.path, m.foreign_artist_id, m.artist_type,
               m.genres AS "genres!", m.images,
               coalesce((SELECT array_agg(t.label ORDER BY t.label)
                         FROM artist_tags at JOIN tags t ON t.id = at.tag_id
                         WHERE at.artist_id = a.id), '{}') AS "tags!"
        FROM artists a JOIN artist_metadata m ON m.id = a.artist_metadata_id
        WHERE a.id = $1
        "#,
        artist_id
    )
    .fetch_optional(connection)
    .await
}

/// An album as a notification shows it (D177).
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumForNotice {
    pub id: i32,
    pub foreign_album_id: String,
    pub title: String,
    pub disambiguation: String,
    pub album_type: String,
    pub secondary_types: Vec<String>,
    pub release_date: Option<NaiveDate>,
    /// `[{coverType, remoteUrl}]`.
    pub images: Value,
}

/// `ids`' albums, in `ids`' order.
pub async fn albums_for_notice(
    connection: &mut PgConnection,
    ids: &[i32],
) -> Result<Vec<AlbumForNotice>, sqlx::Error> {
    sqlx::query_as!(
        AlbumForNotice,
        r#"
        SELECT id, foreign_album_id, title, disambiguation, album_type,
               secondary_types AS "secondary_types!", release_date, images
        FROM albums WHERE id = ANY($1)
        ORDER BY array_position($1, id)
        "#,
        ids
    )
    .fetch_all(connection)
    .await
}

/// A track of a music import, as Lidarr's `WebhookTrack` shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackForNotice {
    pub id: i32,
    pub title: String,
    pub track_number: String,
}

/// The tracks `track_file_ids` hold, file by file in `track_file_ids`'
/// order, each file's by medium and number.
pub async fn tracks_for_notice(
    connection: &mut PgConnection,
    track_file_ids: &[i32],
) -> Result<Vec<TrackForNotice>, sqlx::Error> {
    sqlx::query_as!(
        TrackForNotice,
        r#"
        SELECT id, title, track_number FROM tracks
        WHERE track_file_id = ANY($1)
        ORDER BY array_position($1, track_file_id), medium_number, absolute_track_number, id
        "#,
        track_file_ids
    )
    .fetch_all(connection)
    .await
}

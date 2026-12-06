//! [`Series`] rows and their external ids.

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool};

/// API v5 `SeriesStatusType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum SeriesStatus {
    Continuing,
    Ended,
    Upcoming,
    /// Gone from the metadata provider; kept with its files (Sonarr keeps it too).
    Deleted,
}

/// API v5 `SeriesTypes`: how releases of the series are numbered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum SeriesType {
    Standard,
    Daily,
    Anime,
}

/// Where a series' episodes and orderings come from (D13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum MetadataProvider {
    Tmdb,
    Tvdb,
}

/// A site that has its own id for a series. TMDB, TVDB, IMDb, TVmaze and TVRage
/// have one id per series; MAL and AniList may list several.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum ExternalProvider {
    Tmdb,
    Tvdb,
    Imdb,
    TvMaze,
    TvRage,
    Mal,
    AniList,
}

impl ExternalProvider {
    /// The spelling stored in the database.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            ExternalProvider::Tmdb => "tmdb",
            ExternalProvider::Tvdb => "tvdb",
            ExternalProvider::Imdb => "imdb",
            ExternalProvider::TvMaze => "tvmaze",
            ExternalProvider::TvRage => "tvrage",
            ExternalProvider::Mal => "mal",
            ExternalProvider::AniList => "anilist",
        }
    }
}

/// The columns a new series needs; the rest start at their defaults and are
/// filled by the metadata refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSeries {
    pub title: String,
    pub sort_title: String,
    /// Sonarr's `CleanTitle`, used to match release names.
    pub clean_title: String,
    pub title_slug: String,
    /// Absolute folder of the series on disk.
    pub path: String,
    pub root_folder_id: Option<i32>,
    pub metadata_provider: MetadataProvider,
    pub series_type: SeriesType,
    pub quality_profile_id: i32,
    pub monitored: bool,
    pub season_folder: bool,
}

/// A row of `series` (the fields used so far; the rest arrive with the API routes).
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub id: i32,
    pub title: String,
    pub sort_title: String,
    pub clean_title: String,
    pub title_slug: String,
    pub status: SeriesStatus,
    pub path: String,
    pub root_folder_id: Option<i32>,
    pub metadata_provider: MetadataProvider,
    pub series_type: SeriesType,
    pub quality_profile_id: i32,
    pub monitored: bool,
    pub season_folder: bool,
    pub use_scene_numbering: bool,
    pub added: DateTime<Utc>,
    pub last_refreshed: Option<DateTime<Utc>>,
}

/// Adds a series; returns its id.
pub async fn insert_series(
    connection: &mut PgConnection,
    new: &NewSeries,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO series (title, sort_title, clean_title, title_slug, path, root_folder_id,
                            metadata_provider, series_type, quality_profile_id, monitored, season_folder)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        RETURNING id
        "#,
        new.title,
        new.sort_title,
        new.clean_title,
        new.title_slug,
        new.path,
        new.root_folder_id,
        new.metadata_provider as MetadataProvider,
        new.series_type as SeriesType,
        new.quality_profile_id,
        new.monitored,
        new.season_folder,
    )
    .fetch_one(connection)
    .await
}

pub async fn get_series(pool: &PgPool, id: i32) -> Result<Option<Series>, sqlx::Error> {
    sqlx::query_as!(
        Series,
        r#"
        SELECT id, title, sort_title, clean_title, title_slug, status AS "status: SeriesStatus",
               path, root_folder_id, metadata_provider AS "metadata_provider: MetadataProvider",
               series_type AS "series_type: SeriesType", quality_profile_id, monitored,
               season_folder, use_scene_numbering, added, last_refreshed
        FROM series WHERE id = $1
        "#,
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Records a provider's id for a series. For single-id providers this replaces
/// the previous id; the schema refuses an id that another series already has.
pub async fn set_series_external_id(
    connection: &mut PgConnection,
    series_id: i32,
    provider: ExternalProvider,
    external_id: &str,
) -> Result<(), sqlx::Error> {
    let single = !matches!(provider, ExternalProvider::Mal | ExternalProvider::AniList);
    if single {
        sqlx::query!(
            "DELETE FROM series_external_ids WHERE series_id = $1 AND provider = $2",
            series_id,
            provider.as_str(),
        )
        .execute(&mut *connection)
        .await?;
    }
    sqlx::query!(
        r#"
        INSERT INTO series_external_ids (series_id, provider, external_id) VALUES ($1, $2, $3)
        ON CONFLICT (series_id, provider, external_id) DO NOTHING
        "#,
        series_id,
        provider.as_str(),
        external_id,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The series that has this provider id, if any.
pub async fn series_by_external_id(
    pool: &PgPool,
    provider: ExternalProvider,
    external_id: &str,
) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT series_id FROM series_external_ids WHERE provider = $1 AND external_id = $2",
        provider.as_str(),
        external_id,
    )
    .fetch_optional(pool)
    .await
}

/// What a metadata refresh writes onto a series. Everything here is the
/// provider's; the user's settings are never touched by a refresh.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeriesMetadata {
    pub title: String,
    pub sort_title: String,
    pub clean_title: String,
    pub original_title: Option<String>,
    pub status: Option<SeriesStatus>,
    pub overview: Option<String>,
    pub network: Option<String>,
    pub year: Option<i32>,
    /// Minutes.
    pub runtime: Option<i32>,
    pub first_aired: Option<chrono::NaiveDate>,
    pub last_aired: Option<chrono::NaiveDate>,
    pub genres: Vec<String>,
    pub original_country: Option<String>,
    pub original_language: Option<String>,
    /// API v5 `MediaCover` objects.
    pub images: serde_json::Value,
    /// API v5 `Ratings` (`votes`, `value`).
    pub ratings: Option<serde_json::Value>,
}

/// Writes refreshed metadata and stamps `last_refreshed`; `false` if the series
/// is gone.
pub async fn update_series_metadata(
    connection: &mut PgConnection,
    series_id: i32,
    metadata: &SeriesMetadata,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        r#"
        UPDATE series SET
            title = $2, sort_title = $3, clean_title = $4, original_title = $5,
            status = coalesce($6, status), overview = $7, network = $8, year = $9, runtime = $10,
            first_aired = $11, last_aired = $12, genres = $13, original_country = $14,
            original_language = $15, images = $16, ratings = $17, last_refreshed = now()
        WHERE id = $1
        "#,
        series_id,
        metadata.title,
        metadata.sort_title,
        metadata.clean_title,
        metadata.original_title,
        metadata.status as Option<SeriesStatus>,
        metadata.overview,
        metadata.network,
        metadata.year,
        metadata.runtime,
        metadata.first_aired,
        metadata.last_aired,
        &metadata.genres,
        metadata.original_country,
        metadata.original_language,
        metadata.images,
        metadata.ratings,
    )
    .execute(connection)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The series' id at `provider`, if recorded.
pub async fn series_external_id(
    pool: &PgPool,
    series_id: i32,
    provider: ExternalProvider,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT external_id FROM series_external_ids WHERE series_id = $1 AND provider = $2",
        series_id,
        provider.as_str(),
    )
    .fetch_optional(pool)
    .await
}

/// Ids of the series whose metadata comes from `provider`, in id order.
pub async fn series_ids_by_provider(
    pool: &PgPool,
    provider: MetadataProvider,
) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM series WHERE metadata_provider = $1 ORDER BY id",
        provider as MetadataProvider,
    )
    .fetch_all(pool)
    .await
}

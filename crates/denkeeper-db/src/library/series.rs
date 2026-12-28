//! [`Series`] rows and their external ids.

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgExecutor, PgPool};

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
        INSERT INTO series (title, sort_title, clean_title, title_slug, path,
                            metadata_provider, series_type, quality_profile_id, monitored, season_folder)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
        RETURNING id
        "#,
        new.title,
        new.sort_title,
        new.clean_title,
        new.title_slug,
        new.path,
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
               path, metadata_provider AS "metadata_provider: MetadataProvider",
               series_type AS "series_type: SeriesType", quality_profile_id, monitored,
               season_folder, use_scene_numbering, added, last_refreshed
        FROM series WHERE id = $1
        "#,
        id,
    )
    .fetch_optional(pool)
    .await
}

/// The settings a client chooses when adding a series that [`NewSeries`]
/// doesn't carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesChoices {
    /// `all` or `none`.
    pub monitor_new_items: String,
    pub use_scene_numbering: bool,
    pub tags: Vec<i32>,
}

/// Writes [`SeriesChoices`]; replaces the series' tags.
pub async fn set_series_choices(
    connection: &mut PgConnection,
    series_id: i32,
    choices: &SeriesChoices,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE series SET monitor_new_items = $2, use_scene_numbering = $3 WHERE id = $1",
        series_id,
        choices.monitor_new_items,
        choices.use_scene_numbering,
    )
    .execute(&mut *connection)
    .await?;
    set_series_tags(connection, series_id, &choices.tags).await
}

/// Sets when a series was added: an import keeps the other library's
/// date (D35).
pub async fn set_series_added(
    executor: impl sqlx::PgExecutor<'_>,
    series_id: i32,
    added: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE series SET added = $2 WHERE id = $1",
        series_id,
        added
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// Of `ids`, the ones that aren't tags.
pub async fn missing_tags(pool: &PgPool, ids: &[i32]) -> Result<Vec<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT id AS "id!" FROM unnest($1::int4[]) AS wanted (id)
           WHERE NOT EXISTS (SELECT 1 FROM tags t WHERE t.id = wanted.id) ORDER BY id"#,
        ids,
    )
    .fetch_all(pool)
    .await
}

/// Deletes a series and everything under it (episodes, orderings, files'
/// records, ids, tags) in one statement; `false` if there was none. Files on
/// disk are untouched. A caller can run it in a transaction with something
/// else (the notification it queues).
pub async fn delete_series(
    executor: impl PgExecutor<'_>,
    series_id: i32,
) -> Result<bool, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM series WHERE id = $1", series_id)
        .execute(executor)
        .await?;
    Ok(deleted.rows_affected() > 0)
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

/// Every provider id of this kind in the library (the import's check for
/// series Denkeeper already has).
pub async fn external_ids(
    pool: &PgPool,
    provider: ExternalProvider,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT external_id FROM series_external_ids WHERE provider = $1 ORDER BY external_id",
        provider.as_str(),
    )
    .fetch_all(pool)
    .await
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
    /// Upstream's `Actor`s, in billing order (D73).
    pub actors: Vec<serde_json::Value>,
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
            original_language = $15, images = $16, ratings = $17, actors = $18,
            last_refreshed = now()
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
        serde_json::Value::Array(metadata.actors.clone()),
    )
    .execute(connection)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Sets the series' status alone; `false` if there is no such series. A
/// refresh marks a series its provider no longer has `deleted` this way
/// (upstream's `RefreshSeriesService`); the next good refresh sets TMDB's
/// status again.
pub async fn set_series_status(
    executor: impl PgExecutor<'_>,
    series_id: i32,
    status: SeriesStatus,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE series SET status = $2 WHERE id = $1",
        series_id,
        status as SeriesStatus,
    )
    .execute(executor)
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

/// The series' path and the move in progress (`pending_path`), read under
/// a lock on the row, so a second move waits for the first's decision.
pub async fn series_path_for_move(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT path, pending_path FROM series WHERE id = $1 FOR UPDATE",
        series_id
    )
    .fetch_optional(&mut *connection)
    .await?;
    Ok(row.map(|row| (row.path, row.pending_path)))
}

/// Records where the series is being moved (upstream's `PendingPath`).
pub async fn set_series_pending_path(
    connection: &mut PgConnection,
    series_id: i32,
    pending_path: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE series SET pending_path = $2 WHERE id = $1",
        series_id,
        pending_path
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

/// Ends a move: the series' path becomes `path` (the new folder, or the old
/// one when the move failed) and nothing is pending (upstream's
/// `UpdatePath`). `false` when the series is gone.
pub async fn finish_series_move(
    pool: &PgPool,
    series_id: i32,
    path: &str,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE series SET path = $2, pending_path = NULL WHERE id = $1",
        series_id,
        path
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// A series' names, for the UI's pickers and lists that need nothing
/// else (the whole API resource is far heavier).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesName {
    pub id: i32,
    pub title: String,
    pub sort_title: String,
    pub title_slug: String,
}

/// Every series' names, by sort title.
pub async fn series_names(pool: &PgPool) -> Result<Vec<SeriesName>, sqlx::Error> {
    sqlx::query_as!(
        SeriesName,
        "SELECT id, title, sort_title, title_slug FROM series ORDER BY sort_title, id"
    )
    .fetch_all(pool)
    .await
}

/// The quality profile of each of `ids` that exists: `(series, profile)`.
pub async fn series_quality_profiles(
    pool: &PgPool,
    ids: &[i32],
) -> Result<Vec<(i32, i32)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT id, quality_profile_id FROM series WHERE id = ANY($1)",
        ids
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.id, row.quality_profile_id))
        .collect())
}

/// The series whose `title_slug` is `slug` (unique), for the UI's series
/// pages, which are addressed by slug.
pub async fn series_id_by_slug(pool: &PgPool, slug: &str) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!("SELECT id FROM series WHERE title_slug = $1", slug)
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

/// What upstream's `ShouldRefreshSeries` reads of a series (D156).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesRefreshFacts {
    pub id: i32,
    pub ended: bool,
    pub last_refreshed: Option<DateTime<Utc>>,
    /// The latest episode air time.
    pub last_air_utc: Option<DateTime<Utc>>,
    /// A regular-season episode has aired with no title yet (upstream's
    /// `TBA` title; TMDB leaves it empty).
    pub aired_without_title: bool,
}

/// The refresh facts of the series whose metadata comes from `provider`,
/// by sort title as upstream's scheduled refresh goes through them.
pub async fn series_refresh_facts(
    pool: &PgPool,
    provider: MetadataProvider,
) -> Result<Vec<SeriesRefreshFacts>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT s.id, s.status = 'ended' AS "ended!", s.last_refreshed,
               (SELECT max(e.air_date_utc) FROM episodes e WHERE e.series_id = s.id)
                   AS last_air_utc,
               EXISTS (SELECT 1 FROM episodes e
                       WHERE e.series_id = s.id AND e.display_season_number > 0
                         AND e.air_date_utc < now()
                         AND (e.title IS NULL OR e.title IN ('', 'TBA')))
                   AS "aired_without_title!"
        FROM series s
        WHERE s.metadata_provider = $1
        ORDER BY s.sort_title, s.id
        "#,
        provider as MetadataProvider,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| SeriesRefreshFacts {
            id: row.id,
            ended: row.ended,
            last_refreshed: row.last_refreshed,
            last_air_utc: row.last_air_utc,
            aired_without_title: row.aired_without_title,
        })
        .collect())
}

/// The fields `PUT /api/v5/series/{id}` may change (upstream's `ApplyChanges`
/// minus seasons, season type and tags, which have their own functions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesEdit {
    pub path: String,
    pub quality_profile_id: i32,
    pub season_folder: bool,
    pub monitored: bool,
    /// `all` or `none`.
    pub monitor_new_items: String,
    pub series_type: SeriesType,
}

/// `false` if there is no such series.
pub async fn update_series(
    connection: &mut PgConnection,
    series_id: i32,
    edit: &SeriesEdit,
) -> Result<bool, sqlx::Error> {
    let updated = sqlx::query!(
        r#"
        UPDATE series SET path = $2, quality_profile_id = $3, season_folder = $4, monitored = $5,
                          monitor_new_items = $6, series_type = $7
        WHERE id = $1
        "#,
        series_id,
        edit.path,
        edit.quality_profile_id,
        edit.season_folder,
        edit.monitored,
        edit.monitor_new_items,
        edit.series_type as SeriesType,
    )
    .execute(connection)
    .await?;
    Ok(updated.rows_affected() > 0)
}

/// Replaces the series' tags.
pub async fn set_series_tags(
    connection: &mut PgConnection,
    series_id: i32,
    tags: &[i32],
) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM series_tags WHERE series_id = $1", series_id)
        .execute(&mut *connection)
        .await?;
    sqlx::query!(
        "INSERT INTO series_tags (series_id, tag_id) SELECT $1, unnest($2::int4[]) ON CONFLICT DO NOTHING",
        series_id,
        tags,
    )
    .execute(connection)
    .await?;
    Ok(())
}

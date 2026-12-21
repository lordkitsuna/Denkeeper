//! What the movie list sync keeps (D161): each list's movies from its last
//! good fetch (Radarr's `ImportListMovieService`) and its status and
//! back-off (Radarr's `ImportListStatusService`), as the shows' lists
//! keep theirs (D47).

use chrono::{DateTime, Utc};
use sqlx::{Connection, PgPool};

use crate::import_lists::ListStatus;
use crate::indexers::Failure;

/// A list's movie as stored: what the list gave, and its TMDB match (0
/// when there is none).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovieListItemRow {
    pub import_list_id: i32,
    pub title: String,
    /// 0 when the list gave none.
    pub year: i32,
    pub imdb_id: Option<String>,
    pub tmdb_id: i32,
    /// When TMDB last knew no movie for it.
    pub tmdb_lookup_failed_at: Option<DateTime<Utc>>,
}

/// Every stored movie, or those of `lists` when given, in the lists'
/// order.
pub async fn movie_list_items(
    pool: &PgPool,
    lists: Option<&[i32]>,
) -> Result<Vec<MovieListItemRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieListItemRow,
        r#"
        SELECT import_list_id, title, year, imdb_id, tmdb_id, tmdb_lookup_failed_at
        FROM movie_import_list_items
        WHERE $1::int4[] IS NULL OR import_list_id = ANY($1)
        ORDER BY id
        "#,
        lists as Option<&[i32]>,
    )
    .fetch_all(pool)
    .await
}

/// Radarr's `SyncMoviesForList`: the list's movies become `items`.
pub async fn replace_movie_list_items(
    pool: &PgPool,
    list_id: i32,
    items: &[MovieListItemRow],
) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    sqlx::query!(
        "DELETE FROM movie_import_list_items WHERE import_list_id = $1",
        list_id
    )
    .execute(&mut *transaction)
    .await?;
    let titles: Vec<String> = items.iter().map(|item| item.title.clone()).collect();
    let years: Vec<i32> = items.iter().map(|item| item.year).collect();
    let imdb: Vec<Option<String>> = items.iter().map(|item| item.imdb_id.clone()).collect();
    let tmdb: Vec<i32> = items.iter().map(|item| item.tmdb_id.max(0)).collect();
    let failed: Vec<Option<DateTime<Utc>>> = items
        .iter()
        .map(|item| item.tmdb_lookup_failed_at)
        .collect();
    sqlx::query!(
        r#"
        INSERT INTO movie_import_list_items (import_list_id, title, year, imdb_id, tmdb_id,
                                             tmdb_lookup_failed_at)
        SELECT $1, * FROM unnest($2::text[], $3::int4[], $4::text[], $5::int4[],
                                 $6::timestamptz[])
        "#,
        list_id,
        &titles,
        &years,
        &imdb as &[Option<String>],
        &tmdb,
        &failed as &[Option<DateTime<Utc>>],
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}

/// Every movie list's status (`has_removed_item_since_last_clean` is
/// always false: Radarr's clean library has no such rule).
pub async fn movie_list_statuses(pool: &PgPool) -> Result<Vec<ListStatus>, sqlx::Error> {
    sqlx::query_as!(
        ListStatus,
        r#"
        SELECT import_list_id, initial_failure, most_recent_failure, escalation_level,
               disabled_till, last_info_sync, false AS "has_removed_item_since_last_clean!"
        FROM movie_import_list_status ORDER BY import_list_id
        "#
    )
    .fetch_all(pool)
    .await
}

/// Applies `change` under a lock on the list's row; nothing for a list
/// that no longer exists.
async fn change_status(
    pool: &PgPool,
    list_id: i32,
    change: impl FnOnce(&ListStatus) -> ListStatus,
) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM movie_import_lists WHERE id = $1 FOR UPDATE) AS "exists!""#,
        list_id
    )
    .fetch_one(&mut *transaction)
    .await?;
    if !exists {
        return Ok(());
    }
    let current = sqlx::query_as!(
        ListStatus,
        r#"
        SELECT import_list_id, initial_failure, most_recent_failure, escalation_level,
               disabled_till, last_info_sync, false AS "has_removed_item_since_last_clean!"
        FROM movie_import_list_status WHERE import_list_id = $1
        "#,
        list_id
    )
    .fetch_optional(&mut *transaction)
    .await?
    .unwrap_or(ListStatus {
        import_list_id: list_id,
        ..ListStatus::default()
    });
    let next = change(&current);
    sqlx::query!(
        r#"
        INSERT INTO movie_import_list_status (import_list_id, initial_failure,
                                              most_recent_failure, escalation_level,
                                              disabled_till, last_info_sync)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (import_list_id) DO UPDATE
        SET initial_failure = EXCLUDED.initial_failure,
            most_recent_failure = EXCLUDED.most_recent_failure,
            escalation_level = EXCLUDED.escalation_level,
            disabled_till = EXCLUDED.disabled_till,
            last_info_sync = EXCLUDED.last_info_sync
        "#,
        list_id,
        next.initial_failure,
        next.most_recent_failure,
        next.escalation_level,
        next.disabled_till,
        next.last_info_sync,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}

/// A failed fetch: the list backs off.
pub async fn record_movie_list_failure(
    pool: &PgPool,
    list_id: i32,
    failure: Failure,
) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    change_status(pool, list_id, |status| {
        status.with_back_off(&status.back_off().after_failure(now, failure))
    })
    .await
}

/// A good fetch: Radarr's `RecordSuccess` and `UpdateListSyncStatus`.
pub async fn record_movie_list_synced(pool: &PgPool, list_id: i32) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    change_status(pool, list_id, |status| {
        let mut next = status.with_back_off(&status.back_off().after_success());
        next.last_info_sync = Some(now);
        next
    })
    .await
}

/// TMDB's details for a listed movie, as the sync fetched them (D162).
#[derive(Debug, Clone, PartialEq)]
pub struct ListedMovieMetadata {
    pub metadata: crate::movies::MovieMetadata,
    pub fetched_at: DateTime<Utc>,
}

struct MetadataRow {
    tmdb_id: i32,
    imdb_id: Option<String>,
    title: String,
    original_title: Option<String>,
    sort_title: String,
    status: String,
    overview: Option<String>,
    year: i32,
    secondary_year: Option<i32>,
    in_cinemas: Option<DateTime<Utc>>,
    physical_release: Option<DateTime<Utc>>,
    digital_release: Option<DateTime<Utc>>,
    runtime: i32,
    certification: Option<String>,
    studio: Option<String>,
    website: Option<String>,
    youtube_trailer_id: Option<String>,
    genres: Vec<String>,
    original_language: Option<String>,
    images: serde_json::Value,
    ratings: serde_json::Value,
    popularity: f32,
    collection_tmdb_id: Option<i32>,
    collection_title: Option<String>,
    fetched_at: DateTime<Utc>,
}

impl From<MetadataRow> for ListedMovieMetadata {
    fn from(row: MetadataRow) -> Self {
        Self {
            metadata: crate::movies::MovieMetadata {
                tmdb_id: row.tmdb_id,
                imdb_id: row.imdb_id,
                title: row.title,
                original_title: row.original_title,
                sort_title: row.sort_title,
                status: row.status,
                overview: row.overview,
                year: row.year,
                secondary_year: row.secondary_year,
                in_cinemas: row.in_cinemas,
                physical_release: row.physical_release,
                digital_release: row.digital_release,
                runtime: row.runtime,
                certification: row.certification,
                studio: row.studio,
                website: row.website,
                youtube_trailer_id: row.youtube_trailer_id,
                genres: row.genres,
                original_language: row.original_language,
                images: row.images,
                ratings: row.ratings,
                popularity: row.popularity,
                collection_tmdb_id: row.collection_tmdb_id,
                collection_title: row.collection_title,
                ..crate::movies::MovieMetadata::default()
            },
            fetched_at: row.fetched_at,
        }
    }
}

/// The stored details of `tmdb_ids`, in no order.
pub async fn movie_list_metadata(
    pool: &PgPool,
    tmdb_ids: &[i32],
) -> Result<Vec<ListedMovieMetadata>, sqlx::Error> {
    let rows = sqlx::query_as!(
        MetadataRow,
        r#"
        SELECT tmdb_id, imdb_id, title, original_title, sort_title, status, overview, year,
               secondary_year, in_cinemas, physical_release, digital_release, runtime,
               certification, studio, website, youtube_trailer_id, genres, original_language,
               images, ratings, popularity, collection_tmdb_id, collection_title, fetched_at
        FROM movie_list_metadata WHERE tmdb_id = ANY($1)
        "#,
        tmdb_ids,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(ListedMovieMetadata::from).collect())
}

/// Stores TMDB's details for a listed movie, replacing older ones.
pub async fn save_movie_list_metadata(
    pool: &PgPool,
    metadata: &crate::movies::MovieMetadata,
    fetched_at: DateTime<Utc>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        INSERT INTO movie_list_metadata (tmdb_id, imdb_id, title, original_title, sort_title,
                                         status, overview, year, secondary_year, in_cinemas,
                                         physical_release, digital_release, runtime,
                                         certification, studio, website, youtube_trailer_id,
                                         genres, original_language, images, ratings, popularity,
                                         collection_tmdb_id, collection_title, fetched_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17,
                $18, $19, $20, $21, $22, $23, $24, $25)
        ON CONFLICT (tmdb_id) DO UPDATE
        SET imdb_id = EXCLUDED.imdb_id, title = EXCLUDED.title,
            original_title = EXCLUDED.original_title, sort_title = EXCLUDED.sort_title,
            status = EXCLUDED.status, overview = EXCLUDED.overview, year = EXCLUDED.year,
            secondary_year = EXCLUDED.secondary_year, in_cinemas = EXCLUDED.in_cinemas,
            physical_release = EXCLUDED.physical_release,
            digital_release = EXCLUDED.digital_release, runtime = EXCLUDED.runtime,
            certification = EXCLUDED.certification, studio = EXCLUDED.studio,
            website = EXCLUDED.website, youtube_trailer_id = EXCLUDED.youtube_trailer_id,
            genres = EXCLUDED.genres, original_language = EXCLUDED.original_language,
            images = EXCLUDED.images, ratings = EXCLUDED.ratings,
            popularity = EXCLUDED.popularity, collection_tmdb_id = EXCLUDED.collection_tmdb_id,
            collection_title = EXCLUDED.collection_title, fetched_at = EXCLUDED.fetched_at
        "#,
        metadata.tmdb_id,
        metadata.imdb_id,
        metadata.title,
        metadata.original_title,
        metadata.sort_title,
        metadata.status,
        metadata.overview,
        metadata.year,
        metadata.secondary_year,
        metadata.in_cinemas,
        metadata.physical_release,
        metadata.digital_release,
        metadata.runtime,
        metadata.certification,
        metadata.studio,
        metadata.website,
        metadata.youtube_trailer_id,
        &metadata.genres,
        metadata.original_language,
        metadata.images,
        metadata.ratings,
        metadata.popularity,
        metadata.collection_tmdb_id,
        metadata.collection_title,
        fetched_at,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Drops the details of movies no list names any more.
pub async fn trim_movie_list_metadata(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        DELETE FROM movie_list_metadata m
        WHERE NOT EXISTS (SELECT 1 FROM movie_import_list_items i WHERE i.tmdb_id = m.tmdb_id)
        "#
    )
    .execute(pool)
    .await?;
    Ok(())
}

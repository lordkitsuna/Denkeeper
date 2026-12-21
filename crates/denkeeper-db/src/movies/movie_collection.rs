//! Radarr's movie collections (D157): the collections library movies
//! belong to, their settings and the movies TMDB lists in them.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

/// A stored collection, its tags in id order.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieCollectionRow {
    pub id: i32,
    pub tmdb_id: i32,
    pub title: String,
    pub clean_title: String,
    pub sort_title: String,
    pub overview: Option<String>,
    /// API v3 `MediaCover` objects.
    pub images: Value,
    pub monitored: bool,
    pub quality_profile_id: i32,
    pub root_folder_path: String,
    pub search_on_add: bool,
    pub minimum_availability: String,
    pub added: DateTime<Utc>,
    pub last_info_sync: Option<DateTime<Utc>>,
    pub tags: Vec<i32>,
}

/// What TMDB says of a collection.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CollectionInfo {
    pub tmdb_id: i32,
    pub title: String,
    pub clean_title: String,
    pub sort_title: String,
    pub overview: Option<String>,
    pub images: Value,
    pub parts: Vec<CollectionPartInfo>,
}

/// A movie TMDB lists in a collection.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CollectionPartInfo {
    pub tmdb_id: i32,
    pub title: String,
    pub clean_title: String,
    pub sort_title: String,
    /// API v3 `MovieStatusType`.
    pub status: String,
    pub overview: Option<String>,
    /// 0 when unknown.
    pub year: i32,
    pub images: Value,
    pub ratings: Value,
}

/// A collection's movie as the API shows it: TMDB's part, with what the
/// library knows of it when the movie is there (the collection list
/// carries no IMDb id, runtime or genres).
#[derive(Debug, Clone, PartialEq)]
pub struct CollectionPart {
    pub collection_id: i32,
    pub part: CollectionPartInfo,
    /// The library movie with this TMDB id.
    pub movie_id: Option<i32>,
    pub imdb_id: Option<String>,
    /// Minutes; 0 when unknown.
    pub runtime: i32,
    pub genres: Vec<String>,
    /// On the import list exclusions (D159).
    pub excluded: bool,
}

/// The settings a collection is created with or changed to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionSettings {
    pub monitored: bool,
    pub search_on_add: bool,
    pub quality_profile_id: i32,
    pub minimum_availability: String,
    pub root_folder_path: String,
    pub tags: Vec<i32>,
}

/// The id of the collection with TMDB id `tmdb_id`.
pub async fn movie_collection_id(pool: &PgPool, tmdb_id: i32) -> Result<Option<i32>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM movie_collections WHERE tmdb_id = $1",
        tmdb_id
    )
    .fetch_optional(pool)
    .await
}

/// Radarr's `AddMovieCollection`: stores `info` with `settings` and
/// TMDB's movies, unless the collection is already kept. The new id, or
/// `None` when it was there.
pub async fn add_movie_collection(
    pool: &PgPool,
    info: &CollectionInfo,
    settings: &CollectionSettings,
) -> Result<Option<i32>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO movie_collections
            (tmdb_id, title, clean_title, sort_title, overview, images, monitored,
             quality_profile_id, root_folder_path, search_on_add, minimum_availability,
             last_info_sync)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now())
        ON CONFLICT (tmdb_id) DO NOTHING
        RETURNING id
        "#,
        info.tmdb_id,
        info.title,
        info.clean_title,
        info.sort_title,
        info.overview,
        info.images,
        settings.monitored,
        settings.quality_profile_id,
        settings.root_folder_path,
        settings.search_on_add,
        settings.minimum_availability,
    )
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(id) = id else {
        return Ok(None);
    };
    set_tags(&mut transaction, id, &settings.tags).await?;
    replace_parts(&mut transaction, id, &info.parts).await?;
    transaction.commit().await?;
    Ok(Some(id))
}

/// Radarr's `RefreshCollectionInfo`: TMDB's title, overview and images,
/// its movies replacing those kept, and the sync time. `false` when the
/// collection is gone.
pub async fn update_movie_collection_info(
    pool: &PgPool,
    id: i32,
    info: &CollectionInfo,
) -> Result<bool, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE movie_collections
        SET title = $2, clean_title = $3, sort_title = $4, overview = $5, images = $6,
            last_info_sync = now()
        WHERE id = $1
        "#,
        id,
        info.title,
        info.clean_title,
        info.sort_title,
        info.overview,
        info.images,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected()
        > 0;
    if updated {
        replace_parts(&mut transaction, id, &info.parts).await?;
    }
    transaction.commit().await?;
    Ok(updated)
}

/// Radarr's `ApplyChanges` from a collection edit. `false` when the
/// collection is gone.
pub async fn update_movie_collection(
    connection: &mut PgConnection,
    id: i32,
    settings: &CollectionSettings,
) -> Result<bool, sqlx::Error> {
    let updated = sqlx::query!(
        r#"
        UPDATE movie_collections
        SET monitored = $2, search_on_add = $3, quality_profile_id = $4,
            minimum_availability = $5, root_folder_path = $6
        WHERE id = $1
        "#,
        id,
        settings.monitored,
        settings.search_on_add,
        settings.quality_profile_id,
        settings.minimum_availability,
        settings.root_folder_path,
    )
    .execute(&mut *connection)
    .await?
    .rows_affected()
        > 0;
    if updated {
        set_tags(connection, id, &settings.tags).await?;
    }
    Ok(updated)
}

/// Monitors or unmonitors the library movies in the collection with TMDB
/// id `tmdb_id` (the bulk edit's `monitorMovies`).
pub async fn set_collection_movies_monitored(
    connection: &mut PgConnection,
    tmdb_id: i32,
    monitored: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE movies SET monitored = $2 WHERE collection_tmdb_id = $1",
        tmdb_id,
        monitored
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Removes a collection TMDB no longer has.
pub async fn delete_movie_collection(pool: &PgPool, id: i32) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM movie_collections WHERE id = $1", id)
        .execute(pool)
        .await?;
    Ok(())
}

/// The collections named, or all; by sort title.
pub async fn movie_collections(
    pool: &PgPool,
    ids: Option<&[i32]>,
) -> Result<Vec<MovieCollectionRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieCollectionRow,
        r#"
        SELECT c.id, c.tmdb_id, c.title, c.clean_title, c.sort_title, c.overview, c.images,
               c.monitored, c.quality_profile_id, c.root_folder_path, c.search_on_add,
               c.minimum_availability, c.added, c.last_info_sync,
               array(SELECT t.tag_id FROM movie_collection_tags t
                     WHERE t.collection_id = c.id ORDER BY t.tag_id) AS "tags!"
        FROM movie_collections c
        WHERE $1::integer[] IS NULL OR c.id = ANY($1)
        ORDER BY c.sort_title, c.id
        "#,
        ids,
    )
    .fetch_all(pool)
    .await
}

/// The movies of the collections named, by year then sort title.
pub async fn movie_collection_parts(
    pool: &PgPool,
    collection_ids: &[i32],
) -> Result<Vec<CollectionPart>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT p.collection_id, p.tmdb_id, p.title, p.clean_title, p.sort_title,
               coalesce(m.status, p.status) AS "status!", p.overview, p.year, p.images,
               p.ratings, m.id AS "movie_id?", m.imdb_id AS "imdb_id?",
               m.runtime AS "runtime?", m.genres AS "genres?",
               EXISTS (SELECT 1 FROM movie_import_list_exclusions e
                       WHERE e.tmdb_id = p.tmdb_id) AS "excluded!"
        FROM movie_collection_parts p
        LEFT JOIN movies m ON m.tmdb_id = p.tmdb_id
        WHERE p.collection_id = ANY($1)
        ORDER BY p.collection_id, p.year = 0, p.year, p.sort_title
        "#,
        collection_ids,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| CollectionPart {
            collection_id: row.collection_id,
            part: CollectionPartInfo {
                tmdb_id: row.tmdb_id,
                title: row.title,
                clean_title: row.clean_title,
                sort_title: row.sort_title,
                status: row.status,
                overview: row.overview,
                year: row.year,
                images: row.images,
                ratings: row.ratings,
            },
            movie_id: row.movie_id,
            imdb_id: row.imdb_id,
            runtime: row.runtime.unwrap_or_default(),
            genres: row.genres.unwrap_or_default(),
            excluded: row.excluded,
        })
        .collect())
}

async fn set_tags(connection: &mut PgConnection, id: i32, tags: &[i32]) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM movie_collection_tags WHERE collection_id = $1 AND NOT (tag_id = ANY($2))",
        id,
        tags
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        r#"
        INSERT INTO movie_collection_tags (collection_id, tag_id)
        SELECT $1, unnest($2::integer[]) ON CONFLICT DO NOTHING
        "#,
        id,
        tags
    )
    .execute(connection)
    .await?;
    Ok(())
}

async fn replace_parts(
    connection: &mut PgConnection,
    id: i32,
    parts: &[CollectionPartInfo],
) -> Result<(), sqlx::Error> {
    let tmdb_ids: Vec<i32> = parts.iter().map(|part| part.tmdb_id).collect();
    sqlx::query!(
        "DELETE FROM movie_collection_parts WHERE collection_id = $1 AND NOT (tmdb_id = ANY($2))",
        id,
        &tmdb_ids
    )
    .execute(&mut *connection)
    .await?;
    for part in parts {
        sqlx::query!(
            r#"
            INSERT INTO movie_collection_parts
                (collection_id, tmdb_id, title, clean_title, sort_title, status, overview,
                 year, images, ratings)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            ON CONFLICT (collection_id, tmdb_id) DO UPDATE
            SET title = excluded.title, clean_title = excluded.clean_title,
                sort_title = excluded.sort_title, status = excluded.status,
                overview = excluded.overview, year = excluded.year,
                images = excluded.images, ratings = excluded.ratings
            "#,
            id,
            part.tmdb_id,
            part.title,
            part.clean_title,
            part.sort_title,
            part.status,
            part.overview,
            part.year,
            part.images,
            part.ratings,
        )
        .execute(&mut *connection)
        .await?;
    }
    Ok(())
}

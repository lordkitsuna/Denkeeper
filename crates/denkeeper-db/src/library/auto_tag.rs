//! Auto tagging rules (D122, upstream's `AutoTag`): the conditions as
//! jsonb, read and judged by the server's `auto_tagging` module.

use denkeeper_profiles::Library;
use serde_json::Value;
use sqlx::{Connection, PgPool};

fn column(library: Library) -> &'static str {
    match library {
        Library::Series => "series",
        Library::Movies => "movies",
        Library::Music => "music",
    }
}

/// A stored rule.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoTagRow {
    pub id: i32,
    /// `series` or `movies` (D173).
    pub library: String,
    pub name: String,
    pub remove_tags_automatically: bool,
    /// Tag ids, ascending.
    pub tags: Vec<i32>,
    /// `[{name, implementation, negate, required, fields}]`.
    pub specifications: Value,
}

/// A rule to save; `tags` must name existing tags.
#[derive(Debug, Clone, Copy)]
pub struct NewAutoTag<'a> {
    pub library: Library,
    pub name: &'a str,
    pub remove_tags_automatically: bool,
    pub tags: &'a [i32],
    pub specifications: &'a Value,
}

/// Why a rule can't be saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveAutoTagError {
    /// Upstream's "Must be unique." on the name.
    #[error("Must be unique.")]
    NameTaken,
    /// A tag id that doesn't exist.
    #[error("unknown tag")]
    UnknownTag,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

fn save_error(error: sqlx::Error) -> SaveAutoTagError {
    match error {
        sqlx::Error::Database(ref database) if database.is_unique_violation() => {
            SaveAutoTagError::NameTaken
        }
        sqlx::Error::Database(ref database) if database.is_foreign_key_violation() => {
            SaveAutoTagError::UnknownTag
        }
        other => SaveAutoTagError::Database(other),
    }
}

/// Every rule, by id.
pub async fn auto_tags(pool: &PgPool) -> Result<Vec<AutoTagRow>, sqlx::Error> {
    sqlx::query_as!(
        AutoTagRow,
        r#"
        SELECT a.id, a.library, a.name, a.remove_tags_automatically, a.specifications,
               array(SELECT tag_id FROM auto_tag_tags x WHERE x.auto_tag_id = a.id
                     ORDER BY 1) AS "tags!"
        FROM auto_tags a ORDER BY a.id
        "#
    )
    .fetch_all(pool)
    .await
}

/// A library's rules, by id.
pub async fn auto_tags_in(pool: &PgPool, library: Library) -> Result<Vec<AutoTagRow>, sqlx::Error> {
    let library = column(library);
    Ok(auto_tags(pool)
        .await?
        .into_iter()
        .filter(|row| row.library == library)
        .collect())
}

/// A library's rule.
pub async fn auto_tag(
    pool: &PgPool,
    library: Library,
    id: i32,
) -> Result<Option<AutoTagRow>, sqlx::Error> {
    Ok(auto_tags_in(pool, library)
        .await?
        .into_iter()
        .find(|row| row.id == id))
}

/// Adds a rule; its id.
pub async fn insert_auto_tag(pool: &PgPool, rule: NewAutoTag<'_>) -> Result<i32, SaveAutoTagError> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO auto_tags (library, name, remove_tags_automatically, specifications)
         VALUES ($4, $1, $2, $3) RETURNING id",
        rule.name,
        rule.remove_tags_automatically,
        rule.specifications,
        column(rule.library),
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(save_error)?;
    sqlx::query!(
        "INSERT INTO auto_tag_tags (auto_tag_id, tag_id) SELECT $1, unnest($2::int4[])
         ON CONFLICT DO NOTHING",
        id,
        rule.tags,
    )
    .execute(&mut *transaction)
    .await
    .map_err(save_error)?;
    transaction.commit().await?;
    Ok(id)
}

/// Replaces a rule; false when its library has none with `id`.
pub async fn update_auto_tag(
    pool: &PgPool,
    id: i32,
    rule: NewAutoTag<'_>,
) -> Result<bool, SaveAutoTagError> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let updated = sqlx::query!(
        "UPDATE auto_tags SET name = $2, remove_tags_automatically = $3, specifications = $4
         WHERE id = $1 AND library = $5",
        id,
        rule.name,
        rule.remove_tags_automatically,
        rule.specifications,
        column(rule.library),
    )
    .execute(&mut *transaction)
    .await
    .map_err(save_error)?
    .rows_affected()
        > 0;
    if !updated {
        return Ok(false);
    }
    sqlx::query!("DELETE FROM auto_tag_tags WHERE auto_tag_id = $1", id)
        .execute(&mut *transaction)
        .await?;
    sqlx::query!(
        "INSERT INTO auto_tag_tags (auto_tag_id, tag_id) SELECT $1, unnest($2::int4[])
         ON CONFLICT DO NOTHING",
        id,
        rule.tags,
    )
    .execute(&mut *transaction)
    .await
    .map_err(save_error)?;
    transaction.commit().await?;
    Ok(true)
}

/// True when it existed.
pub async fn delete_auto_tag(
    pool: &PgPool,
    library: Library,
    id: i32,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "DELETE FROM auto_tags WHERE id = $1 AND library = $2",
        id,
        column(library)
    )
    .execute(pool)
    .await?
    .rows_affected()
        > 0)
}

/// Upstream's `UpdateAutoTaggingTags` written in one statement: `remove`
/// taken off, then `add` put on (a tag in both ends up on). True when the
/// series' tags changed.
pub async fn change_series_tags(
    pool: &PgPool,
    series_id: i32,
    add: &[i32],
    remove: &[i32],
) -> Result<bool, sqlx::Error> {
    let changed = sqlx::query_scalar!(
        r#"
        WITH removed AS (
            DELETE FROM series_tags
            WHERE series_id = $1 AND tag_id = ANY($3) AND NOT tag_id = ANY($2)
            RETURNING 1
        ), added AS (
            INSERT INTO series_tags (series_id, tag_id)
            SELECT $1, tag FROM unnest($2::int4[]) AS tag
            WHERE EXISTS (SELECT 1 FROM series WHERE id = $1)
              AND EXISTS (SELECT 1 FROM tags WHERE id = tag)
            ON CONFLICT DO NOTHING
            RETURNING 1
        )
        SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM added) AS "changed!"
        "#,
        series_id,
        add,
        remove,
    )
    .fetch_one(pool)
    .await?;
    Ok(changed > 0)
}

/// [`change_series_tags`] for a movie (Radarr's `UpdateTags`, D173).
pub async fn change_movie_tags(
    pool: &PgPool,
    movie_id: i32,
    add: &[i32],
    remove: &[i32],
) -> Result<bool, sqlx::Error> {
    let changed = sqlx::query_scalar!(
        r#"
        WITH removed AS (
            DELETE FROM movie_tags
            WHERE movie_id = $1 AND tag_id = ANY($3) AND NOT tag_id = ANY($2)
            RETURNING 1
        ), added AS (
            INSERT INTO movie_tags (movie_id, tag_id)
            SELECT $1, tag FROM unnest($2::int4[]) AS tag
            WHERE EXISTS (SELECT 1 FROM movies WHERE id = $1)
              AND EXISTS (SELECT 1 FROM tags WHERE id = tag)
            ON CONFLICT DO NOTHING
            RETURNING 1
        )
        SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM added) AS "changed!"
        "#,
        movie_id,
        add,
        remove,
    )
    .fetch_one(pool)
    .await?;
    Ok(changed > 0)
}

//! Movie release profiles (Radarr's `ReleaseProfileService`; D105):
//! terms, one indexer (0 for any) and the tags a profile applies to.

use sqlx::{PgExecutor, PgPool};

use crate::profiles::SaveReleaseProfileError;

/// Radarr's `ReleaseProfile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieReleaseProfile {
    pub id: i32,
    pub name: Option<String>,
    pub enabled: bool,
    /// Terms as typed: `/regex/` or text.
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    /// 0 for any indexer.
    pub indexer_id: i32,
    /// Sorted; none means every movie.
    pub tags: Vec<i32>,
}

/// Every movie release profile, by id.
pub async fn movie_release_profiles(
    executor: impl PgExecutor<'_>,
) -> Result<Vec<MovieReleaseProfile>, sqlx::Error> {
    sqlx::query_as!(
        MovieReleaseProfile,
        r#"
        SELECT p.id, p.name, p.enabled, p.required, p.ignored, p.indexer_id,
               array(SELECT t.tag_id FROM movie_release_profile_tags t
                     WHERE t.release_profile_id = p.id ORDER BY t.tag_id) AS "tags!"
        FROM movie_release_profiles p ORDER BY p.id
        "#
    )
    .fetch_all(executor)
    .await
}

/// One movie release profile.
pub async fn movie_release_profile(
    pool: &PgPool,
    id: i32,
) -> Result<Option<MovieReleaseProfile>, sqlx::Error> {
    Ok(movie_release_profiles(pool)
        .await?
        .into_iter()
        .find(|profile| profile.id == id))
}

/// Adds a profile; returns its id.
pub async fn insert_movie_release_profile(
    pool: &PgPool,
    profile: &MovieReleaseProfile,
) -> Result<i32, SaveReleaseProfileError> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO movie_release_profiles (name, enabled, required, ignored, indexer_id)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id
        "#,
        profile.name,
        profile.enabled,
        &profile.required,
        &profile.ignored,
        profile.indexer_id,
    )
    .fetch_one(&mut *transaction)
    .await?;
    set_tags(&mut transaction, id, &profile.tags).await?;
    transaction.commit().await?;
    Ok(id)
}

/// Replaces a profile. `false` if there is none.
pub async fn update_movie_release_profile(
    pool: &PgPool,
    profile: &MovieReleaseProfile,
) -> Result<bool, SaveReleaseProfileError> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE movie_release_profiles
        SET name = $2, enabled = $3, required = $4, ignored = $5, indexer_id = $6
        WHERE id = $1
        "#,
        profile.id,
        profile.name,
        profile.enabled,
        &profile.required,
        &profile.ignored,
        profile.indexer_id,
    )
    .execute(&mut *transaction)
    .await?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "DELETE FROM movie_release_profile_tags WHERE release_profile_id = $1",
        profile.id
    )
    .execute(&mut *transaction)
    .await?;
    set_tags(&mut transaction, profile.id, &profile.tags).await?;
    transaction.commit().await?;
    Ok(true)
}

async fn set_tags(
    transaction: &mut sqlx::PgConnection,
    id: i32,
    tags: &[i32],
) -> Result<(), SaveReleaseProfileError> {
    let missing = sqlx::query_scalar!(
        r#"SELECT DISTINCT id AS "id!" FROM unnest($1::int4[]) AS wanted (id)
           WHERE NOT EXISTS (SELECT 1 FROM tags t WHERE t.id = wanted.id) ORDER BY 1"#,
        tags,
    )
    .fetch_all(&mut *transaction)
    .await?;
    if !missing.is_empty() {
        return Err(SaveReleaseProfileError::MissingTags(missing));
    }
    sqlx::query!(
        r#"INSERT INTO movie_release_profile_tags (release_profile_id, tag_id)
           SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes a profile. True when it existed.
pub async fn delete_movie_release_profile(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM movie_release_profiles WHERE id = $1", id)
            .execute(pool)
            .await?
            .rows_affected()
            > 0,
    )
}

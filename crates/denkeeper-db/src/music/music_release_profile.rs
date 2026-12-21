//! Music release profiles (Lidarr's `ReleaseProfileService`; D177):
//! terms, one indexer (0 for any) and the tags a profile applies to; no
//! name.

use sqlx::{PgExecutor, PgPool};

use crate::profiles::SaveReleaseProfileError;

/// Lidarr's `ReleaseProfile`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicReleaseProfile {
    pub id: i32,
    pub enabled: bool,
    /// Terms as typed: `/regex/` or text.
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    /// 0 for any indexer.
    pub indexer_id: i32,
    /// Sorted; none means every artist.
    pub tags: Vec<i32>,
}

/// Every music release profile, by id.
pub async fn music_release_profiles(
    executor: impl PgExecutor<'_>,
) -> Result<Vec<MusicReleaseProfile>, sqlx::Error> {
    sqlx::query_as!(
        MusicReleaseProfile,
        r#"
        SELECT p.id, p.enabled, p.required, p.ignored, p.indexer_id,
               array(SELECT t.tag_id FROM music_release_profile_tags t
                     WHERE t.release_profile_id = p.id ORDER BY t.tag_id) AS "tags!"
        FROM music_release_profiles p ORDER BY p.id
        "#
    )
    .fetch_all(executor)
    .await
}

/// One music release profile.
pub async fn music_release_profile(
    pool: &PgPool,
    id: i32,
) -> Result<Option<MusicReleaseProfile>, sqlx::Error> {
    Ok(music_release_profiles(pool)
        .await?
        .into_iter()
        .find(|profile| profile.id == id))
}

/// Adds a profile; returns its id.
pub async fn insert_music_release_profile(
    pool: &PgPool,
    profile: &MusicReleaseProfile,
) -> Result<i32, SaveReleaseProfileError> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO music_release_profiles (enabled, required, ignored, indexer_id)
        VALUES ($1, $2, $3, $4)
        RETURNING id
        "#,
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
pub async fn update_music_release_profile(
    pool: &PgPool,
    profile: &MusicReleaseProfile,
) -> Result<bool, SaveReleaseProfileError> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE music_release_profiles
        SET enabled = $2, required = $3, ignored = $4, indexer_id = $5
        WHERE id = $1
        "#,
        profile.id,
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
        "DELETE FROM music_release_profile_tags WHERE release_profile_id = $1",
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
        r#"INSERT INTO music_release_profile_tags (release_profile_id, tag_id)
           SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes a profile. True when it existed.
pub async fn delete_music_release_profile(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM music_release_profiles WHERE id = $1", id)
            .execute(pool)
            .await?
            .rows_affected()
            > 0,
    )
}

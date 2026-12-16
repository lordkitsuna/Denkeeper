//! Release profiles (upstream's `ReleaseProfileService`; D40).

use denkeeper_profiles::release_profile::ReleaseProfile;
use sqlx::{PgExecutor, PgPool};

/// Why a save failed.
#[derive(Debug, thiserror::Error)]
pub enum SaveReleaseProfileError {
    #[error("Tags {0:?} don't exist")]
    MissingTags(Vec<i32>),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Every profile, by id.
pub async fn release_profiles(
    executor: impl PgExecutor<'_>,
) -> Result<Vec<ReleaseProfile>, sqlx::Error> {
    sqlx::query_as!(
        ReleaseProfile,
        r#"
        SELECT p.id, p.name, p.enabled, p.required, p.ignored, p.air_date_restriction,
               p.air_date_grace_period, p.allow_season_pack_without_all_episodes_aired,
               p.indexer_ids,
               array(SELECT t.tag_id FROM release_profile_tags t
                     WHERE t.release_profile_id = p.id AND NOT t.excluded
                     ORDER BY t.tag_id) AS "tags!",
               array(SELECT t.tag_id FROM release_profile_tags t
                     WHERE t.release_profile_id = p.id AND t.excluded
                     ORDER BY t.tag_id) AS "excluded_tags!"
        FROM release_profiles p ORDER BY p.id
        "#
    )
    .fetch_all(executor)
    .await
}

/// One profile.
pub async fn release_profile(
    pool: &PgPool,
    id: i32,
) -> Result<Option<ReleaseProfile>, sqlx::Error> {
    Ok(release_profiles(pool)
        .await?
        .into_iter()
        .find(|profile| profile.id == id))
}

/// Adds a profile; returns its id.
pub async fn insert_release_profile(
    pool: &PgPool,
    profile: &ReleaseProfile,
) -> Result<i32, SaveReleaseProfileError> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO release_profiles (name, enabled, required, ignored, air_date_restriction,
                                      air_date_grace_period,
                                      allow_season_pack_without_all_episodes_aired, indexer_ids)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        RETURNING id
        "#,
        profile.name,
        profile.enabled,
        &profile.required,
        &profile.ignored,
        profile.air_date_restriction,
        profile.air_date_grace_period,
        profile.allow_season_pack_without_all_episodes_aired,
        &profile.indexer_ids,
    )
    .fetch_one(&mut *transaction)
    .await?;
    set_tags(&mut transaction, id, profile).await?;
    transaction.commit().await?;
    Ok(id)
}

/// Replaces a profile. `false` if there is none.
pub async fn update_release_profile(
    pool: &PgPool,
    profile: &ReleaseProfile,
) -> Result<bool, SaveReleaseProfileError> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE release_profiles
        SET name = $2, enabled = $3, required = $4, ignored = $5, air_date_restriction = $6,
            air_date_grace_period = $7, allow_season_pack_without_all_episodes_aired = $8,
            indexer_ids = $9
        WHERE id = $1
        "#,
        profile.id,
        profile.name,
        profile.enabled,
        &profile.required,
        &profile.ignored,
        profile.air_date_restriction,
        profile.air_date_grace_period,
        profile.allow_season_pack_without_all_episodes_aired,
        &profile.indexer_ids,
    )
    .execute(&mut *transaction)
    .await?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "DELETE FROM release_profile_tags WHERE release_profile_id = $1",
        profile.id
    )
    .execute(&mut *transaction)
    .await?;
    set_tags(&mut transaction, profile.id, profile).await?;
    transaction.commit().await?;
    Ok(true)
}

async fn set_tags(
    transaction: &mut sqlx::PgConnection,
    id: i32,
    profile: &ReleaseProfile,
) -> Result<(), SaveReleaseProfileError> {
    let wanted: Vec<i32> = profile
        .tags
        .iter()
        .chain(&profile.excluded_tags)
        .copied()
        .collect();
    let missing = sqlx::query_scalar!(
        r#"SELECT DISTINCT id AS "id!" FROM unnest($1::int4[]) AS wanted (id)
           WHERE NOT EXISTS (SELECT 1 FROM tags t WHERE t.id = wanted.id) ORDER BY 1"#,
        &wanted,
    )
    .fetch_all(&mut *transaction)
    .await?;
    if !missing.is_empty() {
        return Err(SaveReleaseProfileError::MissingTags(missing));
    }
    // Excluded first: a tag in both (refused by the API) stays excluded.
    sqlx::query!(
        r#"INSERT INTO release_profile_tags (release_profile_id, tag_id, excluded)
           SELECT $1, tag, true FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        &profile.excluded_tags,
    )
    .execute(&mut *transaction)
    .await?;
    sqlx::query!(
        r#"INSERT INTO release_profile_tags (release_profile_id, tag_id, excluded)
           SELECT $1, tag, false FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        &profile.tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes a profile. True when it existed.
pub async fn delete_release_profile(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM release_profiles WHERE id = $1", id)
            .execute(pool)
            .await?
            .rows_affected()
            > 0,
    )
}

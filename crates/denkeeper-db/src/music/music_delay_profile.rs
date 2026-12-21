//! Music delay profiles (Lidarr's `DelayProfileService`; D177): the
//! shows' rules on their own tables. Profile 1 is the music library's default.

use sqlx::{PgExecutor, PgPool};

use crate::profiles::delay_profile::{renumber, reorder};
use crate::profiles::{DEFAULT_DELAY_PROFILE, DelayProfile, SaveDelayProfileError};

/// Every music delay profile, by id.
pub async fn music_delay_profiles(
    executor: impl PgExecutor<'_>,
) -> Result<Vec<DelayProfile>, sqlx::Error> {
    sqlx::query_as!(
        DelayProfile,
        r#"
        SELECT p.id, p.enable_usenet, p.enable_torrent, p.preferred_protocol, p.usenet_delay,
               p.torrent_delay, p.sort_order AS "order", p.bypass_if_highest_quality,
               p.bypass_if_above_custom_format_score, p.minimum_custom_format_score,
               array(SELECT t.tag_id FROM music_delay_profile_tags t
                     WHERE t.delay_profile_id = p.id ORDER BY t.tag_id) AS "tags!"
        FROM music_delay_profiles p ORDER BY p.id
        "#
    )
    .fetch_all(executor)
    .await
}

/// One music delay profile.
pub async fn music_delay_profile(
    pool: &PgPool,
    id: i32,
) -> Result<Option<DelayProfile>, sqlx::Error> {
    Ok(music_delay_profiles(pool)
        .await?
        .into_iter()
        .find(|profile| profile.id == id))
}

/// Adds a profile, ordered after the others.
pub async fn insert_music_delay_profile(
    pool: &PgPool,
    profile: &DelayProfile,
) -> Result<i32, SaveDelayProfileError> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO music_delay_profiles (enable_usenet, enable_torrent, preferred_protocol,
                                          usenet_delay, torrent_delay, sort_order,
                                          bypass_if_highest_quality,
                                          bypass_if_above_custom_format_score,
                                          minimum_custom_format_score)
        VALUES ($1, $2, $3, $4, $5, (SELECT count(*)::int4 FROM music_delay_profiles), $6, $7, $8)
        RETURNING id
        "#,
        profile.enable_usenet,
        profile.enable_torrent,
        profile.preferred_protocol,
        profile.usenet_delay,
        profile.torrent_delay,
        profile.bypass_if_highest_quality,
        profile.bypass_if_above_custom_format_score,
        profile.minimum_custom_format_score,
    )
    .fetch_one(&mut *transaction)
    .await?;
    set_tags(&mut transaction, id, &profile.tags).await?;
    transaction.commit().await?;
    Ok(id)
}

/// Replaces a profile's settings and tags; its order stays. `false` if
/// there is none.
pub async fn update_music_delay_profile(
    pool: &PgPool,
    profile: &DelayProfile,
) -> Result<bool, SaveDelayProfileError> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE music_delay_profiles
        SET enable_usenet = $2, enable_torrent = $3, preferred_protocol = $4, usenet_delay = $5,
            torrent_delay = $6, bypass_if_highest_quality = $7,
            bypass_if_above_custom_format_score = $8, minimum_custom_format_score = $9
        WHERE id = $1
        "#,
        profile.id,
        profile.enable_usenet,
        profile.enable_torrent,
        profile.preferred_protocol,
        profile.usenet_delay,
        profile.torrent_delay,
        profile.bypass_if_highest_quality,
        profile.bypass_if_above_custom_format_score,
        profile.minimum_custom_format_score,
    )
    .execute(&mut *transaction)
    .await?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "DELETE FROM music_delay_profile_tags WHERE delay_profile_id = $1",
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
) -> Result<(), SaveDelayProfileError> {
    let missing = sqlx::query_scalar!(
        r#"SELECT id AS "id!" FROM unnest($1::int4[]) AS wanted (id)
           WHERE NOT EXISTS (SELECT 1 FROM tags t WHERE t.id = wanted.id) ORDER BY id"#,
        tags,
    )
    .fetch_all(&mut *transaction)
    .await?;
    if !missing.is_empty() {
        return Err(SaveDelayProfileError::MissingTags(missing));
    }
    sqlx::query!(
        r#"INSERT INTO music_delay_profile_tags (delay_profile_id, tag_id)
           SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

async fn set_orders(
    transaction: &mut sqlx::PgConnection,
    profiles: &[DelayProfile],
) -> Result<(), sqlx::Error> {
    let ids: Vec<i32> = profiles.iter().map(|profile| profile.id).collect();
    let orders: Vec<i32> = profiles.iter().map(|profile| profile.order).collect();
    sqlx::query!(
        r#"UPDATE music_delay_profiles p SET sort_order = o.sort_order
           FROM unnest($1::int4[], $2::int4[]) AS o (id, sort_order) WHERE p.id = o.id"#,
        &ids,
        &orders,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes a profile (never the default) and renumbers the rest from 1.
/// True when it existed.
pub async fn delete_music_delay_profile(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    if id == DEFAULT_DELAY_PROFILE {
        return Ok(false);
    }
    let mut transaction = pool.begin().await?;
    let deleted = sqlx::query!("DELETE FROM music_delay_profiles WHERE id = $1", id)
        .execute(&mut *transaction)
        .await?
        .rows_affected()
        > 0;
    let mut all = music_delay_profiles(&mut *transaction).await?;
    renumber(&mut all);
    set_orders(&mut transaction, &all).await?;
    transaction.commit().await?;
    Ok(deleted)
}

/// Upstream's `Reorder`: `id` moves to just after `after`; the default
/// stays last. Returns every profile.
pub async fn reorder_music_delay_profiles(
    pool: &PgPool,
    id: i32,
    after: Option<i32>,
) -> Result<Vec<DelayProfile>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let mut all = music_delay_profiles(&mut *transaction).await?;
    all.sort_by_key(|profile| profile.order);
    reorder(&mut all, id, after);
    set_orders(&mut transaction, &all).await?;
    transaction.commit().await?;
    music_delay_profiles(pool).await
}

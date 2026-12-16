//! Delay profiles (upstream's `DelayProfileService`; D38). Profile 1 is
//! the default: no tags, ordered last.

use sqlx::{PgExecutor, PgPool};

/// The default profile's id.
pub const DEFAULT_DELAY_PROFILE: i32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelayProfile {
    pub id: i32,
    pub enable_usenet: bool,
    pub enable_torrent: bool,
    /// `usenet` or `torrent`.
    pub preferred_protocol: String,
    /// Minutes.
    pub usenet_delay: i32,
    pub torrent_delay: i32,
    pub order: i32,
    pub bypass_if_highest_quality: bool,
    pub bypass_if_above_custom_format_score: bool,
    pub minimum_custom_format_score: i32,
    /// Sorted.
    pub tags: Vec<i32>,
}

impl DelayProfile {
    /// Upstream's `GetProtocolDelay`, minutes.
    #[must_use]
    pub fn delay_for(&self, protocol: &str) -> i32 {
        if protocol == "torrent" {
            self.torrent_delay
        } else {
            self.usenet_delay
        }
    }

    /// Whether `protocol` may be grabbed at all (upstream's
    /// `ProtocolSpecification`).
    #[must_use]
    pub fn allows(&self, protocol: &str) -> bool {
        match protocol {
            "torrent" => self.enable_torrent,
            "usenet" => self.enable_usenet,
            _ => true,
        }
    }

    /// The profile that applies to a series with `tags` among `profiles`
    /// (upstream's `BestForTags`): the first by order whose tags meet the
    /// series' or that has none.
    #[must_use]
    pub fn best_for<'a>(profiles: &'a [Self], tags: &[i32]) -> Option<&'a Self> {
        profiles
            .iter()
            .filter(|profile| {
                profile.tags.is_empty() || profile.tags.iter().any(|tag| tags.contains(tag))
            })
            .min_by_key(|profile| profile.order)
    }
}

/// Why a save failed.
#[derive(Debug, thiserror::Error)]
pub enum SaveDelayProfileError {
    #[error("Tags {0:?} don't exist")]
    MissingTags(Vec<i32>),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Every profile, by id.
pub async fn delay_profiles(
    executor: impl PgExecutor<'_>,
) -> Result<Vec<DelayProfile>, sqlx::Error> {
    sqlx::query_as!(
        DelayProfile,
        r#"
        SELECT p.id, p.enable_usenet, p.enable_torrent, p.preferred_protocol, p.usenet_delay,
               p.torrent_delay, p.sort_order AS "order", p.bypass_if_highest_quality,
               p.bypass_if_above_custom_format_score, p.minimum_custom_format_score,
               array(SELECT t.tag_id FROM delay_profile_tags t
                     WHERE t.delay_profile_id = p.id ORDER BY t.tag_id) AS "tags!"
        FROM delay_profiles p ORDER BY p.id
        "#
    )
    .fetch_all(executor)
    .await
}

/// One profile.
pub async fn delay_profile(pool: &PgPool, id: i32) -> Result<Option<DelayProfile>, sqlx::Error> {
    Ok(delay_profiles(pool)
        .await?
        .into_iter()
        .find(|profile| profile.id == id))
}

/// Adds a profile, ordered after the others (upstream: `Order = Count()`).
pub async fn insert_delay_profile(
    pool: &PgPool,
    profile: &DelayProfile,
) -> Result<i32, SaveDelayProfileError> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO delay_profiles (enable_usenet, enable_torrent, preferred_protocol, usenet_delay,
                                    torrent_delay, sort_order, bypass_if_highest_quality,
                                    bypass_if_above_custom_format_score,
                                    minimum_custom_format_score)
        VALUES ($1, $2, $3, $4, $5, (SELECT count(*)::int4 FROM delay_profiles), $6, $7, $8)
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

/// Replaces a profile's settings and tags; its place in the order stays
/// (reordering has its own route). `false` if there is none.
pub async fn update_delay_profile(
    pool: &PgPool,
    profile: &DelayProfile,
) -> Result<bool, SaveDelayProfileError> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE delay_profiles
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
        "DELETE FROM delay_profile_tags WHERE delay_profile_id = $1",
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
        r#"INSERT INTO delay_profile_tags (delay_profile_id, tag_id)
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
        r#"UPDATE delay_profiles p SET sort_order = o.sort_order
           FROM unnest($1::int4[], $2::int4[]) AS o (id, sort_order) WHERE p.id = o.id"#,
        &ids,
        &orders,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes a profile (never the default) and renumbers the rest from 1,
/// as upstream. True when it existed.
pub async fn delete_delay_profile(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    if id == DEFAULT_DELAY_PROFILE {
        return Ok(false);
    }
    let mut transaction = pool.begin().await?;
    let deleted = sqlx::query!("DELETE FROM delay_profiles WHERE id = $1", id)
        .execute(&mut *transaction)
        .await?
        .rows_affected()
        > 0;
    let mut all = delay_profiles(&mut *transaction).await?;
    renumber(&mut all);
    set_orders(&mut transaction, &all).await?;
    transaction.commit().await?;
    Ok(deleted)
}

/// Upstream's `Reorder`: `id` moves to just after `after` (to the top
/// without one); the default stays last. Returns every profile.
pub async fn reorder_delay_profiles(
    pool: &PgPool,
    id: i32,
    after: Option<i32>,
) -> Result<Vec<DelayProfile>, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let mut all = delay_profiles(&mut *transaction).await?;
    all.sort_by_key(|profile| profile.order);
    reorder(&mut all, id, after);
    set_orders(&mut transaction, &all).await?;
    transaction.commit().await?;
    delay_profiles(pool).await
}

/// Orders the profiles from 1 after a delete, the default staying last.
pub(crate) fn renumber(all: &mut [DelayProfile]) {
    all.sort_by_key(|profile| profile.order);
    for (index, profile) in (1..).zip(all.iter_mut()) {
        if profile.id != DEFAULT_DELAY_PROFILE {
            profile.order = index;
        }
    }
}

/// The reordering itself, on profiles sorted by order.
pub(crate) fn reorder(all: &mut [DelayProfile], id: i32, after_id: Option<i32>) {
    let Some(moving_order) = all.iter().find(|p| p.id == id).map(|p| p.order) else {
        return;
    };
    let after =
        after_id.and_then(|after| all.iter().find(|p| p.id == after).map(|p| (p.id, p.order)));
    let after_order = match after {
        None => 0,
        Some((_, order)) if moving_order < order => order - 1,
        Some((_, order)) => order,
    };
    let mut after_count = after_order + 2;
    for profile in all.iter_mut() {
        if profile.id == DEFAULT_DELAY_PROFILE {
            continue;
        }
        if profile.id == id {
            profile.order = after_order + 1;
        } else if Some(profile.id) == after.map(|(id, _)| id) {
            profile.order = after_order;
        } else if profile.order > after_order {
            profile.order = after_count;
            after_count += 1;
        } else if profile.order > moving_order {
            profile.order -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: i32, order: i32, tags: &[i32]) -> DelayProfile {
        DelayProfile {
            id,
            enable_usenet: true,
            enable_torrent: true,
            preferred_protocol: "usenet".to_owned(),
            usenet_delay: 0,
            torrent_delay: 0,
            order,
            bypass_if_highest_quality: false,
            bypass_if_above_custom_format_score: false,
            minimum_custom_format_score: 0,
            tags: tags.to_vec(),
        }
    }

    fn orders(all: &[DelayProfile]) -> Vec<(i32, i32)> {
        let mut pairs: Vec<(i32, i32)> = all.iter().map(|p| (p.id, p.order)).collect();
        pairs.sort_unstable();
        pairs
    }

    #[test]
    fn reordering_moves_one_after_another() {
        let mut all = vec![
            profile(2, 1, &[1]),
            profile(3, 2, &[2]),
            profile(4, 3, &[3]),
            profile(1, i32::MAX, &[]),
        ];
        reorder(&mut all, 4, None);
        assert_eq!(orders(&all), [(1, i32::MAX), (2, 2), (3, 3), (4, 1)]);
        all.sort_by_key(|p| p.order);
        reorder(&mut all, 4, Some(3));
        assert_eq!(orders(&all), [(1, i32::MAX), (2, 1), (3, 2), (4, 3)]);
    }

    #[test]
    fn the_first_matching_profile_applies() {
        let all = [
            profile(1, i32::MAX, &[]),
            profile(2, 1, &[5]),
            profile(3, 2, &[6]),
        ];
        assert_eq!(DelayProfile::best_for(&all, &[6]).unwrap().id, 3);
        assert_eq!(DelayProfile::best_for(&all, &[5, 6]).unwrap().id, 2);
        assert_eq!(DelayProfile::best_for(&all, &[]).unwrap().id, 1);
    }
}

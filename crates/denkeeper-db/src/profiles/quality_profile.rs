//! Quality profile rows; the item list is jsonb in `denkeeper_profiles`'s shape,
//! custom format scores in `quality_profile_format_items` (D27).

use denkeeper_profiles::{FormatItem, ProfileItem, QualityProfile};
use serde_json::Value;
use sqlx::{Connection, PgConnection, PgPool};

/// Why a profile can't be deleted.
#[derive(Debug, thiserror::Error)]
pub enum DeleteProfileError {
    /// A series still uses it (upstream's `QualityProfileInUseException`).
    #[error("QualityProfile [{0}] is in use.")]
    InUse(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

struct Row {
    id: i32,
    name: String,
    upgrade_allowed: bool,
    cutoff: i32,
    min_format_score: i32,
    cutoff_format_score: i32,
    min_upgrade_format_score: i32,
    items: Value,
}

impl TryFrom<Row> for QualityProfile {
    type Error = sqlx::Error;

    fn try_from(row: Row) -> Result<Self, Self::Error> {
        let items: Vec<ProfileItem> = serde_json::from_value(row.items)
            .map_err(|error| sqlx::Error::Decode(Box::new(error)))?;
        Ok(Self {
            id: row.id,
            name: row.name,
            upgrade_allowed: row.upgrade_allowed,
            cutoff: row.cutoff,
            items,
            min_format_score: row.min_format_score,
            cutoff_format_score: row.cutoff_format_score,
            min_upgrade_format_score: row.min_upgrade_format_score,
            format_items: Vec::new(),
        })
    }
}

/// Fills each profile's format items, newest format first (upstream adds
/// new formats at the top).
async fn with_format_items(
    pool: &PgPool,
    mut profiles: Vec<QualityProfile>,
) -> Result<Vec<QualityProfile>, sqlx::Error> {
    let ids: Vec<i32> = profiles.iter().map(|profile| profile.id).collect();
    let rows = sqlx::query!(
        r#"
        SELECT quality_profile_id, custom_format_id, score
        FROM quality_profile_format_items
        WHERE quality_profile_id = ANY($1)
        ORDER BY custom_format_id DESC
        "#,
        &ids
    )
    .fetch_all(pool)
    .await?;
    for profile in &mut profiles {
        profile.format_items = rows
            .iter()
            .filter(|row| row.quality_profile_id == profile.id)
            .map(|row| FormatItem {
                format_id: row.custom_format_id,
                score: row.score,
            })
            .collect();
    }
    Ok(profiles)
}

/// Replaces the profile's format scores; zero scores aren't stored.
async fn write_format_items(
    connection: &mut PgConnection,
    profile_id: i32,
    items: &[FormatItem],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM quality_profile_format_items WHERE quality_profile_id = $1",
        profile_id
    )
    .execute(&mut *connection)
    .await?;
    let scored: Vec<&FormatItem> = items.iter().filter(|item| item.score != 0).collect();
    let formats: Vec<i32> = scored.iter().map(|item| item.format_id).collect();
    let scores: Vec<i32> = scored.iter().map(|item| item.score).collect();
    sqlx::query!(
        r#"
        INSERT INTO quality_profile_format_items (quality_profile_id, custom_format_id, score)
        SELECT $1, format, score FROM unnest($2::int4[], $3::int4[]) AS item(format, score)
        "#,
        profile_id,
        &formats,
        &scores,
    )
    .execute(&mut *connection)
    .await?;
    Ok(())
}

fn items_json(profile: &QualityProfile) -> Result<Value, sqlx::Error> {
    serde_json::to_value(&profile.items).map_err(|error| sqlx::Error::Encode(Box::new(error)))
}

/// Every profile by id.
pub async fn quality_profiles(pool: &PgPool) -> Result<Vec<QualityProfile>, sqlx::Error> {
    let profiles = sqlx::query_as!(
        Row,
        r#"
        SELECT id, name, upgrade_allowed, cutoff, min_format_score, cutoff_format_score,
               min_upgrade_format_score, items
        FROM quality_profiles ORDER BY id
        "#
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(QualityProfile::try_from)
    .collect::<Result<Vec<_>, _>>()?;
    with_format_items(pool, profiles).await
}

pub async fn quality_profile(
    pool: &PgPool,
    id: i32,
) -> Result<Option<QualityProfile>, sqlx::Error> {
    let profile = sqlx::query_as!(
        Row,
        r#"
        SELECT id, name, upgrade_allowed, cutoff, min_format_score, cutoff_format_score,
               min_upgrade_format_score, items
        FROM quality_profiles WHERE id = $1
        "#,
        id
    )
    .fetch_optional(pool)
    .await?
    .map(QualityProfile::try_from)
    .transpose()?;
    match profile {
        Some(profile) => Ok(with_format_items(pool, vec![profile]).await?.pop()),
        None => Ok(None),
    }
}

pub async fn quality_profile_exists(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    let found = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM quality_profiles WHERE id = $1) AS "exists!""#,
        id
    )
    .fetch_one(pool)
    .await?;
    Ok(found)
}

/// Adds a profile (its `id` is ignored) with its format scores and returns
/// the new id. The caller validates it first (format ids must exist).
pub async fn insert_quality_profile(
    pool: &PgPool,
    profile: &QualityProfile,
) -> Result<i32, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO quality_profiles (name, upgrade_allowed, cutoff, min_format_score,
                                      cutoff_format_score, min_upgrade_format_score, items)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        RETURNING id
        "#,
        profile.name,
        profile.upgrade_allowed,
        profile.cutoff,
        profile.min_format_score,
        profile.cutoff_format_score,
        profile.min_upgrade_format_score,
        items_json(profile)?,
    )
    .fetch_one(&mut *transaction)
    .await?;
    write_format_items(&mut transaction, id, &profile.format_items).await?;
    transaction.commit().await?;
    Ok(id)
}

/// Replaces the profile with `profile.id`, format scores included. False
/// when there is none.
pub async fn update_quality_profile(
    pool: &PgPool,
    profile: &QualityProfile,
) -> Result<bool, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE quality_profiles
        SET name = $2, upgrade_allowed = $3, cutoff = $4, min_format_score = $5,
            cutoff_format_score = $6, min_upgrade_format_score = $7, items = $8
        WHERE id = $1
        "#,
        profile.id,
        profile.name,
        profile.upgrade_allowed,
        profile.cutoff,
        profile.min_format_score,
        profile.cutoff_format_score,
        profile.min_upgrade_format_score,
        items_json(profile)?,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();
    if updated == 0 {
        return Ok(false);
    }
    write_format_items(&mut transaction, profile.id, &profile.format_items).await?;
    transaction.commit().await?;
    Ok(true)
}

/// Deletes a profile; a missing one is not an error. The series foreign key
/// refuses it while a series uses it.
pub async fn delete_quality_profile(pool: &PgPool, id: i32) -> Result<(), DeleteProfileError> {
    let deleted = sqlx::query!("DELETE FROM quality_profiles WHERE id = $1", id)
        .execute(pool)
        .await;
    match deleted {
        Ok(_) => Ok(()),
        Err(sqlx::Error::Database(error)) if error.is_foreign_key_violation() => {
            let name = sqlx::query_scalar!("SELECT name FROM quality_profiles WHERE id = $1", id)
                .fetch_optional(pool)
                .await?
                .unwrap_or_default();
            Err(DeleteProfileError::InUse(name))
        }
        Err(error) => Err(error.into()),
    }
}

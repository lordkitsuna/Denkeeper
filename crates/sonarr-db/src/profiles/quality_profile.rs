//! Quality profile rows; the item list is jsonb in `sonarr_profiles`'s shape.

use serde_json::Value;
use sonarr_profiles::{ProfileItem, QualityProfile};
use sqlx::PgPool;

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
        })
    }
}

fn items_json(profile: &QualityProfile) -> Result<Value, sqlx::Error> {
    serde_json::to_value(&profile.items).map_err(|error| sqlx::Error::Encode(Box::new(error)))
}

/// Every profile by id.
pub async fn quality_profiles(pool: &PgPool) -> Result<Vec<QualityProfile>, sqlx::Error> {
    sqlx::query_as!(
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
    .collect()
}

pub async fn quality_profile(
    pool: &PgPool,
    id: i32,
) -> Result<Option<QualityProfile>, sqlx::Error> {
    sqlx::query_as!(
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
    .transpose()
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

/// Adds a profile (its `id` is ignored) and returns the new id. The caller
/// validates it first.
pub async fn insert_quality_profile(
    pool: &PgPool,
    profile: &QualityProfile,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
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
    .fetch_one(pool)
    .await
}

/// Replaces the profile with `profile.id`. False when there is none.
pub async fn update_quality_profile(
    pool: &PgPool,
    profile: &QualityProfile,
) -> Result<bool, sqlx::Error> {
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
    .execute(pool)
    .await?
    .rows_affected();
    Ok(updated > 0)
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

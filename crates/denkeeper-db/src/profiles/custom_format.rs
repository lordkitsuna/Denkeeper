//! Custom format rows (D27): the conditions as jsonb in
//! `denkeeper_profiles::custom_format::StoredSpecification`'s shape.

use denkeeper_profiles::custom_format::{CustomFormat, StoredSpecification};
use serde_json::Value;
use sqlx::{Connection, PgPool};

/// Why a format can't be saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveFormatError {
    /// Upstream's "Must be unique." on the name.
    #[error("Must be unique.")]
    NameTaken,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

struct Row {
    id: i32,
    name: String,
    include_custom_format_when_renaming: bool,
    specifications: Value,
}

impl TryFrom<Row> for CustomFormat {
    type Error = sqlx::Error;

    fn try_from(row: Row) -> Result<Self, Self::Error> {
        let stored: Vec<StoredSpecification> = serde_json::from_value(row.specifications)
            .map_err(|error| sqlx::Error::Decode(Box::new(error)))?;
        let specifications = stored
            .iter()
            .map(StoredSpecification::to_specification)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|message| sqlx::Error::Decode(message.into()))?;
        Ok(Self {
            id: row.id,
            name: row.name,
            include_when_renaming: row.include_custom_format_when_renaming,
            specifications,
        })
    }
}

fn specifications_json(format: &CustomFormat) -> Value {
    Value::Array(
        format
            .specifications
            .iter()
            .map(|specification| {
                serde_json::to_value(StoredSpecification::from(specification))
                    .unwrap_or(Value::Null)
            })
            .collect(),
    )
}

fn name_taken(error: sqlx::Error) -> SaveFormatError {
    match error {
        sqlx::Error::Database(ref database) if database.is_unique_violation() => {
            SaveFormatError::NameTaken
        }
        other => SaveFormatError::Database(other),
    }
}

/// Every format by id.
pub async fn custom_formats(pool: &PgPool) -> Result<Vec<CustomFormat>, sqlx::Error> {
    sqlx::query_as!(
        Row,
        r#"
        SELECT id, name, include_custom_format_when_renaming, specifications
        FROM custom_formats ORDER BY id
        "#
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(CustomFormat::try_from)
    .collect()
}

pub async fn custom_format(pool: &PgPool, id: i32) -> Result<Option<CustomFormat>, sqlx::Error> {
    sqlx::query_as!(
        Row,
        r#"
        SELECT id, name, include_custom_format_when_renaming, specifications
        FROM custom_formats WHERE id = $1
        "#,
        id
    )
    .fetch_optional(pool)
    .await?
    .map(CustomFormat::try_from)
    .transpose()
}

/// Adds a format (its `id` is ignored); it scores 0 in every profile until
/// a profile says otherwise.
pub async fn insert_custom_format(
    pool: &PgPool,
    format: &CustomFormat,
) -> Result<i32, SaveFormatError> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO custom_formats (name, include_custom_format_when_renaming, specifications)
        VALUES ($1, $2, $3)
        RETURNING id
        "#,
        format.name,
        format.include_when_renaming,
        specifications_json(format),
    )
    .fetch_one(pool)
    .await
    .map_err(name_taken)
}

/// Replaces the format with `format.id`. False when there is none.
pub async fn update_custom_format(
    pool: &PgPool,
    format: &CustomFormat,
) -> Result<bool, SaveFormatError> {
    let updated = sqlx::query!(
        r#"
        UPDATE custom_formats
        SET name = $2, include_custom_format_when_renaming = $3, specifications = $4
        WHERE id = $1
        "#,
        format.id,
        format.name,
        format.include_when_renaming,
        specifications_json(format),
    )
    .execute(pool)
    .await
    .map_err(name_taken)?
    .rows_affected();
    Ok(updated > 0)
}

/// Sets `includeCustomFormatWhenRenaming` on the formats (upstream's bulk
/// update); unknown ids are ignored.
pub async fn set_include_when_renaming(
    pool: &PgPool,
    ids: &[i32],
    include: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE custom_formats SET include_custom_format_when_renaming = $2 WHERE id = ANY($1)",
        ids,
        include
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes the formats (their scores go along). With no format left, the
/// profiles' format scores reset, as upstream's `CustomFormatDeletedEvent`.
pub async fn delete_custom_formats(pool: &PgPool, ids: &[i32]) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    sqlx::query!("DELETE FROM custom_formats WHERE id = ANY($1)", ids)
        .execute(&mut *transaction)
        .await?;
    sqlx::query!(
        r#"
        UPDATE quality_profiles
        SET min_format_score = 0, cutoff_format_score = 0, min_upgrade_format_score = 1
        WHERE NOT EXISTS (SELECT 1 FROM custom_formats)
        "#
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}

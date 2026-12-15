//! Metadata consumer rows with their tags, saved as upstream's provider
//! definitions are (D70).

use serde_json::{Map, Value};
use sqlx::PgPool;

use crate::SaveProviderError;

/// What the user sets on a consumer (upstream's `MetadataDefinition`).
#[derive(Debug, Clone, PartialEq)]
pub struct MetadataDefinition {
    pub name: String,
    pub implementation: String,
    pub config_contract: String,
    pub settings: Map<String, Value>,
    pub enable: bool,
    pub tags: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetadataRow {
    pub id: i32,
    pub definition: MetadataDefinition,
}

struct Row {
    id: i32,
    name: String,
    implementation: String,
    config_contract: String,
    settings: Value,
    enable: bool,
    tags: Vec<i32>,
}

impl From<Row> for MetadataRow {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            definition: MetadataDefinition {
                name: row.name,
                implementation: row.implementation,
                config_contract: row.config_contract,
                settings: match row.settings {
                    Value::Object(map) => map,
                    _ => Map::new(),
                },
                enable: row.enable,
                tags: row.tags,
            },
        }
    }
}

/// Every consumer, by id.
pub async fn metadata_consumers(pool: &PgPool) -> Result<Vec<MetadataRow>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.name, c.implementation, c.config_contract, c.settings, c.enable,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM metadata_consumers c
        LEFT JOIN metadata_consumer_tags t ON t.metadata_consumer_id = c.id
        GROUP BY c.id
        ORDER BY c.id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(MetadataRow::from).collect())
}

pub async fn metadata_consumer(pool: &PgPool, id: i32) -> Result<Option<MetadataRow>, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.name, c.implementation, c.config_contract, c.settings, c.enable,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM metadata_consumers c
        LEFT JOIN metadata_consumer_tags t ON t.metadata_consumer_id = c.id
        WHERE c.id = $1
        GROUP BY c.id
        "#,
        id
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(MetadataRow::from))
}

/// Adds a consumer with its tags in one transaction.
pub async fn insert_metadata_consumer(
    pool: &PgPool,
    definition: &MetadataDefinition,
) -> Result<i32, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let inserted = sqlx::query_scalar!(
        r#"
        INSERT INTO metadata_consumers (name, implementation, config_contract, settings, enable)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id
        "#,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enable,
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| SaveProviderError::from_insert(error, &definition.name))?;
    set_tags(&mut transaction, inserted, &definition.tags).await?;
    transaction.commit().await?;
    Ok(inserted)
}

/// Replaces a consumer's definition; `false` if there is none.
pub async fn update_metadata_consumer(
    pool: &PgPool,
    id: i32,
    definition: &MetadataDefinition,
) -> Result<bool, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE metadata_consumers
        SET name = $2, implementation = $3, config_contract = $4, settings = $5, enable = $6
        WHERE id = $1
        "#,
        id,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enable,
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| SaveProviderError::from_insert(error, &definition.name))?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "DELETE FROM metadata_consumer_tags WHERE metadata_consumer_id = $1",
        id
    )
    .execute(&mut *transaction)
    .await?;
    set_tags(&mut transaction, id, &definition.tags).await?;
    transaction.commit().await?;
    Ok(true)
}

async fn set_tags(
    transaction: &mut sqlx::PgConnection,
    id: i32,
    tags: &[i32],
) -> Result<(), SaveProviderError> {
    let missing = sqlx::query_scalar!(
        r#"SELECT id AS "id!" FROM unnest($1::int4[]) AS wanted (id)
           WHERE NOT EXISTS (SELECT 1 FROM tags t WHERE t.id = wanted.id) ORDER BY id"#,
        tags,
    )
    .fetch_all(&mut *transaction)
    .await?;
    if !missing.is_empty() {
        return Err(SaveProviderError::MissingTags(missing));
    }
    sqlx::query!(
        r#"INSERT INTO metadata_consumer_tags (metadata_consumer_id, tag_id)
           SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes consumers; returns how many existed.
pub async fn delete_metadata_consumers(pool: &PgPool, ids: &[i32]) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM metadata_consumers WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(deleted.rows_affected())
}

//! Connection rows with their tags, saved as upstream's provider
//! definitions are.

use serde_json::{Map, Value};
use sqlx::PgPool;

use crate::SaveProviderError;

/// What the user sets on a connection (upstream's `NotificationDefinition`).
#[derive(Debug, Clone, PartialEq)]
pub struct ConnectionDefinition {
    pub name: String,
    pub implementation: String,
    pub config_contract: String,
    pub settings: Map<String, Value>,
    /// Event names whose `on…` flag is set (`Grab`, `SeriesAdd`).
    pub events: Vec<String>,
    pub include_health_warnings: bool,
    pub tags: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConnectionRow {
    pub id: i32,
    pub definition: ConnectionDefinition,
}

struct Row {
    id: i32,
    name: String,
    implementation: String,
    config_contract: String,
    settings: Value,
    events: Vec<String>,
    include_health_warnings: bool,
    tags: Vec<i32>,
}

impl From<Row> for ConnectionRow {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            definition: ConnectionDefinition {
                name: row.name,
                implementation: row.implementation,
                config_contract: row.config_contract,
                settings: match row.settings {
                    Value::Object(map) => map,
                    _ => Map::new(),
                },
                events: row.events,
                include_health_warnings: row.include_health_warnings,
                tags: row.tags,
            },
        }
    }
}

/// Every connection, by id.
pub async fn connections(pool: &PgPool) -> Result<Vec<ConnectionRow>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.name, c.implementation, c.config_contract, c.settings, c.events,
               c.include_health_warnings,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM connections c
        LEFT JOIN connection_tags t ON t.connection_id = c.id
        GROUP BY c.id
        ORDER BY c.id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(ConnectionRow::from).collect())
}

pub async fn connection(pool: &PgPool, id: i32) -> Result<Option<ConnectionRow>, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.name, c.implementation, c.config_contract, c.settings, c.events,
               c.include_health_warnings,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM connections c
        LEFT JOIN connection_tags t ON t.connection_id = c.id
        WHERE c.id = $1
        GROUP BY c.id
        "#,
        id
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(ConnectionRow::from))
}

/// Adds a connection with its tags in one transaction.
pub async fn insert_connection(
    pool: &PgPool,
    definition: &ConnectionDefinition,
) -> Result<i32, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let inserted = sqlx::query_scalar!(
        r#"
        INSERT INTO connections (name, implementation, config_contract, settings, events,
                                 include_health_warnings)
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id
        "#,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        &definition.events,
        definition.include_health_warnings,
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| SaveProviderError::from_insert(error, &definition.name))?;
    set_tags(&mut transaction, inserted, &definition.tags).await?;
    transaction.commit().await?;
    Ok(inserted)
}

/// Replaces a connection's definition; `false` if there is none.
pub async fn update_connection(
    pool: &PgPool,
    id: i32,
    definition: &ConnectionDefinition,
) -> Result<bool, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE connections
        SET name = $2, implementation = $3, config_contract = $4, settings = $5, events = $6,
            include_health_warnings = $7
        WHERE id = $1
        "#,
        id,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        &definition.events,
        definition.include_health_warnings,
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| SaveProviderError::from_insert(error, &definition.name))?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!("DELETE FROM connection_tags WHERE connection_id = $1", id)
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
        r#"INSERT INTO connection_tags (connection_id, tag_id)
           SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes connections; returns how many existed.
pub async fn delete_connections(pool: &PgPool, ids: &[i32]) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM connections WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(deleted.rows_affected())
}

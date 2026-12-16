//! Indexer rows: the provider definitions behind `/api/v5/indexer`.

use serde_json::Map;
use serde_json::Value;
use sqlx::PgPool;

use crate::SaveProviderError;

#[derive(Debug, Clone, PartialEq)]
pub struct IndexerRow {
    pub id: i32,
    pub definition: IndexerDefinition,
}

/// What the user sets on an indexer (upstream's `IndexerDefinition`).
#[derive(Debug, Clone, PartialEq)]
pub struct IndexerDefinition {
    pub name: String,
    pub implementation: String,
    pub config_contract: String,
    pub settings: Map<String, Value>,
    pub enable_rss: bool,
    pub enable_automatic_search: bool,
    pub enable_interactive_search: bool,
    /// `usenet` or `torrent`, from the implementation.
    pub protocol: String,
    /// 1 (first) to 50.
    pub priority: i32,
    /// Days; 0 for no limit.
    pub season_search_maximum_single_episode_age: i32,
    /// `None` for any client.
    pub download_client_id: Option<i32>,
    /// Ascending, without duplicates.
    pub tags: Vec<i32>,
}

struct Row {
    id: i32,
    name: String,
    implementation: String,
    config_contract: String,
    settings: Value,
    enable_rss: bool,
    enable_automatic_search: bool,
    enable_interactive_search: bool,
    protocol: String,
    priority: i32,
    season_search_maximum_single_episode_age: i32,
    download_client_id: Option<i32>,
    tags: Vec<i32>,
}

impl From<Row> for IndexerRow {
    fn from(row: Row) -> Self {
        let settings = match row.settings {
            Value::Object(settings) => settings,
            _ => Map::new(),
        };
        Self {
            id: row.id,
            definition: IndexerDefinition {
                name: row.name,
                implementation: row.implementation,
                config_contract: row.config_contract,
                settings,
                enable_rss: row.enable_rss,
                enable_automatic_search: row.enable_automatic_search,
                enable_interactive_search: row.enable_interactive_search,
                protocol: row.protocol,
                priority: row.priority,
                season_search_maximum_single_episode_age: row
                    .season_search_maximum_single_episode_age,
                download_client_id: row.download_client_id,
                tags: row.tags,
            },
        }
    }
}

/// Every indexer, by id.
pub async fn indexers(pool: &PgPool) -> Result<Vec<IndexerRow>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT i.id, i.name, i.implementation, i.config_contract, i.settings, i.enable_rss,
               i.enable_automatic_search, i.enable_interactive_search, i.protocol, i.priority,
               i.season_search_maximum_single_episode_age, i.download_client_id,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM indexers i
        LEFT JOIN indexer_tags t ON t.indexer_id = i.id
        GROUP BY i.id
        ORDER BY i.id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(IndexerRow::from).collect())
}

pub async fn indexer(pool: &PgPool, id: i32) -> Result<Option<IndexerRow>, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT i.id, i.name, i.implementation, i.config_contract, i.settings, i.enable_rss,
               i.enable_automatic_search, i.enable_interactive_search, i.protocol, i.priority,
               i.season_search_maximum_single_episode_age, i.download_client_id,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM indexers i
        LEFT JOIN indexer_tags t ON t.indexer_id = i.id
        WHERE i.id = $1
        GROUP BY i.id
        "#,
        id
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(IndexerRow::from))
}

/// Adds an indexer with its tags in one transaction.
pub async fn insert_indexer(
    pool: &PgPool,
    definition: &IndexerDefinition,
) -> Result<i32, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO indexers (name, implementation, config_contract, settings, enable_rss,
                              enable_automatic_search, enable_interactive_search, protocol, priority,
                              season_search_maximum_single_episode_age, download_client_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        RETURNING id
        "#,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enable_rss,
        definition.enable_automatic_search,
        definition.enable_interactive_search,
        definition.protocol,
        definition.priority,
        definition.season_search_maximum_single_episode_age,
        definition.download_client_id,
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| SaveProviderError::from_insert(error, &definition.name))?;
    set_tags(&mut transaction, id, &definition.tags).await?;
    transaction.commit().await?;
    Ok(id)
}

/// Replaces an indexer's definition; `false` if there is none.
pub async fn update_indexer(
    pool: &PgPool,
    id: i32,
    definition: &IndexerDefinition,
) -> Result<bool, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE indexers
        SET name = $2, implementation = $3, config_contract = $4, settings = $5, enable_rss = $6,
            enable_automatic_search = $7, enable_interactive_search = $8, protocol = $9,
            priority = $10, season_search_maximum_single_episode_age = $11,
            download_client_id = $12
        WHERE id = $1
        "#,
        id,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enable_rss,
        definition.enable_automatic_search,
        definition.enable_interactive_search,
        definition.protocol,
        definition.priority,
        definition.season_search_maximum_single_episode_age,
        definition.download_client_id,
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| SaveProviderError::from_insert(error, &definition.name))?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!("DELETE FROM indexer_tags WHERE indexer_id = $1", id)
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
        r#"INSERT INTO indexer_tags (indexer_id, tag_id)
           SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes indexers; returns how many existed.
pub async fn delete_indexers(pool: &PgPool, ids: &[i32]) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM indexers WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(deleted.rows_affected())
}

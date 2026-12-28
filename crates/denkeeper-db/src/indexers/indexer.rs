//! Indexer rows: the provider definitions behind `/api/v5/indexer` and
//! Radarr's `/api/v3/indexer`, one copy per library, linked (D129).

use denkeeper_profiles::Library;
use serde_json::Map;
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

use crate::SaveProviderError;
use crate::constraint;

#[derive(Debug, Clone, PartialEq)]
pub struct IndexerRow {
    pub id: i32,
    /// Shared by the copies of one indexer in the two libraries (D129).
    pub link_id: i32,
    pub definition: IndexerDefinition,
}

fn column(library: Library) -> &'static str {
    match library {
        Library::Series => "series",
        Library::Movies => "movies",
        Library::Music => "music",
    }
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
    link_id: i32,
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
            link_id: row.link_id,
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

/// Every indexer of the library, by id.
pub async fn indexers(pool: &PgPool, library: Library) -> Result<Vec<IndexerRow>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT i.id, i.link_id, i.name, i.implementation, i.config_contract, i.settings,
               i.enable_rss, i.enable_automatic_search, i.enable_interactive_search, i.protocol,
               i.priority, i.season_search_maximum_single_episode_age, i.download_client_id,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM indexers i
        LEFT JOIN indexer_tags t ON t.indexer_id = i.id
        WHERE i.library = $1
        GROUP BY i.id
        ORDER BY i.id
        "#,
        column(library)
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(IndexerRow::from).collect())
}

/// One indexer of the library; `None` for an id of the other library's.
pub async fn indexer(
    pool: &PgPool,
    library: Library,
    id: i32,
) -> Result<Option<IndexerRow>, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT i.id, i.link_id, i.name, i.implementation, i.config_contract, i.settings,
               i.enable_rss, i.enable_automatic_search, i.enable_interactive_search, i.protocol,
               i.priority, i.season_search_maximum_single_episode_age, i.download_client_id,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM indexers i
        LEFT JOIN indexer_tags t ON t.indexer_id = i.id
        WHERE i.id = $1 AND i.library = $2
        GROUP BY i.id
        "#,
        id,
        column(library)
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(IndexerRow::from))
}

/// Adds an indexer to the library with its tags in one transaction:
/// joining the link `link_id` (a copy of an indexer the other library has),
/// or a new one.
pub async fn insert_indexer(
    pool: &PgPool,
    library: Library,
    definition: &IndexerDefinition,
    link_id: Option<i32>,
) -> Result<i32, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO indexers (name, implementation, config_contract, settings, enable_rss,
                              enable_automatic_search, enable_interactive_search, protocol, priority,
                              season_search_maximum_single_episode_age, download_client_id,
                              library, link_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12,
                coalesce($13, nextval('indexer_links')::integer))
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
        column(library),
        link_id,
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::INDEXER_NAME)
    })?;
    set_tags(&mut transaction, id, &definition.tags).await?;
    transaction.commit().await?;
    Ok(id)
}

/// Replaces an indexer's definition; `false` if the library has none with
/// that id. Its linked copy gets the shared fields in the same transaction
/// (D129): name, enable flags, priority and the `shared_settings` keys. A
/// copy changed to another implementation leaves its link.
/// Runs in a savepoint when the caller holds a transaction (a bulk edit's).
pub async fn update_indexer(
    connection: &mut PgConnection,
    library: Library,
    id: i32,
    definition: &IndexerDefinition,
    shared_settings: &[&str],
) -> Result<bool, SaveProviderError> {
    use sqlx::Connection;

    let mut transaction = connection.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE indexers
        SET name = $2, implementation = $3, config_contract = $4, settings = $5, enable_rss = $6,
            enable_automatic_search = $7, enable_interactive_search = $8, protocol = $9,
            priority = $10, season_search_maximum_single_episode_age = $11,
            download_client_id = $12,
            link_id = CASE WHEN implementation = $3 THEN link_id
                           ELSE nextval('indexer_links')::integer END
        WHERE id = $1 AND library = $13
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
        column(library),
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::INDEXER_NAME)
    })?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    let shared: Map<String, Value> = definition
        .settings
        .iter()
        .filter(|(key, _)| shared_settings.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    // Only the settings this copy has: a library without one (the music's
    // fail downloads) leaves the others' as they are.
    let keys: Vec<String> = shared.keys().cloned().collect();
    sqlx::query!(
        r#"
        UPDATE indexers o
        SET name = s.name, enable_rss = s.enable_rss,
            enable_automatic_search = s.enable_automatic_search,
            enable_interactive_search = s.enable_interactive_search, priority = s.priority,
            settings = (o.settings - $2::text[]) || $3::jsonb
        FROM indexers s
        WHERE s.id = $1 AND o.link_id = s.link_id AND o.id <> s.id
        "#,
        id,
        &keys,
        Value::Object(shared),
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::INDEXER_NAME)
    })?;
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

/// Deletes the library's indexers; their linked copies stay. Returns how
/// many existed.
pub async fn delete_indexers(
    pool: &PgPool,
    library: Library,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!(
        "DELETE FROM indexers WHERE id = ANY($1) AND library = $2",
        ids,
        column(library)
    )
    .execute(pool)
    .await?;
    Ok(deleted.rows_affected())
}

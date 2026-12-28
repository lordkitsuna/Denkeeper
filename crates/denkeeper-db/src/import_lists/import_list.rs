//! Import list rows with their tags, saved as upstream's provider
//! definitions are (D45).

use serde_json::{Map, Value};
use sqlx::{PgConnection, PgPool};

use crate::SaveProviderError;
use crate::constraint;

/// What the user sets on a list (upstream's `ImportListDefinition`).
#[derive(Debug, Clone, PartialEq)]
pub struct ImportListDefinition {
    pub name: String,
    pub implementation: String,
    pub config_contract: String,
    pub settings: Map<String, Value>,
    pub enable_automatic_add: bool,
    pub search_for_missing_episodes: bool,
    /// The API's `MonitorTypes` name (`all`).
    pub should_monitor: String,
    /// `all` or `none`.
    pub monitor_new_items: String,
    pub quality_profile_id: i32,
    /// `standard`, `daily` or `anime`.
    pub series_type: String,
    pub season_folder: bool,
    pub root_folder_path: String,
    /// `none`, `add` or `sync`.
    pub tag_existing: String,
    pub language_id: i32,
    pub tags: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportListRow {
    pub id: i32,
    pub definition: ImportListDefinition,
}

struct Row {
    id: i32,
    name: String,
    implementation: String,
    config_contract: String,
    settings: Value,
    enable_automatic_add: bool,
    search_for_missing_episodes: bool,
    should_monitor: String,
    monitor_new_items: String,
    quality_profile_id: i32,
    series_type: String,
    season_folder: bool,
    root_folder_path: String,
    tag_existing: String,
    language_id: i32,
    tags: Vec<i32>,
}

impl From<Row> for ImportListRow {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            definition: ImportListDefinition {
                name: row.name,
                implementation: row.implementation,
                config_contract: row.config_contract,
                settings: match row.settings {
                    Value::Object(map) => map,
                    _ => Map::new(),
                },
                enable_automatic_add: row.enable_automatic_add,
                search_for_missing_episodes: row.search_for_missing_episodes,
                should_monitor: row.should_monitor,
                monitor_new_items: row.monitor_new_items,
                quality_profile_id: row.quality_profile_id,
                series_type: row.series_type,
                season_folder: row.season_folder,
                root_folder_path: row.root_folder_path,
                tag_existing: row.tag_existing,
                language_id: row.language_id,
                tags: row.tags,
            },
        }
    }
}

/// Every list, by id.
pub async fn import_lists(pool: &PgPool) -> Result<Vec<ImportListRow>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.name, c.implementation, c.config_contract, c.settings,
               c.enable_automatic_add, c.search_for_missing_episodes, c.should_monitor,
               c.monitor_new_items, c.quality_profile_id, c.series_type, c.season_folder,
               c.root_folder_path, c.tag_existing, c.language_id,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM import_lists c
        LEFT JOIN import_list_tags t ON t.import_list_id = c.id
        GROUP BY c.id
        ORDER BY c.id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(ImportListRow::from).collect())
}

pub async fn import_list(pool: &PgPool, id: i32) -> Result<Option<ImportListRow>, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.name, c.implementation, c.config_contract, c.settings,
               c.enable_automatic_add, c.search_for_missing_episodes, c.should_monitor,
               c.monitor_new_items, c.quality_profile_id, c.series_type, c.season_folder,
               c.root_folder_path, c.tag_existing, c.language_id,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM import_lists c
        LEFT JOIN import_list_tags t ON t.import_list_id = c.id
        WHERE c.id = $1
        GROUP BY c.id
        "#,
        id
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(ImportListRow::from))
}

/// Adds a list with its tags in one transaction.
pub async fn insert_import_list(
    pool: &PgPool,
    definition: &ImportListDefinition,
) -> Result<i32, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let inserted = sqlx::query_scalar!(
        r#"
        INSERT INTO import_lists (name, implementation, config_contract, settings,
                                  enable_automatic_add, search_for_missing_episodes,
                                  should_monitor, monitor_new_items, quality_profile_id,
                                  series_type, season_folder, root_folder_path, tag_existing,
                                  language_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
        RETURNING id
        "#,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enable_automatic_add,
        definition.search_for_missing_episodes,
        definition.should_monitor,
        definition.monitor_new_items,
        definition.quality_profile_id,
        definition.series_type,
        definition.season_folder,
        definition.root_folder_path,
        definition.tag_existing,
        definition.language_id,
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::IMPORT_LIST_NAME)
    })?;
    set_tags(&mut transaction, inserted, &definition.tags).await?;
    transaction.commit().await?;
    Ok(inserted)
}

/// Replaces a list's definition; `false` if there is none.
/// Runs in a savepoint when the caller holds a transaction (a bulk edit's).
pub async fn update_import_list(
    connection: &mut PgConnection,
    id: i32,
    definition: &ImportListDefinition,
) -> Result<bool, SaveProviderError> {
    use sqlx::Connection;

    let mut transaction = connection.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE import_lists
        SET name = $2, implementation = $3, config_contract = $4, settings = $5,
            enable_automatic_add = $6, search_for_missing_episodes = $7, should_monitor = $8,
            monitor_new_items = $9, quality_profile_id = $10, series_type = $11,
            season_folder = $12, root_folder_path = $13, tag_existing = $14, language_id = $15
        WHERE id = $1
        "#,
        id,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enable_automatic_add,
        definition.search_for_missing_episodes,
        definition.should_monitor,
        definition.monitor_new_items,
        definition.quality_profile_id,
        definition.series_type,
        definition.season_folder,
        definition.root_folder_path,
        definition.tag_existing,
        definition.language_id,
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::IMPORT_LIST_NAME)
    })?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!("DELETE FROM import_list_tags WHERE import_list_id = $1", id)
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
        r#"INSERT INTO import_list_tags (import_list_id, tag_id)
           SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes lists; returns how many existed.
pub async fn delete_import_lists(pool: &PgPool, ids: &[i32]) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM import_lists WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(deleted.rows_affected())
}

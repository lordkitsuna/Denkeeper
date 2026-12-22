//! Lidarr's import lists with their tags, saved as its provider
//! definitions are (D177).

use serde_json::{Map, Value};
use sqlx::PgPool;

use crate::SaveProviderError;

/// What the user sets on a list (Lidarr's `ImportListDefinition`).
#[derive(Debug, Clone, PartialEq)]
pub struct MusicImportListDefinition {
    pub name: String,
    pub implementation: String,
    pub config_contract: String,
    pub settings: Map<String, Value>,
    pub enable_automatic_add: bool,
    /// `none`, `specificAlbum` or `entireArtist`.
    pub should_monitor: String,
    pub should_monitor_existing: bool,
    pub should_search: bool,
    pub root_folder_path: String,
    /// `all`, `none` or `new`.
    pub monitor_new_items: String,
    pub quality_profile_id: i32,
    pub metadata_profile_id: i32,
    pub tags: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MusicImportListRow {
    pub id: i32,
    pub definition: MusicImportListDefinition,
}

struct Row {
    id: i32,
    name: String,
    implementation: String,
    config_contract: String,
    settings: Value,
    enable_automatic_add: bool,
    should_monitor: String,
    should_monitor_existing: bool,
    should_search: bool,
    root_folder_path: String,
    monitor_new_items: String,
    quality_profile_id: i32,
    metadata_profile_id: i32,
    tags: Vec<i32>,
}

impl From<Row> for MusicImportListRow {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            definition: MusicImportListDefinition {
                name: row.name,
                implementation: row.implementation,
                config_contract: row.config_contract,
                settings: match row.settings {
                    Value::Object(map) => map,
                    _ => Map::new(),
                },
                enable_automatic_add: row.enable_automatic_add,
                should_monitor: row.should_monitor,
                should_monitor_existing: row.should_monitor_existing,
                should_search: row.should_search,
                root_folder_path: row.root_folder_path,
                monitor_new_items: row.monitor_new_items,
                quality_profile_id: row.quality_profile_id,
                metadata_profile_id: row.metadata_profile_id,
                tags: row.tags,
            },
        }
    }
}

/// Every list, or the one with `id`, by id.
async fn select(pool: &PgPool, id: Option<i32>) -> Result<Vec<MusicImportListRow>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT l.id, l.name, l.implementation, l.config_contract, l.settings,
               l.enable_automatic_add, l.should_monitor, l.should_monitor_existing,
               l.should_search, l.root_folder_path, l.monitor_new_items, l.quality_profile_id,
               l.metadata_profile_id,
               array(SELECT t.tag_id FROM music_import_list_tags t
                     WHERE t.import_list_id = l.id ORDER BY t.tag_id) AS "tags!"
        FROM music_import_lists l
        WHERE $1::int4 IS NULL OR l.id = $1
        ORDER BY l.id
        "#,
        id
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(MusicImportListRow::from).collect())
}

/// Every list, by id.
pub async fn music_import_lists(pool: &PgPool) -> Result<Vec<MusicImportListRow>, sqlx::Error> {
    select(pool, None).await
}

pub async fn music_import_list(
    pool: &PgPool,
    id: i32,
) -> Result<Option<MusicImportListRow>, sqlx::Error> {
    Ok(select(pool, Some(id)).await?.into_iter().next())
}

/// Adds a list with its tags in one transaction.
pub async fn insert_music_import_list(
    pool: &PgPool,
    definition: &MusicImportListDefinition,
) -> Result<i32, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let inserted = sqlx::query_scalar!(
        r#"
        INSERT INTO music_import_lists (name, implementation, config_contract, settings,
                                        enable_automatic_add, should_monitor,
                                        should_monitor_existing, should_search, root_folder_path,
                                        monitor_new_items, quality_profile_id, metadata_profile_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
        RETURNING id
        "#,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enable_automatic_add,
        definition.should_monitor,
        definition.should_monitor_existing,
        definition.should_search,
        definition.root_folder_path,
        definition.monitor_new_items,
        definition.quality_profile_id,
        definition.metadata_profile_id,
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| SaveProviderError::from_insert(error, &definition.name))?;
    set_tags(&mut transaction, inserted, &definition.tags).await?;
    transaction.commit().await?;
    Ok(inserted)
}

/// Replaces a list's definition; `false` if there is none.
pub async fn update_music_import_list(
    pool: &PgPool,
    id: i32,
    definition: &MusicImportListDefinition,
) -> Result<bool, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE music_import_lists
        SET name = $2, implementation = $3, config_contract = $4, settings = $5,
            enable_automatic_add = $6, should_monitor = $7, should_monitor_existing = $8,
            should_search = $9, root_folder_path = $10, monitor_new_items = $11,
            quality_profile_id = $12, metadata_profile_id = $13
        WHERE id = $1
        "#,
        id,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enable_automatic_add,
        definition.should_monitor,
        definition.should_monitor_existing,
        definition.should_search,
        definition.root_folder_path,
        definition.monitor_new_items,
        definition.quality_profile_id,
        definition.metadata_profile_id,
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| SaveProviderError::from_insert(error, &definition.name))?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "DELETE FROM music_import_list_tags WHERE import_list_id = $1",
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
        r#"INSERT INTO music_import_list_tags (import_list_id, tag_id)
           SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes lists; returns how many existed.
pub async fn delete_music_import_lists(pool: &PgPool, ids: &[i32]) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM music_import_lists WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(deleted.rows_affected())
}

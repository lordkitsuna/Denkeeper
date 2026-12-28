//! Radarr's import lists with their tags, saved as its provider
//! definitions are, and its list sync level (D160).

use serde_json::{Map, Value};
use sqlx::{PgConnection, PgPool};

use crate::SaveProviderError;
use crate::constraint;

/// What the user sets on a list (Radarr's `ImportListDefinition`).
#[derive(Debug, Clone, PartialEq)]
pub struct MovieImportListDefinition {
    pub name: String,
    pub implementation: String,
    pub config_contract: String,
    pub settings: Map<String, Value>,
    pub enabled: bool,
    pub enable_auto: bool,
    /// `movieOnly`, `movieAndCollection` or `none`.
    pub monitor: String,
    pub quality_profile_id: i32,
    pub root_folder_path: String,
    pub search_on_add: bool,
    /// `tba`, `announced`, `inCinemas` or `released`.
    pub minimum_availability: String,
    pub tags: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MovieImportListRow {
    pub id: i32,
    pub definition: MovieImportListDefinition,
}

struct Row {
    id: i32,
    name: String,
    implementation: String,
    config_contract: String,
    settings: Value,
    enabled: bool,
    enable_auto: bool,
    monitor: String,
    quality_profile_id: i32,
    root_folder_path: String,
    search_on_add: bool,
    minimum_availability: String,
    tags: Vec<i32>,
}

impl From<Row> for MovieImportListRow {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            definition: MovieImportListDefinition {
                name: row.name,
                implementation: row.implementation,
                config_contract: row.config_contract,
                settings: match row.settings {
                    Value::Object(map) => map,
                    _ => Map::new(),
                },
                enabled: row.enabled,
                enable_auto: row.enable_auto,
                monitor: row.monitor,
                quality_profile_id: row.quality_profile_id,
                root_folder_path: row.root_folder_path,
                search_on_add: row.search_on_add,
                minimum_availability: row.minimum_availability,
                tags: row.tags,
            },
        }
    }
}

/// Every list, or the one with `id`, by id.
async fn select(pool: &PgPool, id: Option<i32>) -> Result<Vec<MovieImportListRow>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT l.id, l.name, l.implementation, l.config_contract, l.settings, l.enabled,
               l.enable_auto, l.monitor, l.quality_profile_id, l.root_folder_path,
               l.search_on_add, l.minimum_availability,
               array(SELECT t.tag_id FROM movie_import_list_tags t
                     WHERE t.import_list_id = l.id ORDER BY t.tag_id) AS "tags!"
        FROM movie_import_lists l
        WHERE $1::int4 IS NULL OR l.id = $1
        ORDER BY l.id
        "#,
        id
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(MovieImportListRow::from).collect())
}

/// Every list, by id.
pub async fn movie_import_lists(pool: &PgPool) -> Result<Vec<MovieImportListRow>, sqlx::Error> {
    select(pool, None).await
}

pub async fn movie_import_list(
    pool: &PgPool,
    id: i32,
) -> Result<Option<MovieImportListRow>, sqlx::Error> {
    Ok(select(pool, Some(id)).await?.into_iter().next())
}

/// Adds a list with its tags in one transaction.
pub async fn insert_movie_import_list(
    pool: &PgPool,
    definition: &MovieImportListDefinition,
) -> Result<i32, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let inserted = sqlx::query_scalar!(
        r#"
        INSERT INTO movie_import_lists (name, implementation, config_contract, settings, enabled,
                                        enable_auto, monitor, quality_profile_id,
                                        root_folder_path, search_on_add, minimum_availability)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        RETURNING id
        "#,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enabled,
        definition.enable_auto,
        definition.monitor,
        definition.quality_profile_id,
        definition.root_folder_path,
        definition.search_on_add,
        definition.minimum_availability,
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::MOVIE_IMPORT_LIST_NAME)
    })?;
    set_tags(&mut transaction, inserted, &definition.tags).await?;
    transaction.commit().await?;
    Ok(inserted)
}

/// Replaces a list's definition; `false` if there is none.
/// Runs in a savepoint when the caller holds a transaction (a bulk edit's).
pub async fn update_movie_import_list(
    connection: &mut PgConnection,
    id: i32,
    definition: &MovieImportListDefinition,
) -> Result<bool, SaveProviderError> {
    use sqlx::Connection;

    let mut transaction = connection.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE movie_import_lists
        SET name = $2, implementation = $3, config_contract = $4, settings = $5, enabled = $6,
            enable_auto = $7, monitor = $8, quality_profile_id = $9, root_folder_path = $10,
            search_on_add = $11, minimum_availability = $12
        WHERE id = $1
        "#,
        id,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enabled,
        definition.enable_auto,
        definition.monitor,
        definition.quality_profile_id,
        definition.root_folder_path,
        definition.search_on_add,
        definition.minimum_availability,
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::MOVIE_IMPORT_LIST_NAME)
    })?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "DELETE FROM movie_import_list_tags WHERE import_list_id = $1",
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
        r#"INSERT INTO movie_import_list_tags (import_list_id, tag_id)
           SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes lists; returns how many existed.
pub async fn delete_movie_import_lists(pool: &PgPool, ids: &[i32]) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM movie_import_lists WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(deleted.rows_affected())
}

/// Radarr's `ListSyncLevel`: `disabled`, `logOnly`, `keepAndUnmonitor`,
/// `removeAndKeep` or `removeAndDelete`.
pub async fn movie_list_sync_level(pool: &PgPool) -> Result<String, sqlx::Error> {
    sqlx::query_scalar!("SELECT list_sync_level FROM movie_import_list_config WHERE id = 1")
        .fetch_one(pool)
        .await
}

pub async fn save_movie_list_sync_level(pool: &PgPool, level: &str) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE movie_import_list_config SET list_sync_level = $1 WHERE id = 1",
        level
    )
    .execute(pool)
    .await?;
    Ok(())
}

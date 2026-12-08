//! Download client rows: the provider definitions behind `/api/v5/downloadclient`.

use chrono::DateTime;
use chrono::Utc;
use serde_json::Map;
use serde_json::Value;
use sqlx::PgPool;

use crate::SaveProviderError;

/// A stored download client.
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadClientRow {
    pub id: i32,
    pub definition: DownloadClientDefinition,
    pub polled_at: Option<DateTime<Utc>>,
    pub poll_error: Option<String>,
}

/// What the user sets on a download client (upstream's
/// `DownloadClientDefinition`).
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadClientDefinition {
    pub name: String,
    pub implementation: String,
    pub config_contract: String,
    pub settings: Map<String, Value>,
    pub enable: bool,
    /// `usenet` or `torrent`, from the implementation.
    pub protocol: String,
    /// 1 (first) to 50.
    pub priority: i32,
    pub remove_completed_downloads: bool,
    pub remove_failed_downloads: bool,
    /// Ascending, without duplicates.
    pub tags: Vec<i32>,
}

struct Row {
    id: i32,
    name: String,
    implementation: String,
    config_contract: String,
    settings: Value,
    enable: bool,
    protocol: String,
    priority: i32,
    remove_completed_downloads: bool,
    remove_failed_downloads: bool,
    tags: Vec<i32>,
    polled_at: Option<DateTime<Utc>>,
    poll_error: Option<String>,
}

impl From<Row> for DownloadClientRow {
    fn from(row: Row) -> Self {
        let settings = match row.settings {
            Value::Object(settings) => settings,
            _ => Map::new(),
        };
        Self {
            id: row.id,
            definition: DownloadClientDefinition {
                name: row.name,
                implementation: row.implementation,
                config_contract: row.config_contract,
                settings,
                enable: row.enable,
                protocol: row.protocol,
                priority: row.priority,
                remove_completed_downloads: row.remove_completed_downloads,
                remove_failed_downloads: row.remove_failed_downloads,
                tags: row.tags,
            },
            polled_at: row.polled_at,
            poll_error: row.poll_error,
        }
    }
}

/// Every download client, by id.
pub async fn download_clients(pool: &PgPool) -> Result<Vec<DownloadClientRow>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.name, c.implementation, c.config_contract, c.settings, c.enable,
               c.protocol, c.priority, c.remove_completed_downloads, c.remove_failed_downloads,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!",
               c.polled_at, c.poll_error
        FROM download_clients c
        LEFT JOIN download_client_tags t ON t.download_client_id = c.id
        GROUP BY c.id
        ORDER BY c.id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(DownloadClientRow::from).collect())
}

pub async fn download_client(
    pool: &PgPool,
    id: i32,
) -> Result<Option<DownloadClientRow>, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.name, c.implementation, c.config_contract, c.settings, c.enable,
               c.protocol, c.priority, c.remove_completed_downloads, c.remove_failed_downloads,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!",
               c.polled_at, c.poll_error
        FROM download_clients c
        LEFT JOIN download_client_tags t ON t.download_client_id = c.id
        WHERE c.id = $1
        GROUP BY c.id
        "#,
        id
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(DownloadClientRow::from))
}

/// Adds a download client with its tags in one transaction.
pub async fn insert_download_client(
    pool: &PgPool,
    definition: &DownloadClientDefinition,
) -> Result<i32, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let inserted = sqlx::query_scalar!(
        r#"
        INSERT INTO download_clients (name, implementation, config_contract, settings, enable,
                                      protocol, priority, remove_completed_downloads,
                                      remove_failed_downloads)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id
        "#,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enable,
        definition.protocol,
        definition.priority,
        definition.remove_completed_downloads,
        definition.remove_failed_downloads,
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| SaveProviderError::from_insert(error, &definition.name))?;
    set_tags(&mut transaction, inserted, &definition.tags).await?;
    transaction.commit().await?;
    Ok(inserted)
}

/// Replaces a download client's definition; `false` if there is none.
pub async fn update_download_client(
    pool: &PgPool,
    id: i32,
    definition: &DownloadClientDefinition,
) -> Result<bool, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE download_clients
        SET name = $2, implementation = $3, config_contract = $4, settings = $5, enable = $6,
            protocol = $7, priority = $8, remove_completed_downloads = $9,
            remove_failed_downloads = $10
        WHERE id = $1
        "#,
        id,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        definition.enable,
        definition.protocol,
        definition.priority,
        definition.remove_completed_downloads,
        definition.remove_failed_downloads,
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| SaveProviderError::from_insert(error, &definition.name))?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "DELETE FROM download_client_tags WHERE download_client_id = $1",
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
        r#"INSERT INTO download_client_tags (download_client_id, tag_id)
           SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING"#,
        id,
        tags,
    )
    .execute(&mut *transaction)
    .await?;
    Ok(())
}

/// Deletes download clients and, by cascade, their tracked downloads.
/// Returns how many existed.
pub async fn delete_download_clients(pool: &PgPool, ids: &[i32]) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM download_clients WHERE id = ANY($1)", ids)
        .execute(pool)
        .await?;
    Ok(deleted.rows_affected())
}

/// Records a poll: when it ran and the error, or `None` when it worked.
pub async fn record_poll(pool: &PgPool, id: i32, error: Option<&str>) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE download_clients SET polled_at = now(), poll_error = $2 WHERE id = $1",
        id,
        error
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Stores what the poll learnt about a client's folders (migration 26).
pub async fn record_folders(pool: &PgPool, id: i32, folders: &Value) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE download_clients SET folders = $2, folders_checked_at = now() WHERE id = $1",
        id,
        folders
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Whether a client's folders were last read longer than `minutes` ago,
/// or never.
pub async fn folders_due(pool: &PgPool, id: i32, minutes: i32) -> Result<bool, sqlx::Error> {
    let due = sqlx::query_scalar!(
        r#"
        SELECT folders_checked_at IS NULL
               OR folders_checked_at < now() - make_interval(mins => $2) AS "due!"
        FROM download_clients WHERE id = $1
        "#,
        id,
        minutes
    )
    .fetch_optional(pool)
    .await?;
    Ok(due.unwrap_or(false))
}

/// Each client's stored folders, by id (`None` until a poll has read them).
pub async fn client_folders(pool: &PgPool) -> Result<Vec<(i32, Option<Value>)>, sqlx::Error> {
    let rows = sqlx::query!("SELECT id, folders FROM download_clients ORDER BY id")
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|row| (row.id, row.folders)).collect())
}

//! Download client rows: the provider definitions behind `/api/v5/downloadclient`.

use chrono::DateTime;
use chrono::Utc;
use serde_json::Map;
use serde_json::Value;
use sqlx::PgPool;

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

/// Why a download client wasn't saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveDownloadClientError {
    #[error("a download client named {0} already exists")]
    NameTaken(String),
    #[error("tags {0:?} don't exist")]
    MissingTags(Vec<i32>),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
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
) -> Result<i32, SaveDownloadClientError> {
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
    .map_err(|error| name_taken(error, &definition.name))?;
    set_tags(&mut transaction, inserted, &definition.tags).await?;
    transaction.commit().await?;
    Ok(inserted)
}

/// Replaces a download client's definition; `false` if there is none.
pub async fn update_download_client(
    pool: &PgPool,
    id: i32,
    definition: &DownloadClientDefinition,
) -> Result<bool, SaveDownloadClientError> {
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
    .map_err(|error| name_taken(error, &definition.name))?;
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
) -> Result<(), SaveDownloadClientError> {
    let missing = sqlx::query_scalar!(
        r#"SELECT id AS "id!" FROM unnest($1::int4[]) AS wanted (id)
           WHERE NOT EXISTS (SELECT 1 FROM tags t WHERE t.id = wanted.id) ORDER BY id"#,
        tags,
    )
    .fetch_all(&mut *transaction)
    .await?;
    if !missing.is_empty() {
        return Err(SaveDownloadClientError::MissingTags(missing));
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

fn name_taken(error: sqlx::Error, name: &str) -> SaveDownloadClientError {
    match error {
        sqlx::Error::Database(database) if database.is_unique_violation() => {
            SaveDownloadClientError::NameTaken(name.to_owned())
        }
        other => other.into(),
    }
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

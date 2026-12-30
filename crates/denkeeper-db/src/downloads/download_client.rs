//! Download client rows: the provider definitions behind
//! `/api/v5/downloadclient` and Radarr's `/api/v3/downloadclient`, one copy
//! per library, linked (D130).

use chrono::DateTime;
use chrono::Utc;
use denkeeper_profiles::Library;
use serde_json::Map;
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

use crate::SaveProviderError;
use crate::constraint;

pub(crate) fn column(library: Library) -> &'static str {
    match library {
        Library::Series => "series",
        Library::Movies => "movies",
        Library::Music => "music",
    }
}

/// A stored download client.
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadClientRow {
    pub id: i32,
    pub library: Library,
    /// Shared by the copies of one client in the two libraries (D130).
    pub link_id: i32,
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
    library: String,
    link_id: i32,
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
            library: match row.library.as_str() {
                "movies" => Library::Movies,
                "music" => Library::Music,
                _ => Library::Series,
            },
            link_id: row.link_id,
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

/// Every download client of the library, by id.
pub async fn download_clients(
    pool: &PgPool,
    library: Library,
) -> Result<Vec<DownloadClientRow>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.library, c.link_id, c.name, c.implementation, c.config_contract, c.settings, c.enable,
               c.protocol, c.priority, c.remove_completed_downloads, c.remove_failed_downloads,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!",
               c.polled_at, c.poll_error
        FROM download_clients c
        LEFT JOIN download_client_tags t ON t.download_client_id = c.id
        WHERE c.library = $1
        GROUP BY c.id
        ORDER BY c.id
        "#,
        column(library)
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(DownloadClientRow::from).collect())
}

/// A download client of either library, as a tracked download names it.
pub async fn download_client(
    pool: &PgPool,
    id: i32,
) -> Result<Option<DownloadClientRow>, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.library, c.link_id, c.name, c.implementation, c.config_contract, c.settings, c.enable,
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

/// Adds a download client to the library with its tags in one
/// transaction: joining the link `link_id` (a copy of a client the other
/// library has), or a new one.
pub async fn insert_download_client(
    pool: &PgPool,
    library: Library,
    definition: &DownloadClientDefinition,
    link_id: Option<i32>,
) -> Result<i32, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let inserted = sqlx::query_scalar!(
        r#"
        INSERT INTO download_clients (name, implementation, config_contract, settings, enable,
                                      protocol, priority, remove_completed_downloads,
                                      remove_failed_downloads, library, link_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10,
                coalesce($11, nextval('download_client_links')::integer))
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
        column(library),
        link_id,
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::DOWNLOAD_CLIENT_NAME)
    })?;
    set_tags(&mut transaction, inserted, &definition.tags).await?;
    transaction.commit().await?;
    Ok(inserted)
}

/// Replaces a download client's definition; `false` if the library has
/// none with that id. Its linked copy gets the shared fields in the same
/// transaction (D130): name, enable, priority and the `shared_settings`
/// keys this copy has. A copy changed to another implementation leaves its
/// link.
/// Runs in a savepoint when the caller holds a transaction (a bulk edit's).
pub async fn update_download_client(
    connection: &mut PgConnection,
    library: Library,
    id: i32,
    definition: &DownloadClientDefinition,
    shared_settings: &[&str],
) -> Result<bool, SaveProviderError> {
    use sqlx::Connection;

    let mut transaction = connection.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE download_clients
        SET name = $2, implementation = $3, config_contract = $4, settings = $5, enable = $6,
            protocol = $7, priority = $8, remove_completed_downloads = $9,
            remove_failed_downloads = $10,
            link_id = CASE WHEN implementation = $3 THEN link_id
                           ELSE nextval('download_client_links')::integer END
        WHERE id = $1 AND library = $11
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
        column(library),
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::DOWNLOAD_CLIENT_NAME)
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
    // Only the settings this copy has: one it lacks (a row stored before
    // the setting existed, edited in bulk from what is stored) leaves the
    // other copies' as they are, as the indexers and connections do.
    let keys: Vec<String> = shared.keys().cloned().collect();
    sqlx::query!(
        r#"
        UPDATE download_clients o
        SET name = s.name, enable = s.enable, priority = s.priority,
            settings = (o.settings - $2::text[]) || $3::jsonb
        FROM download_clients s
        WHERE s.id = $1 AND o.link_id = s.link_id AND o.id <> s.id
        "#,
        id,
        &keys,
        Value::Object(shared),
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::DOWNLOAD_CLIENT_NAME)
    })?;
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

/// Deletes the library's download clients and, by cascade, their tracked
/// downloads; their linked copies stay. Returns how many existed.
pub async fn delete_download_clients(
    pool: &PgPool,
    library: Library,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!(
        "DELETE FROM download_clients WHERE id = ANY($1) AND library = $2",
        ids,
        column(library)
    )
    .execute(pool)
    .await?;
    Ok(deleted.rows_affected())
}

/// The names of the indexers that send their grabs to one of the
/// download clients `ids` (any library's), sorted: a delete is refused
/// while there are any, as the foreign key would otherwise unpin them
/// silently and their grabs go to another client (the audit's I7).
pub async fn indexers_naming_clients(
    pool: &PgPool,
    ids: &[i32],
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT name FROM indexers WHERE download_client_id = ANY($1) ORDER BY name, id",
        ids
    )
    .fetch_all(pool)
    .await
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

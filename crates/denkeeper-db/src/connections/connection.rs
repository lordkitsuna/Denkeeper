//! Connection rows with their tags, saved as upstream's provider
//! definitions are.

use denkeeper_profiles::Library;
use serde_json::{Map, Value};
use sqlx::{PgConnection, PgPool};

use crate::SaveProviderError;
use crate::constraint;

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
    /// Shared by the copies of one connection in the two libraries (D131).
    pub link_id: i32,
    pub definition: ConnectionDefinition,
}

fn column(library: Library) -> &'static str {
    match library {
        Library::Series => "series",
        Library::Movies => "movies",
        Library::Music => "music",
    }
}

struct Row {
    id: i32,
    link_id: i32,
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
            link_id: row.link_id,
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

/// Every connection of the library, by id.
pub async fn connections(
    pool: &PgPool,
    library: Library,
) -> Result<Vec<ConnectionRow>, sqlx::Error> {
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.link_id, c.name, c.implementation, c.config_contract, c.settings, c.events,
               c.include_health_warnings,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM connections c
        LEFT JOIN connection_tags t ON t.connection_id = c.id
        WHERE c.library = $1
        GROUP BY c.id
        ORDER BY c.id
        "#,
        column(library)
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(ConnectionRow::from).collect())
}

/// One connection of the library; `None` for an id of the other library's.
pub async fn connection(
    pool: &PgPool,
    library: Library,
    id: i32,
) -> Result<Option<ConnectionRow>, sqlx::Error> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT c.id, c.link_id, c.name, c.implementation, c.config_contract, c.settings, c.events,
               c.include_health_warnings,
               coalesce(array_agg(t.tag_id ORDER BY t.tag_id) FILTER (WHERE t.tag_id IS NOT NULL),
                        '{}') AS "tags!"
        FROM connections c
        LEFT JOIN connection_tags t ON t.connection_id = c.id
        WHERE c.id = $1 AND c.library = $2
        GROUP BY c.id
        "#,
        id,
        column(library)
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(ConnectionRow::from))
}

/// Adds a connection to the library with its tags in one transaction:
/// joining the link `link_id` (a copy of a connection the other library
/// has), or a new one.
pub async fn insert_connection(
    pool: &PgPool,
    library: Library,
    definition: &ConnectionDefinition,
    link_id: Option<i32>,
) -> Result<i32, SaveProviderError> {
    let mut transaction = pool.begin().await?;
    let inserted = sqlx::query_scalar!(
        r#"
        INSERT INTO connections (name, implementation, config_contract, settings, events,
                                 include_health_warnings, library, link_id)
        VALUES ($1, $2, $3, $4, $5, $6, $7, coalesce($8, nextval('connection_links')::integer))
        RETURNING id
        "#,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        &definition.events,
        definition.include_health_warnings,
        column(library),
        link_id,
    )
    .fetch_one(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::CONNECTION_NAME)
    })?;
    set_tags(&mut transaction, inserted, &definition.tags).await?;
    transaction.commit().await?;
    Ok(inserted)
}

/// Replaces a connection's definition; `false` if the library has none
/// with that id. Its linked copy gets the name and the `shared_settings`
/// keys in the same transaction (D131); events, health warnings and tags
/// stay per copy. A copy changed to another implementation leaves its
/// link.
/// Runs in a savepoint when the caller holds a transaction (a bulk edit's).
pub async fn update_connection(
    connection: &mut PgConnection,
    library: Library,
    id: i32,
    definition: &ConnectionDefinition,
    shared_settings: &[&str],
) -> Result<bool, SaveProviderError> {
    use sqlx::Connection;

    let mut transaction = connection.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE connections
        SET name = $2, implementation = $3, config_contract = $4, settings = $5, events = $6,
            include_health_warnings = $7,
            link_id = CASE WHEN implementation = $3 THEN link_id
                           ELSE nextval('connection_links')::integer END
        WHERE id = $1 AND library = $8
        "#,
        id,
        definition.name,
        definition.implementation,
        definition.config_contract,
        Value::Object(definition.settings.clone()),
        &definition.events,
        definition.include_health_warnings,
        column(library),
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::CONNECTION_NAME)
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
    // instance name in Telegram's title) leaves the others' as they are.
    let keys: Vec<String> = shared.keys().cloned().collect();
    sqlx::query!(
        r#"
        UPDATE connections o
        SET name = s.name, settings = (o.settings - $2::text[]) || $3::jsonb
        FROM connections s
        WHERE s.id = $1 AND o.link_id = s.link_id AND o.id <> s.id
        "#,
        id,
        &keys,
        Value::Object(shared),
    )
    .execute(&mut *transaction)
    .await
    .map_err(|error| {
        SaveProviderError::from_insert(error, &definition.name, constraint::CONNECTION_NAME)
    })?;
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

/// Deletes the library's connections; their linked copies stay. Returns
/// how many existed.
pub async fn delete_connections(
    pool: &PgPool,
    library: Library,
    ids: &[i32],
) -> Result<u64, sqlx::Error> {
    let deleted = sqlx::query!(
        "DELETE FROM connections WHERE id = ANY($1) AND library = $2",
        ids,
        column(library)
    )
    .execute(pool)
    .await?;
    Ok(deleted.rows_affected())
}

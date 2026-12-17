//! Custom filters (upstream's `CustomFilterService`; D110): saved filters
//! for the list pages, kept as the frontend sends them.

use serde_json::Value;
use sqlx::PgExecutor;

/// A saved filter. `filters` is a JSON array of `{key, value, type}`.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomFilterRow {
    pub id: i32,
    pub kind: String,
    pub label: String,
    pub filters: Value,
}

/// Every filter, by id.
pub async fn custom_filters(
    executor: impl PgExecutor<'_>,
) -> Result<Vec<CustomFilterRow>, sqlx::Error> {
    sqlx::query_as!(
        CustomFilterRow,
        r#"SELECT id, type AS kind, label, filters FROM custom_filters ORDER BY id"#
    )
    .fetch_all(executor)
    .await
}

pub async fn custom_filter(
    executor: impl PgExecutor<'_>,
    id: i32,
) -> Result<Option<CustomFilterRow>, sqlx::Error> {
    sqlx::query_as!(
        CustomFilterRow,
        r#"SELECT id, type AS kind, label, filters FROM custom_filters WHERE id = $1"#,
        id
    )
    .fetch_optional(executor)
    .await
}

/// Stores a new filter; its id. `filters` must be a JSON array (the
/// table's check).
pub async fn insert_custom_filter(
    executor: impl PgExecutor<'_>,
    kind: &str,
    label: &str,
    filters: &Value,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO custom_filters (type, label, filters) VALUES ($1, $2, $3) RETURNING id",
        kind,
        label,
        filters
    )
    .fetch_one(executor)
    .await
}

/// Replaces a filter; `false` when there is none with `id`.
pub async fn update_custom_filter(
    executor: impl PgExecutor<'_>,
    row: &CustomFilterRow,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE custom_filters SET type = $2, label = $3, filters = $4 WHERE id = $1",
        row.id,
        row.kind,
        row.label,
        row.filters
    )
    .execute(executor)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Deletes a filter; deleting one that isn't there is no error, as
/// upstream's repository.
pub async fn delete_custom_filter(
    executor: impl PgExecutor<'_>,
    id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM custom_filters WHERE id = $1", id)
        .execute(executor)
        .await?;
    Ok(())
}

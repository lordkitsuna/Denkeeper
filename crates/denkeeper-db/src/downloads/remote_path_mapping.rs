//! Remote path mappings (upstream's `RemotePathMappingRepository`; D41).

use sqlx::PgPool;

use crate::constraint;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePathMappingRow {
    pub id: i32,
    pub host: String,
    pub remote_path: String,
    pub local_path: String,
}

/// Why a save failed.
#[derive(Debug, thiserror::Error)]
pub enum SaveMappingError {
    /// Upstream's message for a host and remote path already mapped.
    #[error("RemotePath already configured.")]
    Duplicate,
    #[error(transparent)]
    Database(sqlx::Error),
}

impl From<sqlx::Error> for SaveMappingError {
    fn from(error: sqlx::Error) -> Self {
        if constraint::violates(&error, constraint::REMOTE_PATH_MAPPING) {
            Self::Duplicate
        } else {
            Self::Database(error)
        }
    }
}

/// Every mapping, by id.
pub async fn remote_path_mappings(pool: &PgPool) -> Result<Vec<RemotePathMappingRow>, sqlx::Error> {
    sqlx::query_as!(
        RemotePathMappingRow,
        "SELECT id, host, remote_path, local_path FROM remote_path_mappings ORDER BY id"
    )
    .fetch_all(pool)
    .await
}

pub async fn remote_path_mapping(
    pool: &PgPool,
    id: i32,
) -> Result<Option<RemotePathMappingRow>, sqlx::Error> {
    sqlx::query_as!(
        RemotePathMappingRow,
        "SELECT id, host, remote_path, local_path FROM remote_path_mappings WHERE id = $1",
        id
    )
    .fetch_optional(pool)
    .await
}

/// Adds a mapping; returns its id.
pub async fn insert_remote_path_mapping(
    pool: &PgPool,
    host: &str,
    remote_path: &str,
    local_path: &str,
) -> Result<i32, SaveMappingError> {
    Ok(sqlx::query_scalar!(
        "INSERT INTO remote_path_mappings (host, remote_path, local_path) VALUES ($1, $2, $3)
         RETURNING id",
        host,
        remote_path,
        local_path
    )
    .fetch_one(pool)
    .await?)
}

/// Replaces a mapping. `false` if there is none.
pub async fn update_remote_path_mapping(
    pool: &PgPool,
    row: &RemotePathMappingRow,
) -> Result<bool, SaveMappingError> {
    Ok(sqlx::query!(
        "UPDATE remote_path_mappings SET host = $2, remote_path = $3, local_path = $4
         WHERE id = $1",
        row.id,
        row.host,
        row.remote_path,
        row.local_path
    )
    .execute(pool)
    .await?
    .rows_affected()
        > 0)
}

/// True when it existed.
pub async fn delete_remote_path_mapping(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query!("DELETE FROM remote_path_mappings WHERE id = $1", id)
            .execute(pool)
            .await?
            .rows_affected()
            > 0,
    )
}

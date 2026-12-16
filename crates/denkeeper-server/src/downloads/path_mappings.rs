//! The stored remote path mappings as the download clients take them
//! (D41).

use denkeeper_db::downloads;
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::RemotePathMapping;

/// Every mapping.
///
/// # Errors
/// The database's.
pub async fn path_mappings(
    pool: &PgPool,
) -> Result<Vec<RemotePathMapping>, denkeeper_db::sqlx::Error> {
    Ok(downloads::remote_path_mappings(pool)
        .await?
        .into_iter()
        .map(|row| RemotePathMapping {
            host: row.host,
            remote_path: row.remote_path,
            local_path: row.local_path,
        })
        .collect())
}

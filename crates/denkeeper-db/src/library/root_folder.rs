//! Root folders: the folders series are kept in (D17).

use sqlx::PgPool;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootFolder {
    pub id: i32,
    /// Absolute, without a trailing `/`.
    pub path: String,
}

/// Why a root folder wasn't added.
#[derive(Debug, thiserror::Error)]
pub enum AddRootFolderError {
    #[error("root folder {0} already exists")]
    Exists(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Every root folder, by path.
pub async fn root_folders(pool: &PgPool) -> Result<Vec<RootFolder>, sqlx::Error> {
    sqlx::query_as!(
        RootFolder,
        "SELECT id, path FROM root_folders ORDER BY path, id"
    )
    .fetch_all(pool)
    .await
}

pub async fn root_folder(pool: &PgPool, id: i32) -> Result<Option<RootFolder>, sqlx::Error> {
    sqlx::query_as!(
        RootFolder,
        "SELECT id, path FROM root_folders WHERE id = $1",
        id
    )
    .fetch_optional(pool)
    .await
}

/// Adds a root folder. The unique path decides races between two adds, not a
/// check beforehand.
pub async fn insert_root_folder(
    pool: &PgPool,
    path: &str,
) -> Result<RootFolder, AddRootFolderError> {
    let inserted = sqlx::query_as!(
        RootFolder,
        "INSERT INTO root_folders (path) VALUES ($1) RETURNING id, path",
        path,
    )
    .fetch_one(pool)
    .await;
    match inserted {
        Ok(folder) => Ok(folder),
        Err(sqlx::Error::Database(error)) if error.is_unique_violation() => {
            Err(AddRootFolderError::Exists(path.to_owned()))
        }
        Err(error) => Err(error.into()),
    }
}

/// `false` if there was no such root folder. Series are untouched: they find
/// their root folder by path.
pub async fn delete_root_folder(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    let deleted = sqlx::query!("DELETE FROM root_folders WHERE id = $1", id)
        .execute(pool)
        .await?;
    Ok(deleted.rows_affected() > 0)
}

/// Every series folder, for telling series folders from unmapped ones.
pub async fn series_paths(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!("SELECT path FROM series ORDER BY path")
        .fetch_all(pool)
        .await
}

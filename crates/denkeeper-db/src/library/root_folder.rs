//! Root folders: the folders series (D17) or movies (D98) are kept in. A
//! folder holds one library; the plain functions are the shows', the
//! `movie_` ones the movies'.

use sqlx::PgPool;

use crate::constraint;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootFolder {
    pub id: i32,
    /// Absolute, without a trailing `/`.
    pub path: String,
}

/// Why a root folder wasn't added.
#[derive(Debug, thiserror::Error)]
pub enum AddRootFolderError {
    /// The path is a root folder already, of either library.
    #[error("root folder {0} already exists")]
    Exists(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

const SERIES: &str = "series";
const MOVIES: &str = "movies";

async fn folders_of(pool: &PgPool, library: &str) -> Result<Vec<RootFolder>, sqlx::Error> {
    sqlx::query_as!(
        RootFolder,
        "SELECT id, path FROM root_folders WHERE library = $1 ORDER BY path, id",
        library,
    )
    .fetch_all(pool)
    .await
}

async fn folder_of(
    pool: &PgPool,
    library: &str,
    id: i32,
) -> Result<Option<RootFolder>, sqlx::Error> {
    sqlx::query_as!(
        RootFolder,
        "SELECT id, path FROM root_folders WHERE id = $1 AND library = $2",
        id,
        library,
    )
    .fetch_optional(pool)
    .await
}

/// The unique path decides races between two adds, not a check beforehand.
async fn insert_of(
    pool: &PgPool,
    library: &str,
    path: &str,
) -> Result<RootFolder, AddRootFolderError> {
    let inserted = sqlx::query_as!(
        RootFolder,
        "INSERT INTO root_folders (path, library) VALUES ($1, $2) RETURNING id, path",
        path,
        library,
    )
    .fetch_one(pool)
    .await;
    match inserted {
        Ok(folder) => Ok(folder),
        Err(error) if constraint::violates(&error, constraint::ROOT_FOLDER_PATH) => {
            Err(AddRootFolderError::Exists(path.to_owned()))
        }
        Err(error) => Err(error.into()),
    }
}

async fn delete_of(pool: &PgPool, library: &str, id: i32) -> Result<bool, sqlx::Error> {
    let deleted = sqlx::query!(
        "DELETE FROM root_folders WHERE id = $1 AND library = $2",
        id,
        library,
    )
    .execute(pool)
    .await?;
    Ok(deleted.rows_affected() > 0)
}

/// Every series root folder, by path.
pub async fn root_folders(pool: &PgPool) -> Result<Vec<RootFolder>, sqlx::Error> {
    folders_of(pool, SERIES).await
}

pub async fn root_folder(pool: &PgPool, id: i32) -> Result<Option<RootFolder>, sqlx::Error> {
    folder_of(pool, SERIES, id).await
}

/// Adds a series root folder.
pub async fn insert_root_folder(
    pool: &PgPool,
    path: &str,
) -> Result<RootFolder, AddRootFolderError> {
    insert_of(pool, SERIES, path).await
}

/// `false` if there was no such series root folder. Series are untouched:
/// they find their root folder by path.
pub async fn delete_root_folder(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    delete_of(pool, SERIES, id).await
}

/// Every movie root folder, by path.
pub async fn movie_root_folders(pool: &PgPool) -> Result<Vec<RootFolder>, sqlx::Error> {
    folders_of(pool, MOVIES).await
}

pub async fn movie_root_folder(pool: &PgPool, id: i32) -> Result<Option<RootFolder>, sqlx::Error> {
    folder_of(pool, MOVIES, id).await
}

/// Adds a movie root folder.
pub async fn insert_movie_root_folder(
    pool: &PgPool,
    path: &str,
) -> Result<RootFolder, AddRootFolderError> {
    insert_of(pool, MOVIES, path).await
}

/// `false` if there was no such movie root folder. Movies are untouched.
pub async fn delete_movie_root_folder(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    delete_of(pool, MOVIES, id).await
}

/// Every series folder, for telling series folders from unmapped ones.
pub async fn series_paths(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!("SELECT path FROM series ORDER BY path")
        .fetch_all(pool)
        .await
}

/// Every series', movie's and artist's folder with its library
/// (`series`, `movies`, `music`) and id: where System > Recycle Bin puts
/// a file back (D191).
pub async fn item_folders(pool: &PgPool) -> Result<Vec<(String, i32, String)>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT 'series' AS "library!", id AS "id!", path AS "path!" FROM series
        UNION ALL SELECT 'movies', id, path FROM movies
        UNION ALL SELECT 'music', id, path FROM artists
        ORDER BY 3
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.library, row.id, row.path))
        .collect())
}

/// Every movie's id and folder: the path checks of an add read these
/// rather than every movie's whole row (D264).
pub async fn movie_folders(pool: &PgPool) -> Result<Vec<(i32, String)>, sqlx::Error> {
    Ok(sqlx::query!("SELECT id, path FROM movies ORDER BY id")
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|row| (row.id, row.path))
        .collect())
}

/// Every movie folder, for telling movie folders from unmapped ones.
pub async fn movie_paths(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!("SELECT path FROM movies ORDER BY path")
        .fetch_all(pool)
        .await
}

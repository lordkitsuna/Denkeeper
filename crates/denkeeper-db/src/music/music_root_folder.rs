//! Music root folders (D177): a `root_folders` row of the music library
//! with Lidarr's name and add defaults beside it, written together.

use sqlx::PgPool;

use crate::constraint;
use crate::library::AddRootFolderError;

/// A music root folder with its settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicRootFolder {
    pub id: i32,
    /// Absolute, without a trailing `/`.
    pub path: String,
    pub settings: MusicRootFolderSettings,
}

/// What a user sets on a music root folder (Lidarr's `RootFolder` without
/// the path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicRootFolderSettings {
    pub name: String,
    pub default_metadata_profile_id: i32,
    pub default_quality_profile_id: i32,
    /// API v1's `MonitorTypes` string.
    pub default_monitor_option: String,
    /// API v1's `NewItemMonitorTypes` string.
    pub default_new_item_monitor_option: String,
    pub default_tags: Vec<i32>,
}

/// Every music root folder, by path.
pub async fn music_root_folders(pool: &PgPool) -> Result<Vec<MusicRootFolder>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT r.id, r.path, m.name, m.default_metadata_profile_id,
               m.default_quality_profile_id, m.default_monitor_option,
               m.default_new_item_monitor_option,
               array(SELECT tag_id FROM music_root_folder_tags t
                     WHERE t.root_folder_id = r.id ORDER BY 1) AS "default_tags!"
        FROM root_folders r JOIN music_root_folders m ON m.root_folder_id = r.id
        WHERE r.library = 'music'
        ORDER BY r.path, r.id
        "#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| MusicRootFolder {
            id: row.id,
            path: row.path,
            settings: MusicRootFolderSettings {
                name: row.name,
                default_metadata_profile_id: row.default_metadata_profile_id,
                default_quality_profile_id: row.default_quality_profile_id,
                default_monitor_option: row.default_monitor_option,
                default_new_item_monitor_option: row.default_new_item_monitor_option,
                default_tags: row.default_tags,
            },
        })
        .collect())
}

pub async fn music_root_folder(
    pool: &PgPool,
    id: i32,
) -> Result<Option<MusicRootFolder>, sqlx::Error> {
    Ok(music_root_folders(pool)
        .await?
        .into_iter()
        .find(|folder| folder.id == id))
}

async fn write_tags(
    connection: &mut sqlx::PgConnection,
    id: i32,
    tags: &[i32],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM music_root_folder_tags WHERE root_folder_id = $1",
        id
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        "INSERT INTO music_root_folder_tags (root_folder_id, tag_id)
         SELECT $1, tag FROM unnest($2::int4[]) AS tag ON CONFLICT DO NOTHING",
        id,
        tags
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Adds a music root folder with its settings. The unique path decides
/// races; a path that is a root folder of any library is refused.
pub async fn insert_music_root_folder(
    pool: &PgPool,
    path: &str,
    settings: &MusicRootFolderSettings,
) -> Result<MusicRootFolder, AddRootFolderError> {
    let mut transaction = pool.begin().await?;
    let inserted = sqlx::query_scalar!(
        "INSERT INTO root_folders (path, library) VALUES ($1, 'music') RETURNING id",
        path
    )
    .fetch_one(&mut *transaction)
    .await;
    let id = match inserted {
        Ok(id) => id,
        Err(error) if constraint::violates(&error, constraint::ROOT_FOLDER_PATH) => {
            return Err(AddRootFolderError::Exists(path.to_owned()));
        }
        Err(error) => return Err(error.into()),
    };
    sqlx::query!(
        r#"
        INSERT INTO music_root_folders (root_folder_id, name, default_metadata_profile_id,
            default_quality_profile_id, default_monitor_option, default_new_item_monitor_option)
        VALUES ($1, $2, $3, $4, $5, $6)
        "#,
        id,
        settings.name,
        settings.default_metadata_profile_id,
        settings.default_quality_profile_id,
        settings.default_monitor_option,
        settings.default_new_item_monitor_option,
    )
    .execute(&mut *transaction)
    .await?;
    write_tags(&mut transaction, id, &settings.default_tags).await?;
    transaction.commit().await?;
    Ok(MusicRootFolder {
        id,
        path: path.to_owned(),
        settings: settings.clone(),
    })
}

/// Replaces a music root folder's settings; its path stays. False when
/// there is no such folder.
pub async fn update_music_root_folder(
    pool: &PgPool,
    id: i32,
    settings: &MusicRootFolderSettings,
) -> Result<bool, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query!(
        r#"
        UPDATE music_root_folders SET name = $2, default_metadata_profile_id = $3,
            default_quality_profile_id = $4, default_monitor_option = $5,
            default_new_item_monitor_option = $6
        WHERE root_folder_id = $1
        "#,
        id,
        settings.name,
        settings.default_metadata_profile_id,
        settings.default_quality_profile_id,
        settings.default_monitor_option,
        settings.default_new_item_monitor_option,
    )
    .execute(&mut *transaction)
    .await?
    .rows_affected();
    if updated == 0 {
        return Ok(false);
    }
    write_tags(&mut transaction, id, &settings.default_tags).await?;
    transaction.commit().await?;
    Ok(true)
}

/// False if there was no such music root folder. Artists are untouched:
/// they keep their paths.
pub async fn delete_music_root_folder(pool: &PgPool, id: i32) -> Result<bool, sqlx::Error> {
    let deleted = sqlx::query!(
        "DELETE FROM root_folders WHERE id = $1 AND library = 'music'",
        id
    )
    .execute(pool)
    .await?;
    Ok(deleted.rows_affected() > 0)
}

/// Every artist folder.
pub async fn artist_paths(pool: &PgPool) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!("SELECT path FROM artists ORDER BY path")
        .fetch_all(pool)
        .await
}

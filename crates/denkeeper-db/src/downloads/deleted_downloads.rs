//! A deleted item's downloads (D188): read before the item goes, removed
//! from the client by the cleanup's removal when the setting allows.

use sqlx::{PgExecutor, PgPool};

/// Whether deleting a series, movie or artist removes its downloads.
pub async fn remove_deleted_downloads<'e>(
    executor: impl PgExecutor<'e>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!("SELECT remove_deleted_downloads FROM download_client_config WHERE id = 1")
        .fetch_one(executor)
        .await
}

pub async fn save_remove_deleted_downloads(pool: &PgPool, remove: bool) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE download_client_config SET remove_deleted_downloads = $1 WHERE id = 1",
        remove
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The client ids of the downloads still in a client that belong to the
/// series, movie or artist `id` (`library`: `series`, `movies` or
/// `music`), sorted; read before the item is deleted, which clears the
/// link.
pub async fn item_download_ids<'e>(
    executor: impl PgExecutor<'e>,
    library: &str,
    id: i32,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT DISTINCT download_id AS "download_id!" FROM tracked_downloads
        WHERE gone_at IS NULL
          AND CASE $1::text WHEN 'series' THEN series_id = $2
                            WHEN 'movies' THEN movie_id = $2
                            WHEN 'music' THEN artist_id = $2
                            ELSE false END
        ORDER BY 1
        "#,
        library,
        id,
    )
    .fetch_all(executor)
    .await
}

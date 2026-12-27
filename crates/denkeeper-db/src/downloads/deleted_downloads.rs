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

/// A download still in a client: the tracking client's row and its id
/// there (D192: an id alone may name another client's download).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDownload {
    pub client_id: i32,
    pub download_id: String,
}

/// The downloads still in a client that Denkeeper grabbed for the series,
/// movie or artist `id` (`library` as [`item_download_ids`]), with the
/// client that tracks each, sorted by client then id. Grabbed is the
/// row's grab time, or a grab of the item in its library's history under
/// that download id (a lost download not yet read back, D205): a download
/// the poll only matched to the item by its title is someone else's, and
/// deleting the item never removes it (D188).
pub async fn item_downloads<'e>(
    executor: impl PgExecutor<'e>,
    library: &str,
    id: i32,
) -> Result<Vec<ItemDownload>, sqlx::Error> {
    sqlx::query_as!(
        ItemDownload,
        r#"
        SELECT DISTINCT t.download_client_id AS "client_id!", t.download_id AS "download_id!"
        FROM tracked_downloads t
        WHERE t.gone_at IS NULL
          AND CASE $1::text WHEN 'series' THEN t.series_id = $2
                            WHEN 'movies' THEN t.movie_id = $2
                            WHEN 'music' THEN t.artist_id = $2
                            ELSE false END
          AND (t.added IS NOT NULL
               OR CASE $1::text
                      WHEN 'series' THEN EXISTS (
                          SELECT 1 FROM history h
                          WHERE h.download_id = t.download_id AND h.series_id = $2
                            AND h.event_type = 'grabbed')
                      WHEN 'movies' THEN EXISTS (
                          SELECT 1 FROM movie_history h
                          WHERE h.download_id = t.download_id AND h.movie_id = $2
                            AND h.event_type = 'grabbed')
                      WHEN 'music' THEN EXISTS (
                          SELECT 1 FROM music_history h
                          WHERE h.download_id = t.download_id AND h.artist_id = $2
                            AND h.event_type = 'grabbed')
                      ELSE false
                  END)
        ORDER BY 1, 2
        "#,
        library,
        id,
    )
    .fetch_all(executor)
    .await
}

/// The full paths of the series', movie's or artist's files, extra
/// versions' (D186) included (as `library_file_paths` builds them), read
/// before it is deleted: files it keeps still protect the downloads
/// hardlinked to them (D192).
pub async fn item_file_paths<'e>(
    executor: impl PgExecutor<'e>,
    library: &str,
    id: i32,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT rtrim(s.path, '/') || '/' || f.relative_path AS "path!"
        FROM episode_files f JOIN series s ON s.id = f.series_id
        WHERE $1::text = 'series' AND s.id = $2
        UNION ALL
        SELECT rtrim(m.path, '/') || '/' || f.relative_path
        FROM movie_files f JOIN movies m ON m.id = f.movie_id
        WHERE $1::text = 'movies' AND m.id = $2
        UNION ALL
        SELECT rtrim(s.path, '/') || '/' || f.relative_path
        FROM episode_version_files f JOIN series s ON s.id = f.series_id
        WHERE $1::text = 'series' AND s.id = $2
        UNION ALL
        SELECT rtrim(m.path, '/') || '/' || f.relative_path
        FROM movie_version_files f JOIN movies m ON m.id = f.movie_id
        WHERE $1::text = 'movies' AND m.id = $2
        UNION ALL
        SELECT f.path
        FROM track_files f
        JOIN albums al ON al.id = f.album_id
        JOIN artists a ON a.artist_metadata_id = al.artist_metadata_id
        WHERE $1::text = 'music' AND a.id = $2
        "#,
        library,
        id,
    )
    .fetch_all(executor)
    .await
}

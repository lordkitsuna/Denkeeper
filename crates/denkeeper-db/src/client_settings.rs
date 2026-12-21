//! The indexer and download client options (upstream's `ConfigService`
//! values behind `/api/v5/settings/indexer` and `/settings/downloadclient`;
//! D53), one row each; and the media management options (D54), kept as
//! the API's JSON.

use sqlx::PgPool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexerSettings {
    /// Minutes a usenet release must be old; 0 for none.
    pub minimum_age: i32,
    /// Days of usenet retention; 0 for no limit.
    pub retention: i32,
    /// MB; 0 for no limit.
    pub maximum_size: i32,
    /// Minutes between RSS syncs; 0 turns them off.
    pub rss_sync_interval: i32,
}

impl Default for IndexerSettings {
    /// Upstream's defaults, as the migration seeds them.
    fn default() -> Self {
        Self {
            minimum_age: 0,
            retention: 0,
            maximum_size: 0,
            rss_sync_interval: 15,
        }
    }
}

pub async fn indexer_settings(pool: &PgPool) -> Result<IndexerSettings, sqlx::Error> {
    sqlx::query_as!(
        IndexerSettings,
        "SELECT minimum_age, retention, maximum_size, rss_sync_interval FROM indexer_config WHERE id = 1"
    )
    .fetch_one(pool)
    .await
}

pub async fn save_indexer_settings(
    pool: &PgPool,
    settings: &IndexerSettings,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE indexer_config
        SET minimum_age = $1, retention = $2, maximum_size = $3, rss_sync_interval = $4
        WHERE id = 1
        "#,
        settings.minimum_age,
        settings.retention,
        settings.maximum_size,
        settings.rss_sync_interval,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Radarr's own indexer options (`/api/v3/config/indexer`; D134), kept on
/// the same row as the shared ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovieIndexerSettings {
    /// Days after the minimum availability; may be negative, as Radarr.
    pub availability_delay: i32,
    pub prefer_indexer_flags: bool,
    pub allow_hardcoded_subs: bool,
    /// Comma-separated subtitle tags allowed despite hardcoded subs.
    pub whitelisted_hardcoded_subs: String,
}

pub async fn movie_indexer_settings(pool: &PgPool) -> Result<MovieIndexerSettings, sqlx::Error> {
    sqlx::query_as!(
        MovieIndexerSettings,
        r#"
        SELECT availability_delay, prefer_indexer_flags, allow_hardcoded_subs,
               whitelisted_hardcoded_subs
        FROM indexer_config WHERE id = 1
        "#
    )
    .fetch_one(pool)
    .await
}

/// Saves the shared options and Radarr's own together.
pub async fn save_movie_indexer_settings(
    pool: &PgPool,
    shared: &IndexerSettings,
    movies: &MovieIndexerSettings,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE indexer_config
        SET minimum_age = $1, retention = $2, maximum_size = $3, rss_sync_interval = $4,
            availability_delay = $5, prefer_indexer_flags = $6, allow_hardcoded_subs = $7,
            whitelisted_hardcoded_subs = $8
        WHERE id = 1
        "#,
        shared.minimum_age,
        shared.retention,
        shared.maximum_size,
        shared.rss_sync_interval,
        movies.availability_delay,
        movies.prefer_indexer_flags,
        movies.allow_hardcoded_subs,
        movies.whitelisted_hardcoded_subs,
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadClientSettings {
    /// `|`-separated names of folders a client is still writing.
    pub download_client_working_folders: String,
    /// Imports finished downloads on their own (upstream's CDH).
    pub enable_completed_download_handling: bool,
    pub auto_redownload_failed: bool,
    pub auto_redownload_failed_from_interactive_search: bool,
}

pub async fn download_client_settings(
    pool: &PgPool,
) -> Result<DownloadClientSettings, sqlx::Error> {
    sqlx::query_as!(
        DownloadClientSettings,
        r#"
        SELECT download_client_working_folders, enable_completed_download_handling,
               auto_redownload_failed, auto_redownload_failed_from_interactive_search
        FROM download_client_config WHERE id = 1
        "#
    )
    .fetch_one(pool)
    .await
}

pub async fn save_download_client_settings(
    pool: &PgPool,
    settings: &DownloadClientSettings,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE download_client_config
        SET download_client_working_folders = $1, enable_completed_download_handling = $2,
            auto_redownload_failed = $3, auto_redownload_failed_from_interactive_search = $4
        WHERE id = 1
        "#,
        settings.download_client_working_folders,
        settings.enable_completed_download_handling,
        settings.auto_redownload_failed,
        settings.auto_redownload_failed_from_interactive_search,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The stored media management options (camelCase JSON; missing keys are
/// upstream's defaults, filled by the caller).
pub async fn media_management_settings(
    executor: impl sqlx::PgExecutor<'_>,
) -> Result<serde_json::Value, sqlx::Error> {
    sqlx::query_scalar!("SELECT settings FROM media_management_config WHERE id = 1")
        .fetch_one(executor)
        .await
}

/// Saves the keys `settings` names; others stored (the movies' own,
/// D171) are kept.
pub async fn save_media_management_settings(
    pool: &PgPool,
    settings: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE media_management_config SET settings = settings || $1 WHERE id = 1",
        settings
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The stored UI options (camelCase JSON over upstream's defaults; D55).
pub async fn ui_settings(pool: &PgPool) -> Result<serde_json::Value, sqlx::Error> {
    sqlx::query_scalar!("SELECT settings FROM ui_config WHERE id = 1")
        .fetch_one(pool)
        .await
}

/// Saves the keys `settings` names; others stored are kept (D171).
pub async fn save_ui_settings(
    pool: &PgPool,
    settings: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE ui_config SET settings = settings || $1 WHERE id = 1",
        settings
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The stored general settings that the config file and sign-in settings
/// don't hold (camelCase JSON; D56).
pub async fn general_settings(pool: &PgPool) -> Result<serde_json::Value, sqlx::Error> {
    sqlx::query_scalar!("SELECT settings FROM general_config WHERE id = 1")
        .fetch_one(pool)
        .await
}

/// Saves the keys `settings` names; others stored are kept (D171).
pub async fn save_general_settings(
    pool: &PgPool,
    settings: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE general_config SET settings = settings || $1 WHERE id = 1",
        settings
    )
    .execute(pool)
    .await?;
    Ok(())
}

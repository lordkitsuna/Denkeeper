//! What the import list sync keeps (D47): each list's items from its last
//! good fetch (upstream's `ImportListItemService`), its status and
//! back-off (upstream's `ImportListStatusService`) and the clean library
//! settings.

use chrono::{DateTime, Utc};
use sqlx::{Connection, PgPool};

use crate::indexers::{Failure, IndexerStatus};

/// An item as stored: the ids a list gave (0 or `None` when it gave none).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredItem {
    pub import_list_id: i32,
    pub title: String,
    pub year: i32,
    pub tvdb_id: i32,
    pub tmdb_id: i32,
    pub imdb_id: Option<String>,
    /// When TMDB last knew no series for it.
    pub tmdb_lookup_failed_at: Option<DateTime<Utc>>,
}

impl StoredItem {
    /// Upstream's `FindItem`: the same series by any id both have.
    #[must_use]
    pub fn same_series(&self, other: &Self) -> bool {
        (self.tvdb_id > 0 && self.tvdb_id == other.tvdb_id)
            || (self.tmdb_id > 0 && self.tmdb_id == other.tmdb_id)
            || self
                .imdb_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty() && other.imdb_id.as_deref() == Some(id))
    }
}

/// Every stored item, or those of `lists` when given.
pub async fn list_items(
    pool: &PgPool,
    lists: Option<&[i32]>,
) -> Result<Vec<StoredItem>, sqlx::Error> {
    sqlx::query_as!(
        StoredItem,
        r#"
        SELECT import_list_id, title, year, tvdb_id, tmdb_id, imdb_id, tmdb_lookup_failed_at
        FROM import_list_items
        WHERE $1::int4[] IS NULL OR import_list_id = ANY($1)
        ORDER BY id
        "#,
        lists as Option<&[i32]>,
    )
    .fetch_all(pool)
    .await
}

/// Upstream's `SyncSeriesForList`: the list's items become `items`, each
/// keeping the TMDB match (or miss) stored for the same series before.
/// Returns the items as stored and how many stored items matched none of
/// them (removed from the list).
pub async fn replace_list_items(
    pool: &PgPool,
    list_id: i32,
    items: &[StoredItem],
) -> Result<(Vec<StoredItem>, usize), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let existing = sqlx::query_as!(
        StoredItem,
        r#"
        SELECT import_list_id, title, year, tvdb_id, tmdb_id, imdb_id, tmdb_lookup_failed_at
        FROM import_list_items
        WHERE import_list_id = $1 FOR UPDATE
        "#,
        list_id
    )
    .fetch_all(&mut *transaction)
    .await?;
    let removed = existing
        .iter()
        .filter(|old| !items.iter().any(|new| new.same_series(old)))
        .count();
    let stored: Vec<StoredItem> = items
        .iter()
        .map(|new| {
            let mut item = new.clone();
            if let Some(old) = existing.iter().find(|old| old.same_series(new)) {
                if item.tmdb_id <= 0 {
                    item.tmdb_id = old.tmdb_id;
                }
                if item.tmdb_id <= 0 {
                    item.tmdb_lookup_failed_at = old.tmdb_lookup_failed_at;
                }
            }
            item
        })
        .collect();
    sqlx::query!(
        "DELETE FROM import_list_items WHERE import_list_id = $1",
        list_id
    )
    .execute(&mut *transaction)
    .await?;
    let titles: Vec<String> = stored.iter().map(|item| item.title.clone()).collect();
    let years: Vec<i32> = stored.iter().map(|item| item.year).collect();
    let tvdb: Vec<i32> = stored.iter().map(|item| item.tvdb_id).collect();
    let tmdb: Vec<i32> = stored.iter().map(|item| item.tmdb_id).collect();
    let imdb: Vec<Option<String>> = stored.iter().map(|item| item.imdb_id.clone()).collect();
    let failed: Vec<Option<DateTime<Utc>>> = stored
        .iter()
        .map(|item| item.tmdb_lookup_failed_at)
        .collect();
    sqlx::query!(
        r#"
        INSERT INTO import_list_items (import_list_id, title, year, tvdb_id, tmdb_id, imdb_id,
                                       tmdb_lookup_failed_at)
        SELECT $1, * FROM unnest($2::text[], $3::int4[], $4::int4[], $5::int4[], $6::text[],
                                 $7::timestamptz[])
        "#,
        list_id,
        &titles,
        &years,
        &tvdb,
        &tmdb,
        &imdb as &[Option<String>],
        &failed as &[Option<DateTime<Utc>>],
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok((stored, removed))
}

/// Records the TMDB id the sync matched an item to on every list holding
/// it (by its TVDB or IMDb id), so the tag sync and the clean library find the series even
/// before its refresh stores its other ids. Upstream's items carry the ids
/// its lookups mapped; Denkeeper's series only know their TMDB id at first.
pub async fn set_item_tmdb_id(
    pool: &PgPool,
    tvdb_id: i32,
    imdb_id: Option<&str>,
    tmdb_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE import_list_items SET tmdb_id = $3, tmdb_lookup_failed_at = NULL
        WHERE tmdb_id = 0
          AND (($1 > 0 AND tvdb_id = $1) OR ($2::text IS NOT NULL AND imdb_id = $2))
        "#,
        tvdb_id,
        imdb_id,
        tmdb_id,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Records that TMDB knew no series for the item (by its TVDB or IMDb
/// id) on every list holding it.
pub async fn set_item_lookup_failed(
    pool: &PgPool,
    tvdb_id: i32,
    imdb_id: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE import_list_items SET tmdb_lookup_failed_at = now()
        WHERE tmdb_id = 0
          AND (($1 > 0 AND tvdb_id = $1) OR ($2::text IS NOT NULL AND imdb_id = $2))
        "#,
        tvdb_id,
        imdb_id,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A list's status; the default for a list never synced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListStatus {
    pub import_list_id: i32,
    pub initial_failure: Option<DateTime<Utc>>,
    pub most_recent_failure: Option<DateTime<Utc>>,
    pub escalation_level: i32,
    pub disabled_till: Option<DateTime<Utc>>,
    pub last_info_sync: Option<DateTime<Utc>>,
    pub has_removed_item_since_last_clean: bool,
}

impl ListStatus {
    /// The back-off part, as indexers keep it (the arithmetic is shared).
    pub(crate) fn back_off(&self) -> IndexerStatus {
        IndexerStatus {
            indexer_id: self.import_list_id,
            initial_failure: self.initial_failure,
            most_recent_failure: self.most_recent_failure,
            escalation_level: self.escalation_level,
            disabled_till: self.disabled_till,
            last_failure: None,
        }
    }

    pub(crate) fn with_back_off(&self, back_off: &IndexerStatus) -> Self {
        Self {
            initial_failure: back_off.initial_failure,
            most_recent_failure: back_off.most_recent_failure,
            escalation_level: back_off.escalation_level,
            disabled_till: back_off.disabled_till,
            ..self.clone()
        }
    }

    /// Not backing off now.
    #[must_use]
    pub fn available(&self, now: DateTime<Utc>) -> bool {
        self.back_off().available(now)
    }

    /// Upstream's `HasSyncedSuccessfully`: synced once and not failing.
    #[must_use]
    pub fn synced(&self) -> bool {
        self.disabled_till.is_none() && self.last_info_sync.is_some()
    }
}

pub async fn list_statuses(pool: &PgPool) -> Result<Vec<ListStatus>, sqlx::Error> {
    sqlx::query_as!(
        ListStatus,
        r#"
        SELECT import_list_id, initial_failure, most_recent_failure, escalation_level,
               disabled_till, last_info_sync, has_removed_item_since_last_clean
        FROM import_list_status ORDER BY import_list_id
        "#
    )
    .fetch_all(pool)
    .await
}

/// Applies `change` under a lock on the list's row; nothing for a list
/// that no longer exists.
async fn change_status(
    pool: &PgPool,
    list_id: i32,
    change: impl FnOnce(&ListStatus) -> ListStatus,
) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM import_lists WHERE id = $1 FOR UPDATE) AS "exists!""#,
        list_id
    )
    .fetch_one(&mut *transaction)
    .await?;
    if !exists {
        return Ok(());
    }
    let current = sqlx::query_as!(
        ListStatus,
        r#"
        SELECT import_list_id, initial_failure, most_recent_failure, escalation_level,
               disabled_till, last_info_sync, has_removed_item_since_last_clean
        FROM import_list_status WHERE import_list_id = $1
        "#,
        list_id
    )
    .fetch_optional(&mut *transaction)
    .await?
    .unwrap_or(ListStatus {
        import_list_id: list_id,
        ..ListStatus::default()
    });
    let next = change(&current);
    sqlx::query!(
        r#"
        INSERT INTO import_list_status (import_list_id, initial_failure, most_recent_failure,
                                        escalation_level, disabled_till, last_info_sync,
                                        has_removed_item_since_last_clean)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        ON CONFLICT (import_list_id) DO UPDATE
        SET initial_failure = EXCLUDED.initial_failure,
            most_recent_failure = EXCLUDED.most_recent_failure,
            escalation_level = EXCLUDED.escalation_level,
            disabled_till = EXCLUDED.disabled_till,
            last_info_sync = EXCLUDED.last_info_sync,
            has_removed_item_since_last_clean = EXCLUDED.has_removed_item_since_last_clean
        "#,
        list_id,
        next.initial_failure,
        next.most_recent_failure,
        next.escalation_level,
        next.disabled_till,
        next.last_info_sync,
        next.has_removed_item_since_last_clean,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}

/// A failed fetch: the list backs off.
pub async fn record_list_failure(
    pool: &PgPool,
    list_id: i32,
    failure: Failure,
) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    change_status(pool, list_id, |status| {
        status.with_back_off(&status.back_off().after_failure(now, failure))
    })
    .await
}

/// A good fetch: upstream's `RecordSuccess` and `UpdateListSyncStatus`.
pub async fn record_list_synced(
    pool: &PgPool,
    list_id: i32,
    removed_items: bool,
) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    change_status(pool, list_id, |status| {
        let mut next = status.with_back_off(&status.back_off().after_success());
        next.last_info_sync = Some(now);
        next.has_removed_item_since_last_clean |= removed_items;
        next
    })
    .await
}

/// Upstream's `MarkListsAsCleaned`.
pub async fn mark_lists_cleaned(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query!("UPDATE import_list_status SET has_removed_item_since_last_clean = false")
        .execute(pool)
        .await?;
    Ok(())
}

/// The clean library settings (upstream's `ListSyncLevel`, `ListSyncTag`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListSyncConfig {
    /// `disabled`, `logOnly`, `keepAndUnmonitor` or `keepAndTag`.
    pub list_sync_level: String,
    pub list_sync_tag: Option<i32>,
}

pub async fn list_sync_config(pool: &PgPool) -> Result<ListSyncConfig, sqlx::Error> {
    sqlx::query_as!(
        ListSyncConfig,
        "SELECT list_sync_level, list_sync_tag FROM import_list_config WHERE id = 1"
    )
    .fetch_one(pool)
    .await
}

pub async fn save_list_sync_config(
    pool: &PgPool,
    config: &ListSyncConfig,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE import_list_config SET list_sync_level = $1, list_sync_tag = $2 WHERE id = 1",
        config.list_sync_level,
        config.list_sync_tag,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A library series as the sync sees it: its ids, tags and monitoring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibrarySeries {
    pub id: i32,
    pub title: String,
    pub monitored: bool,
    pub tags: Vec<i32>,
    pub tvdb_id: Option<i32>,
    pub tmdb_id: Option<i32>,
    pub imdb_id: Option<String>,
}

/// Every series, by id.
pub async fn library_series(pool: &PgPool) -> Result<Vec<LibrarySeries>, sqlx::Error> {
    sqlx::query_as!(
        LibrarySeries,
        r#"
        SELECT s.id, s.title, s.monitored,
               coalesce((SELECT array_agg(tag_id ORDER BY tag_id) FROM series_tags
                         WHERE series_id = s.id), '{}') AS "tags!",
               (SELECT CASE WHEN external_id ~ '^[0-9]{1,9}$' THEN external_id::int4 END
                FROM series_external_ids WHERE series_id = s.id AND provider = 'tvdb') AS tvdb_id,
               (SELECT CASE WHEN external_id ~ '^[0-9]{1,9}$' THEN external_id::int4 END
                FROM series_external_ids WHERE series_id = s.id AND provider = 'tmdb') AS tmdb_id,
               (SELECT external_id FROM series_external_ids
                WHERE series_id = s.id AND provider = 'imdb') AS imdb_id
        FROM series s ORDER BY s.id
        "#
    )
    .fetch_all(pool)
    .await
}

/// Adds tags a series lacks; `true` if any was added.
pub async fn add_series_tags(
    pool: &PgPool,
    series_id: i32,
    tags: &[i32],
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        r#"
        INSERT INTO series_tags (series_id, tag_id)
        SELECT $1, tag FROM unnest($2::int4[]) AS tag
        WHERE EXISTS (SELECT 1 FROM series WHERE id = $1)
        ON CONFLICT DO NOTHING
        "#,
        series_id,
        tags,
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn remove_series_tags(
    pool: &PgPool,
    series_id: i32,
    tags: &[i32],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM series_tags WHERE series_id = $1 AND tag_id = ANY($2)",
        series_id,
        tags,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The clean library's "keep and unmonitor".
pub async fn unmonitor_series(pool: &PgPool, series_id: i32) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE series SET monitored = false WHERE id = $1",
        series_id
    )
    .execute(pool)
    .await?;
    Ok(())
}

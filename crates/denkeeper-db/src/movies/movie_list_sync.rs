//! What the movie list sync keeps (D161): each list's movies from its last
//! good fetch (Radarr's `ImportListMovieService`) and its status and
//! back-off (Radarr's `ImportListStatusService`), as the shows' lists
//! keep theirs (D47).

use chrono::{DateTime, Utc};
use sqlx::{Connection, PgPool};

use crate::import_lists::ListStatus;
use crate::indexers::Failure;

/// A list's movie as stored: what the list gave, and its TMDB match (0
/// when there is none).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovieListItemRow {
    pub import_list_id: i32,
    pub title: String,
    /// 0 when the list gave none.
    pub year: i32,
    pub imdb_id: Option<String>,
    pub tmdb_id: i32,
    /// When TMDB last knew no movie for it.
    pub tmdb_lookup_failed_at: Option<DateTime<Utc>>,
}

/// Every stored movie, or those of `lists` when given, in the lists'
/// order.
pub async fn movie_list_items(
    pool: &PgPool,
    lists: Option<&[i32]>,
) -> Result<Vec<MovieListItemRow>, sqlx::Error> {
    sqlx::query_as!(
        MovieListItemRow,
        r#"
        SELECT import_list_id, title, year, imdb_id, tmdb_id, tmdb_lookup_failed_at
        FROM movie_import_list_items
        WHERE $1::int4[] IS NULL OR import_list_id = ANY($1)
        ORDER BY id
        "#,
        lists as Option<&[i32]>,
    )
    .fetch_all(pool)
    .await
}

/// Radarr's `SyncMoviesForList`: the list's movies become `items`.
pub async fn replace_movie_list_items(
    pool: &PgPool,
    list_id: i32,
    items: &[MovieListItemRow],
) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    sqlx::query!(
        "DELETE FROM movie_import_list_items WHERE import_list_id = $1",
        list_id
    )
    .execute(&mut *transaction)
    .await?;
    let titles: Vec<String> = items.iter().map(|item| item.title.clone()).collect();
    let years: Vec<i32> = items.iter().map(|item| item.year).collect();
    let imdb: Vec<Option<String>> = items.iter().map(|item| item.imdb_id.clone()).collect();
    let tmdb: Vec<i32> = items.iter().map(|item| item.tmdb_id.max(0)).collect();
    let failed: Vec<Option<DateTime<Utc>>> = items
        .iter()
        .map(|item| item.tmdb_lookup_failed_at)
        .collect();
    sqlx::query!(
        r#"
        INSERT INTO movie_import_list_items (import_list_id, title, year, imdb_id, tmdb_id,
                                             tmdb_lookup_failed_at)
        SELECT $1, * FROM unnest($2::text[], $3::int4[], $4::text[], $5::int4[],
                                 $6::timestamptz[])
        "#,
        list_id,
        &titles,
        &years,
        &imdb as &[Option<String>],
        &tmdb,
        &failed as &[Option<DateTime<Utc>>],
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}

/// Every movie list's status (`has_removed_item_since_last_clean` is
/// always false: Radarr's clean library has no such rule).
pub async fn movie_list_statuses(pool: &PgPool) -> Result<Vec<ListStatus>, sqlx::Error> {
    sqlx::query_as!(
        ListStatus,
        r#"
        SELECT import_list_id, initial_failure, most_recent_failure, escalation_level,
               disabled_till, last_info_sync, false AS "has_removed_item_since_last_clean!"
        FROM movie_import_list_status ORDER BY import_list_id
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
        r#"SELECT EXISTS (SELECT 1 FROM movie_import_lists WHERE id = $1 FOR UPDATE) AS "exists!""#,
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
               disabled_till, last_info_sync, false AS "has_removed_item_since_last_clean!"
        FROM movie_import_list_status WHERE import_list_id = $1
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
        INSERT INTO movie_import_list_status (import_list_id, initial_failure,
                                              most_recent_failure, escalation_level,
                                              disabled_till, last_info_sync)
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT (import_list_id) DO UPDATE
        SET initial_failure = EXCLUDED.initial_failure,
            most_recent_failure = EXCLUDED.most_recent_failure,
            escalation_level = EXCLUDED.escalation_level,
            disabled_till = EXCLUDED.disabled_till,
            last_info_sync = EXCLUDED.last_info_sync
        "#,
        list_id,
        next.initial_failure,
        next.most_recent_failure,
        next.escalation_level,
        next.disabled_till,
        next.last_info_sync,
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}

/// A failed fetch: the list backs off.
pub async fn record_movie_list_failure(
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

/// A good fetch: Radarr's `RecordSuccess` and `UpdateListSyncStatus`.
pub async fn record_movie_list_synced(pool: &PgPool, list_id: i32) -> Result<(), sqlx::Error> {
    let now = Utc::now();
    change_status(pool, list_id, |status| {
        let mut next = status.with_back_off(&status.back_off().after_success());
        next.last_info_sync = Some(now);
        next
    })
    .await
}

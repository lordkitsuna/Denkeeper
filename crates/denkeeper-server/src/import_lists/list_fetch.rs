//! Fetching the lists (upstream's `FetchAndParseImportListService`): each
//! list due for a refresh is asked for its items; a good answer replaces
//! its stored items, a failure makes it back off.

use chrono::{Duration, Utc};
use denkeeper_db::import_lists::{self, ImportListRow, ListStatus, StoredItem};
use denkeeper_db::indexers::Failure;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_importlists::{ImportList, ImportListError, ImportListItem};

/// An item, the list it came from and what the sync stored for it.
#[derive(Debug, Clone)]
pub struct ListedItem {
    pub import_list_id: i32,
    pub item: ImportListItem,
    /// The item as stored, with a TMDB match or miss kept from earlier
    /// fetches of the same series.
    pub stored: StoredItem,
}

/// Which lists a fetch asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// Every list whose minimum refresh interval has passed.
    ByInterval,
    /// The lists given, now.
    Now,
}

fn stored(list_id: i32, item: &ImportListItem) -> StoredItem {
    StoredItem {
        import_list_id: list_id,
        title: item.title.clone(),
        year: item.year,
        tvdb_id: item.tvdb_id.max(0),
        tmdb_id: item.tmdb_id.max(0),
        imdb_id: item.imdb_id.clone().filter(|id| !id.trim().is_empty()),
        tmdb_lookup_failed_at: None,
    }
}

/// How a failed fetch counts: a request limit rests an hour at least, as
/// for indexers.
pub(crate) fn failure(error: &ImportListError) -> Failure {
    let limited = matches!(error, ImportListError::Status { status: 429, .. });
    Failure {
        minimum_back_off: if limited {
            Duration::hours(1)
        } else {
            Duration::zero()
        },
        escalate: !matches!(error, ImportListError::Http(_)),
        startup_grace: crate::search::indexer_health::in_startup_grace(Utc::now()),
    }
}

/// Whether the list is asked now: not backing off, and (by interval) its
/// minimum refresh interval passed since its last good fetch.
fn is_due(row: &ImportListRow, status: Option<&ListStatus>, due: Due) -> bool {
    let now = Utc::now();
    let Some(status) = status else {
        return true;
    };
    if !status.available(now) {
        tracing::debug!(list = %row.definition.name, "import list is backing off");
        return false;
    }
    if due == Due::Now {
        return true;
    }
    let minutes = denkeeper_importlists::find_implementation(&row.definition.implementation)
        .map_or(0, |implementation| implementation.min_refresh_minutes);
    status
        .last_info_sync
        .is_none_or(|last| last + Duration::minutes(minutes) <= now)
}

/// Fetches the lists that are due; returns their items. The same series
/// on two lists comes back once per list, so each list's options and tags
/// apply (upstream keeps only the first); within one list it comes once.
///
/// # Errors
/// The database's.
pub async fn fetch(
    pool: &PgPool,
    lists: &[ImportListRow],
    due: Due,
) -> Result<Vec<ListedItem>, sqlx::Error> {
    let statuses = import_lists::list_statuses(pool).await?;
    let mut found: Vec<ListedItem> = Vec::new();
    for row in lists {
        let status = statuses
            .iter()
            .find(|status| status.import_list_id == row.id);
        if !is_due(row, status, due) {
            continue;
        }
        let name = &row.definition.name;
        let fetched =
            match ImportList::new(&row.definition.implementation, &row.definition.settings) {
                Ok(list) => list.fetch().await,
                Err(error) => Err(error),
            };
        match fetched {
            Ok(items) => {
                tracing::debug!(list = %name, count = items.len(), "import list fetched");
                let rows: Vec<StoredItem> = items.iter().map(|item| stored(row.id, item)).collect();
                let (rows, removed) = import_lists::replace_list_items(pool, row.id, &rows).await?;
                import_lists::record_list_synced(pool, row.id, removed > 0).await?;
                let first = found.len();
                for (item, stored) in items.into_iter().zip(rows) {
                    let duplicate = found[first..]
                        .iter()
                        .any(|known| known.stored.same_series(&stored));
                    if !duplicate {
                        found.push(ListedItem {
                            import_list_id: row.id,
                            item,
                            stored,
                        });
                    }
                }
            }
            Err(error) => {
                tracing::warn!(list = %name, %error, "import list sync failed");
                import_lists::record_list_failure(pool, row.id, failure(&error)).await?;
            }
        }
    }
    Ok(found)
}

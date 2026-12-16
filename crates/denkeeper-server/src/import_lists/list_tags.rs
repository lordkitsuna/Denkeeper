//! The lists' tags on series already in the library: upstream's
//! `UpdateTagsOnPendingSeries` (lists with "tag existing" set to `add` or
//! `sync` give their tags to the series they list) and
//! `RemoveTagsFromSeriesNotOnLists` (a `sync` list's tag leaves the
//! series no list with that tag holds any more).

use std::collections::{BTreeSet, HashMap};

use denkeeper_db::import_lists::{self, ImportListRow, LibrarySeries, StoredItem};
use denkeeper_db::sqlx::{self, PgPool};

/// Gives each series in `queued` the tags it lacks.
///
/// # Errors
/// The database's.
pub async fn tag_existing(
    pool: &PgPool,
    library: &[LibrarySeries],
    queued: &HashMap<i32, BTreeSet<i32>>,
) -> Result<(), sqlx::Error> {
    for series in library {
        let Some(tags) = queued.get(&series.id) else {
            continue;
        };
        let missing: Vec<i32> = tags
            .iter()
            .copied()
            .filter(|tag| !series.tags.contains(tag))
            .collect();
        if missing.is_empty() {
            continue;
        }
        if import_lists::add_series_tags(pool, series.id, &missing).await? {
            tracing::debug!(title = %series.title, "tagged existing series");
        }
    }
    Ok(())
}

/// Whether a list's stored items hold the series, by any id both have
/// (upstream's `ListItemIds.Contains`, without the ids of the lists
/// Denkeeper doesn't have).
pub(crate) fn holds(items: &[StoredItem], series: &LibrarySeries) -> bool {
    let wanted = StoredItem {
        tvdb_id: series.tvdb_id.unwrap_or(0),
        tmdb_id: series.tmdb_id.unwrap_or(0),
        imdb_id: series.imdb_id.clone(),
        ..StoredItem::default()
    };
    items.iter().any(|item| item.same_series(&wanted))
}

/// Removes a `sync` list's tags from series that no list with the tag
/// holds now. A tag is left alone while any automatic-add list carrying
/// it hasn't synced successfully: its items may be stale.
///
/// # Errors
/// The database's.
pub async fn remove_tags_from_series_not_on_lists(
    pool: &PgPool,
    lists: &[ImportListRow],
) -> Result<(), sqlx::Error> {
    let lists: Vec<&ImportListRow> = lists
        .iter()
        .filter(|row| row.definition.enable_automatic_add)
        .collect();
    let mut tags: BTreeSet<i32> = lists
        .iter()
        .filter(|row| row.definition.tag_existing == "sync")
        .flat_map(|row| row.definition.tags.iter().copied())
        .collect();
    if tags.is_empty() {
        return Ok(());
    }
    let statuses = import_lists::list_statuses(pool).await?;
    let synced = |row: &ImportListRow| {
        statuses
            .iter()
            .find(|status| status.import_list_id == row.id)
            .is_some_and(|status| status.synced())
    };
    let lists_with = |tag: i32| -> Vec<&ImportListRow> {
        lists
            .iter()
            .copied()
            .filter(|row| row.definition.tags.contains(&tag))
            .collect()
    };
    tags.retain(|tag| {
        let unsynced = lists_with(*tag).into_iter().find(|row| !synced(row));
        if let Some(row) = unsynced {
            tracing::debug!(tag, list = %row.definition.name, "not removing a tag, its list has not synced successfully");
        }
        unsynced.is_none()
    });
    if tags.is_empty() {
        return Ok(());
    }
    let ids: Vec<i32> = lists.iter().map(|row| row.id).collect();
    let mut items_by_list: HashMap<i32, Vec<StoredItem>> = HashMap::new();
    for item in import_lists::list_items(pool, Some(&ids)).await? {
        items_by_list
            .entry(item.import_list_id)
            .or_default()
            .push(item);
    }
    for series in import_lists::library_series(pool).await? {
        let remove: Vec<i32> = series
            .tags
            .iter()
            .copied()
            .filter(|tag| tags.contains(tag))
            .filter(|tag| {
                !lists_with(*tag).iter().any(|row| {
                    items_by_list
                        .get(&row.id)
                        .is_some_and(|items| holds(items, &series))
                })
            })
            .collect();
        if remove.is_empty() {
            continue;
        }
        import_lists::remove_series_tags(pool, series.id, &remove).await?;
        tracing::debug!(title = %series.title, "no longer on import lists, removed tags");
    }
    Ok(())
}

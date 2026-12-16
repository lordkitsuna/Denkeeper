//! The clean library (upstream's `TryCleanLibrary` and `CleanLibrary`):
//! once every automatic-add list has synced successfully and one of them
//! lost an item since the last clean, series on no list are logged,
//! unmonitored or tagged, as the list sync level says.

use denkeeper_db::import_lists::{self, ImportListRow, ListStatus};
use denkeeper_db::sqlx::{self, PgPool};

use crate::import_lists::list_tags;

/// Upstream's `AllListsSuccessfulWithAPendingClean`: no automatic-add list
/// failing or never synced, and one with an item removed since the last
/// clean. Backing-off lists count, as upstream asks with
/// `AutomaticAddEnabled(false)`.
fn clean_due(lists: &[ImportListRow], statuses: &[ListStatus]) -> bool {
    let mut any_removed = false;
    for row in lists
        .iter()
        .filter(|row| row.definition.enable_automatic_add)
    {
        let Some(status) = statuses
            .iter()
            .find(|status| status.import_list_id == row.id)
        else {
            return false;
        };
        if !status.synced() {
            return false;
        }
        any_removed |= status.has_removed_item_since_last_clean;
    }
    any_removed
}

/// Cleans the library when it is due; also run when a list is deleted
/// (upstream's `ProviderDeletedEvent` handler).
///
/// # Errors
/// The database's.
pub async fn try_clean_library(pool: &PgPool, lists: &[ImportListRow]) -> Result<(), sqlx::Error> {
    let config = import_lists::list_sync_config(pool).await?;
    if config.list_sync_level == "disabled" {
        return Ok(());
    }
    let statuses = import_lists::list_statuses(pool).await?;
    if !clean_due(lists, &statuses) {
        return Ok(());
    }
    // Every stored item counts, as upstream's `_importListItemService.All()`.
    let items = import_lists::list_items(pool, None).await?;
    for series in import_lists::library_series(pool).await? {
        if list_tags::holds(&items, &series) {
            continue;
        }
        let title = &series.title;
        match config.list_sync_level.as_str() {
            "logOnly" => {
                tracing::info!(%title, "in the library but on no list: you might want to unmonitor or remove it");
            }
            "keepAndUnmonitor" if series.monitored => {
                tracing::info!(%title, "in the library but on no list: unmonitoring it");
                import_lists::unmonitor_series(pool, series.id).await?;
            }
            "keepAndTag" => {
                let Some(tag) = config.list_sync_tag else {
                    continue;
                };
                if !series.tags.contains(&tag) {
                    tracing::info!(%title, "in the library but on no list: tagging it");
                    import_lists::add_series_tags(pool, series.id, &[tag]).await?;
                }
            }
            _ => {}
        }
    }
    import_lists::mark_lists_cleaned(pool).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use denkeeper_db::import_lists::ImportListDefinition;
    use serde_json::Map;

    fn list(id: i32, automatic: bool) -> ImportListRow {
        ImportListRow {
            id,
            definition: ImportListDefinition {
                name: format!("List {id}"),
                implementation: "CustomImport".to_owned(),
                config_contract: "CustomSettings".to_owned(),
                settings: Map::new(),
                enable_automatic_add: automatic,
                search_for_missing_episodes: false,
                should_monitor: "all".to_owned(),
                monitor_new_items: "all".to_owned(),
                quality_profile_id: 1,
                series_type: "standard".to_owned(),
                season_folder: true,
                root_folder_path: "/tv".to_owned(),
                tag_existing: "none".to_owned(),
                language_id: 1,
                tags: Vec::new(),
            },
        }
    }

    fn status(id: i32, synced: bool, removed: bool) -> ListStatus {
        ListStatus {
            import_list_id: id,
            last_info_sync: synced.then(Utc::now),
            has_removed_item_since_last_clean: removed,
            ..ListStatus::default()
        }
    }

    #[test]
    fn clean_waits_for_every_automatic_list() {
        let lists = [list(1, true), list(2, true), list(3, false)];
        assert!(
            clean_due(&lists, &[status(1, true, true), status(2, true, false)]),
            "both automatic lists synced and one lost an item"
        );
        assert!(
            !clean_due(&lists, &[status(1, true, true)]),
            "list 2 never synced"
        );
        assert!(
            !clean_due(&lists, &[status(1, true, true), status(2, false, false)]),
            "list 2 has no good sync"
        );
        assert!(
            !clean_due(&lists, &[status(1, true, false), status(2, true, false)]),
            "nothing was removed"
        );
        let mut failing = status(2, true, false);
        failing.disabled_till = Some(Utc::now());
        assert!(
            !clean_due(&lists, &[status(1, true, true), failing]),
            "list 2 is failing"
        );
    }
}

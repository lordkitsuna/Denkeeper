//! What the import list sync keeps (D47) against a real PostgreSQL 19.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests
#![cfg(feature = "db-tests")]
#![allow(clippy::unwrap_used)]

use chrono::{Duration, Utc};
use denkeeper_db::import_lists::{self, ImportListDefinition, StoredItem};
use denkeeper_db::indexers::Failure;
use serde_json::Map;
use sqlx::PgPool;

fn definition() -> ImportListDefinition {
    ImportListDefinition {
        name: "Mine".to_owned(),
        implementation: "CustomImport".to_owned(),
        config_contract: "CustomSettings".to_owned(),
        settings: Map::new(),
        enable_automatic_add: true,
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
    }
}

fn item(list: i32, title: &str, tvdb_id: i32, imdb_id: Option<&str>) -> StoredItem {
    StoredItem {
        import_list_id: list,
        title: title.to_owned(),
        tvdb_id,
        imdb_id: imdb_id.map(str::to_owned),
        ..StoredItem::default()
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn items_are_replaced_and_removals_counted(pool: PgPool) {
    let list = import_lists::insert_import_list(&pool, &definition())
        .await
        .unwrap();
    let first = [
        item(list, "One", 1, None),
        item(list, "Two", 2, Some("tt2")),
    ];
    let (_, removed) = import_lists::replace_list_items(&pool, list, &first)
        .await
        .unwrap();
    assert_eq!(removed, 0);
    // "Two" comes back by its IMDb id alone; "One" is gone.
    let second = [
        item(list, "Two again", 0, Some("tt2")),
        item(list, "Three", 3, None),
    ];
    let (_, removed) = import_lists::replace_list_items(&pool, list, &second)
        .await
        .unwrap();
    assert_eq!(removed, 1);
    import_lists::set_item_tmdb_id(&pool, 3, None, 300)
        .await
        .unwrap();
    let stored = import_lists::list_items(&pool, Some(&[list]))
        .await
        .unwrap();
    let tmdb: Vec<(&str, i32)> = stored
        .iter()
        .map(|item| (item.title.as_str(), item.tmdb_id))
        .collect();
    assert_eq!(tmdb, [("Two again", 0), ("Three", 300)]);

    // The match and the miss outlive the next fetch of the same series.
    import_lists::set_item_lookup_failed(&pool, 0, Some("tt2"))
        .await
        .unwrap();
    let (stored, removed) = import_lists::replace_list_items(&pool, list, &second)
        .await
        .unwrap();
    assert_eq!(removed, 0);
    assert_eq!(stored[1].tmdb_id, 300, "{stored:?}");
    assert!(stored[0].tmdb_lookup_failed_at.is_some(), "{stored:?}");
    let again = import_lists::list_items(&pool, Some(&[list]))
        .await
        .unwrap();
    assert_eq!(again, stored);
    // A later match clears the miss.
    import_lists::set_item_tmdb_id(&pool, 0, Some("tt2"), 200)
        .await
        .unwrap();
    let matched = import_lists::list_items(&pool, Some(&[list]))
        .await
        .unwrap();
    assert_eq!(
        (matched[0].tmdb_id, matched[0].tmdb_lookup_failed_at),
        (200, None)
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn statuses_back_off_sync_and_clean(pool: PgPool) {
    let list = import_lists::insert_import_list(&pool, &definition())
        .await
        .unwrap();
    assert!(
        import_lists::list_statuses(&pool).await.unwrap().is_empty(),
        "a new list has no status until it syncs"
    );
    let failure = Failure {
        minimum_back_off: Duration::zero(),
        escalate: true,
        startup_grace: false,
    };
    import_lists::record_list_failure(&pool, list, failure)
        .await
        .unwrap();
    let status = import_lists::list_statuses(&pool).await.unwrap()[0].clone();
    assert_eq!(status.escalation_level, 1);
    assert!(!status.available(Utc::now()), "backing off: {status:?}");
    assert!(!status.synced(), "a failed sync is not a sync: {status:?}");

    import_lists::record_list_synced(&pool, list, true)
        .await
        .unwrap();
    import_lists::record_list_synced(&pool, list, false)
        .await
        .unwrap();
    let status = import_lists::list_statuses(&pool).await.unwrap()[0].clone();
    assert!(
        status.synced(),
        "a good fetch ends the back-off: {status:?}"
    );
    assert!(
        status.has_removed_item_since_last_clean,
        "a removal stays pending until a clean"
    );
    import_lists::mark_lists_cleaned(&pool).await.unwrap();
    let status = import_lists::list_statuses(&pool).await.unwrap()[0].clone();
    assert!(
        !status.has_removed_item_since_last_clean,
        "a clean clears the pending removal: {status:?}"
    );

    // A deleted list takes its status and items along; a late status
    // change for it does nothing.
    import_lists::delete_import_lists(&pool, &[list])
        .await
        .unwrap();
    import_lists::record_list_synced(&pool, list, true)
        .await
        .unwrap();
    assert!(
        import_lists::list_statuses(&pool).await.unwrap().is_empty(),
        "a good sync drops the status"
    );
}

//! Music quality definitions, quality and metadata profiles against a
//! real PostgreSQL 19 (D177).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests
#![cfg(feature = "db-tests")]
#![allow(clippy::unwrap_used)]

use denkeeper_db::music;
use denkeeper_profiles::music_profiles::{
    metadata_default_profiles, music_default_definitions, music_default_profiles,
};
use sqlx::PgPool;

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_migration_seeds_lidarrs_defaults(pool: PgPool) {
    let definitions = music::music_quality_definitions(&pool).await.unwrap();
    let expected = music_default_definitions();
    assert_eq!(definitions.len(), expected.len());
    for (stored, expected) in definitions.iter().zip(expected) {
        assert_eq!(
            (
                stored.quality,
                stored.title.as_str(),
                stored.weight,
                stored.min_size,
                stored.max_size,
                stored.preferred_size
            ),
            (
                expected.quality.id,
                expected.quality.name,
                expected.weight,
                expected.min_size,
                expected.max_size,
                expected.preferred_size
            )
        );
    }
    let profiles = music::music_quality_profiles(&pool).await.unwrap();
    let expected = music_default_profiles();
    assert_eq!(profiles.len(), expected.len());
    for (stored, expected) in profiles.iter().zip(&expected) {
        assert_eq!(stored.name, expected.name);
        assert_eq!(stored.cutoff, expected.cutoff, "{}", stored.name);
        assert_eq!(stored.items, expected.items, "{}", stored.name);
        assert!(
            !stored.upgrade_allowed,
            "Lidarr's default profiles do not upgrade: {}",
            stored.name
        );
        assert!(
            stored.format_items.is_empty(),
            "Lidarr's default profiles score no custom format: {}",
            stored.name
        );
    }
    let metadata = music::music_metadata_profiles(&pool).await.unwrap();
    let expected = metadata_default_profiles();
    // Lidarr's, then Denkeeper's Everything for Library Import (D198).
    assert_eq!(metadata.len(), expected.len() + 1);
    let everything = &metadata[expected.len()];
    assert_eq!(everything.name, "Everything");
    for (list, count) in [
        (&everything.primary_album_types, 5),
        (&everything.secondary_album_types, 11),
        (&everything.release_statuses, 8),
    ] {
        assert_eq!(list.len(), count, "every kind listed: {list:?}");
        assert!(
            list.iter().all(|item| item.allowed),
            "every kind allowed: {list:?}"
        );
    }
    for (stored, expected) in metadata.iter().zip(&expected) {
        assert_eq!(
            (
                stored.name.as_str(),
                &stored.primary_album_types,
                &stored.secondary_album_types,
                &stored.release_statuses
            ),
            (
                expected.name,
                &expected.primary_album_types,
                &expected.secondary_album_types,
                &expected.release_statuses
            )
        );
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn metadata_profile_names_are_unique(pool: PgPool) {
    let taken = sqlx::query(
        "INSERT INTO music_metadata_profiles
             (name, primary_album_types, secondary_album_types, release_statuses)
         VALUES ('Standard', '[]', '[]', '[]')",
    )
    .execute(&pool)
    .await;
    assert!(
        taken.is_err(),
        "a metadata profile name is taken once: {taken:?}"
    );
}

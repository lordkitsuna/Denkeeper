//! Movie quality definitions and profiles against a real PostgreSQL 19 (D100).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests
#![cfg(feature = "db-tests")]
#![allow(clippy::unwrap_used)]

use denkeeper_db::movies;
use denkeeper_profiles::movie_profiles::{movie_default_definitions, movie_default_profiles};
use sqlx::PgPool;

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_migration_seeds_radarrs_defaults(pool: PgPool) {
    let definitions = movies::movie_quality_definitions(&pool).await.unwrap();
    let expected = movie_default_definitions();
    assert_eq!(definitions.len(), expected.len());
    for (stored, expected) in definitions.iter().zip(expected) {
        assert_eq!(stored.quality, expected.quality.id);
        assert_eq!(stored.title, expected.quality.name);
        assert_eq!(stored.weight, expected.weight);
        assert_eq!(
            (stored.min_size, stored.max_size, stored.preferred_size),
            (
                expected.min_size,
                expected.max_size,
                expected.preferred_size
            ),
            "{}",
            stored.title
        );
    }
    let profiles = movies::movie_quality_profiles(&pool).await.unwrap();
    let expected = movie_default_profiles();
    assert_eq!(profiles.len(), expected.len(), "six profiles");
    for (position, (stored, expected)) in profiles.iter().zip(&expected).enumerate() {
        assert_eq!(
            stored.id,
            i32::try_from(position).unwrap() + 1,
            "ids in Radarr's order"
        );
        assert_eq!(stored.name, expected.name);
        assert_eq!(stored.cutoff, expected.cutoff, "{}", expected.name);
        assert_eq!(stored.items, expected.items, "{}", expected.name);
        assert!(
            !stored.upgrade_allowed,
            "Radarr's default profiles do not upgrade: {}",
            expected.name
        );
        assert_eq!(
            (
                stored.min_format_score,
                stored.cutoff_format_score,
                stored.min_upgrade_format_score,
                stored.language
            ),
            (0, 0, 1, -2)
        );
    }
}

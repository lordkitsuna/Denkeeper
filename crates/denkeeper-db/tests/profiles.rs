//! Quality definitions and profiles against a real PostgreSQL 19.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests
#![cfg(feature = "db-tests")]
#![allow(clippy::unwrap_used)]

use denkeeper_db::library::{self, MetadataProvider, NewSeries, SeriesType};
use denkeeper_db::profiles::{self, DeleteProfileError};
use denkeeper_parser::quality::Quality;
use denkeeper_profiles::{default_definitions, default_profiles};
use sqlx::PgPool;

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_migration_seeds_upstreams_defaults(pool: PgPool) {
    let stored = profiles::quality_profiles(&pool).await.unwrap();
    let expected = default_profiles();
    assert_eq!(stored.len(), expected.len(), "six profiles");
    for (position, (stored, expected)) in stored.iter().zip(&expected).enumerate() {
        let id = i32::try_from(position).unwrap() + 1;
        assert_eq!(stored.id, id, "ids in upstream's order");
        assert_eq!(
            *stored,
            denkeeper_profiles::QualityProfile {
                id,
                ..expected.clone()
            },
            "{}",
            expected.name
        );
    }

    let definitions = profiles::quality_definitions(&pool).await.unwrap();
    let qualities: Vec<Quality> = definitions
        .iter()
        .map(|definition| definition.quality)
        .collect();
    let defaults: Vec<Quality> = default_definitions()
        .iter()
        .map(|definition| definition.quality)
        .collect();
    assert_eq!(qualities, defaults, "weight order");
    assert!(
        definitions
            .iter()
            .all(|definition| definition.title == definition.quality.name),
        "titles"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn definition_titles_change_all_or_nothing(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let missing = profiles::update_definition_titles(
        &mut connection,
        &[(1, "Mystery".to_owned()), (99, "x".to_owned())],
    )
    .await
    .unwrap();
    assert_eq!(missing, [99]);
    assert_eq!(
        profiles::quality_definition(&pool, 1)
            .await
            .unwrap()
            .unwrap()
            .title,
        "Unknown",
        "rolled back"
    );
    let missing = profiles::update_definition_titles(&mut connection, &[(1, "Mystery".to_owned())])
        .await
        .unwrap();
    assert!(
        missing.is_empty(),
        "a known definition is updated with none missing: {missing:?}"
    );
    assert_eq!(
        profiles::quality_definition(&pool, 1)
            .await
            .unwrap()
            .unwrap()
            .title,
        "Mystery"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn profiles_round_trip_and_a_used_one_stays(pool: PgPool) {
    let mut profile = default_profiles().remove(3);
    profile.name = "Mine".to_owned();
    profile.upgrade_allowed = true;
    profile.items[1].max_size = Some(42.5);
    let id = profiles::insert_quality_profile(&pool, &profile)
        .await
        .unwrap();
    profile.id = id;
    assert_eq!(
        profiles::quality_profile(&pool, id).await.unwrap().unwrap(),
        profile,
        "round trip"
    );

    profile.name = "Renamed".to_owned();
    assert!(
        profiles::update_quality_profile(&pool, &profile)
            .await
            .unwrap(),
        "a stored profile can be renamed"
    );
    assert_eq!(
        profiles::quality_profile(&pool, id)
            .await
            .unwrap()
            .unwrap()
            .name,
        "Renamed"
    );
    profile.id = 999;
    assert!(
        !profiles::update_quality_profile(&pool, &profile)
            .await
            .unwrap(),
        "missing"
    );

    let mut connection = pool.acquire().await.unwrap();
    let series = NewSeries {
        title: "Droned".to_owned(),
        sort_title: "droned".to_owned(),
        clean_title: "droned".to_owned(),
        title_slug: "droned".to_owned(),
        path: "/tv/Droned".to_owned(),
        metadata_provider: MetadataProvider::Tmdb,
        series_type: SeriesType::Standard,
        quality_profile_id: id,
        monitored: true,
        season_folder: true,
    };
    library::insert_series(&mut connection, &series)
        .await
        .unwrap();
    let refused = profiles::delete_quality_profile(&pool, id).await;
    assert!(
        matches!(refused, Err(DeleteProfileError::InUse(ref name)) if name == "Renamed"),
        "{refused:?}"
    );
    assert!(
        profiles::quality_profile_exists(&pool, id).await.unwrap(),
        "a profile in use survives the refused delete"
    );

    profiles::delete_quality_profile(&pool, 2).await.unwrap();
    assert!(
        !profiles::quality_profile_exists(&pool, 2).await.unwrap(),
        "unused one goes"
    );

    let unknown = NewSeries {
        path: "/tv/Other".to_owned(),
        title_slug: "other".to_owned(),
        quality_profile_id: 999,
        ..series
    };
    assert!(
        library::insert_series(&mut connection, &unknown)
            .await
            .is_err(),
        "foreign key"
    );
}

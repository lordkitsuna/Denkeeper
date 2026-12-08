//! The Sonarr import (D35) against PostgreSQL and the fake TMDB
//! (`db-tests`). Needs the `sqlite3` program; each test passes without it.
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// helper functions or the shared fake TMDB.
#![allow(clippy::unwrap_used)]

#[path = "../../sonarr-metadata/tests/support/mod.rs"]
mod support;

use std::time::Duration;

use serde_json::json;
use sonarr_db::Secret;
use sonarr_metadata::tmdb::TmdbClient;
use sonarr_server::sonarr_import::dry_run::dry_run;
use sonarr_server::sonarr_import::import_plan::Action;
use sonarr_server::sonarr_import::test_fixture::sonarr_database;
use sqlx::PgPool;
use support::FakeTmdb;

fn tmdb_client(fake: &FakeTmdb) -> TmdbClient {
    TmdbClient::with_base_url(
        Secret::new("test-key".to_owned()),
        fake.base_url.clone(),
        Duration::ZERO,
    )
    .unwrap()
}

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn the_dry_run_finds_series_on_tmdb_and_writes_nothing(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let fake = FakeTmdb::start().await;
    // One Piece has no TMDB id in Sonarr: found from its TVDB id.
    fake.serve(
        "/find/81797",
        json!({"tv_results": [{"id": 37854, "name": "One Piece", "first_air_date": "1999-10-20"}]}),
    );
    let tmdb = tmdb_client(&fake);
    let before: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM series) + (SELECT count(*) FROM tags)
              + (SELECT count(*) FROM indexers) + (SELECT count(*) FROM download_clients)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    let (data, plan) = dry_run(&pool, Some(&tmdb), &path, "sqlite3").await.unwrap();
    assert_eq!(data.series.len(), 2);
    assert_eq!(plan.series[0].tmdb_id, Some(2045), "Sonarr's own TMDB id");
    assert_eq!(
        plan.series[1].tmdb_id,
        Some(37854),
        "found from the TVDB id"
    );
    assert!(
        plan.series
            .iter()
            .all(|series| series.item.action == Action::Create)
    );
    // A fresh sonarr-rs has upstream's quality definitions and default
    // profiles: Sonarr's same-named profile replaces the default.
    assert!(
        plan.quality_definitions
            .iter()
            .all(|item| item.action == Action::Update)
    );
    assert_eq!(plan.quality_profiles[0].action, Action::Update);
    let seen = fake.seen();
    assert_eq!(
        seen.len(),
        1,
        "one lookup, for the series without a TMDB id: {seen:?}"
    );

    let after: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM series) + (SELECT count(*) FROM tags)
              + (SELECT count(*) FROM indexers) + (SELECT count(*) FROM download_clients)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(after, before, "a dry run writes nothing");
}

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn without_a_tmdb_key_only_series_with_tmdb_ids_can_come(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(folder.path(), "") else {
        return;
    };
    let (_, plan) = dry_run(&pool, None, &path, "sqlite3").await.unwrap();
    assert_eq!(plan.series[0].item.action, Action::Create);
    assert_eq!(plan.series[1].item.action, Action::Skip);
    assert_eq!(
        plan.series[1].item.note.as_deref(),
        Some("finding it on TMDB needs a TMDB key ([metadata] tmdb_api_key)")
    );
}

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn settings_come_over_and_a_second_run_changes_nothing(pool: PgPool) {
    use sonarr_server::sonarr_import::apply_settings::{ImportLog, apply_settings};
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = sonarr_database(
        folder.path(),
        "UPDATE QualityDefinitions SET Title = 'Web 1080' WHERE Quality = 3;",
    ) else {
        return;
    };
    let mut log = ImportLog::default();
    let (data, plan) = dry_run(&pool, None, &path, "sqlite3").await.unwrap();
    let ids = apply_settings(&pool, &data, &plan, &mut log).await.unwrap();
    assert_eq!(log.failures, 0, "{:#?}", log.lines);

    let tags: Vec<String> = sqlx::query_scalar("SELECT label FROM tags ORDER BY label")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(tags, ["anime", "cartoons"]);
    assert_eq!(ids.tags.len(), 2);
    let folders: Vec<String> = sqlx::query_scalar("SELECT path FROM root_folders")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(folders, ["/tv"]);
    let title: String =
        sqlx::query_scalar("SELECT title FROM quality_definitions WHERE quality = 3")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(title, "Web 1080");

    let format = sonarr_db::profiles::custom_formats(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|format| format.name == "x265")
        .unwrap();
    assert_eq!(format.specifications.len(), 2);
    assert_eq!(ids.custom_formats[&1], format.id);
    let profiles = sonarr_db::profiles::quality_profiles(&pool).await.unwrap();
    let hd: Vec<_> = profiles.iter().filter(|p| p.name == "HD-1080p").collect();
    assert_eq!(
        hd.len(),
        1,
        "Sonarr's replaces the default of the same name"
    );
    let hd = hd[0];
    assert_eq!(ids.quality_profiles[&1], hd.id);
    assert_eq!((hd.cutoff, hd.cutoff_format_score), (1000, 50));
    assert_eq!(hd.format_items.len(), 1);
    assert_eq!(
        (hd.format_items[0].format_id, hd.format_items[0].score),
        (format.id, -100)
    );
    let sdtv = hd
        .items
        .iter()
        .find(|item| item.quality.is_some_and(|quality| quality.id == 1))
        .unwrap();
    assert_eq!(
        sdtv.max_size,
        Some(100.0),
        "v4's sizes came with the profile"
    );

    let counts = |pool: PgPool| async move {
        sqlx::query_as::<_, (i64, i64, i64, i64)>(
            "SELECT (SELECT count(*) FROM tags), (SELECT count(*) FROM root_folders),
                    (SELECT count(*) FROM custom_formats), (SELECT count(*) FROM quality_profiles)",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let first = counts(pool.clone()).await;
    let mut again = ImportLog::default();
    let (data, plan) = dry_run(&pool, None, &path, "sqlite3").await.unwrap();
    apply_settings(&pool, &data, &plan, &mut again)
        .await
        .unwrap();
    assert_eq!(again.failures, 0, "{:#?}", again.lines);
    assert_eq!(counts(pool).await, first, "a second import adds nothing");
}

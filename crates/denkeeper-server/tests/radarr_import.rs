//! The Radarr import (D176) against PostgreSQL (`db-tests`). Needs the
//! `sqlite3` program; each test passes without it.
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// helper functions.
#![allow(clippy::unwrap_used)]

use denkeeper_db::movies;
use denkeeper_server::radarr_import::radarr_run::run_radarr_import;
use denkeeper_server::radarr_import::test_fixture::radarr_database;
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn radarrs_settings_come_over_and_a_second_run_changes_nothing(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = radarr_database(folder.path(), "") else {
        return;
    };
    let dry = run_radarr_import(&pool, &path, "sqlite3", true)
        .await
        .unwrap();
    assert!(dry.log.is_none());
    assert!(
        denkeeper_db::library::movie_root_folders(&pool)
            .await
            .unwrap()
            .is_empty(),
        "a dry run writes nothing"
    );

    let report = run_radarr_import(&pool, &path, "sqlite3", false)
        .await
        .unwrap();
    let log = report.log.clone().unwrap();
    assert_eq!(log.failures, 0, "{}", report.text());
    for line in [
        "Tags: 1 created, 0 reused",
        "Movie root folder /movies added",
        "Movie quality definitions: 1 updated",
        "Movie custom format Director's Cut created",
        "Movie quality profile HD-1080p: the score -5 for a custom format that wasn't imported is dropped",
        "Movie quality profile HD-1080p replaced",
        "Movie quality profile Remux: 28 qualities it didn't list added, not allowed",
        "Movie quality profile Remux created",
        "Movie naming settings updated",
        "Movie delay profile Tags: kids created",
        "Movie delay profile Default updated",
        "Movie release profile Proper only created; it applies to any indexer, not only the one Radarr named",
    ] {
        assert!(log.lines.iter().any(|done| done == line), "{line}\n{log:?}");
    }

    let kids = denkeeper_db::library::tags(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|tag| tag.label == "kids")
        .unwrap()
        .id;
    let definition = movies::movie_quality_definitions(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.quality == 7)
        .unwrap();
    assert_eq!(
        (
            definition.title.as_str(),
            definition.min_size,
            definition.max_size
        ),
        ("BD-1080p", Some(50.4), Some(1000.0))
    );
    let formats = denkeeper_db::profiles::formats_in(&pool, denkeeper_profiles::Library::Movies)
        .await
        .unwrap();
    assert_eq!(
        formats
            .iter()
            .map(|format| format.name.as_str())
            .collect::<Vec<_>>(),
        ["Director's Cut"]
    );
    let profiles = movies::movie_quality_profiles(&pool).await.unwrap();
    let hd = profiles
        .iter()
        .find(|profile| profile.name == "HD-1080p")
        .unwrap();
    assert_eq!(
        (
            hd.cutoff,
            hd.language,
            hd.upgrade_allowed,
            hd.cutoff_format_score
        ),
        (1001, -2, true, 10)
    );
    assert_eq!(hd.format_items, [(formats[0].id, 10)]);
    assert!(
        hd.items
            .iter()
            .any(|item| item.id == 1001 && item.name.as_deref() == Some("WEB 1080p")),
        "{:?}",
        hd.items
    );
    let remux = profiles
        .iter()
        .find(|profile| profile.name == "Remux")
        .unwrap();
    assert_eq!(remux.items.len(), 30, "every quality listed");
    assert_eq!(remux.cutoff, 31);
    let naming = movies::movie_naming_config(&pool).await.unwrap();
    assert_eq!(
        (naming.rename_movies, naming.standard_movie_format.as_str()),
        (true, "{Movie CleanTitle}"),
        "Radarr's format comes as it is"
    );
    let delays = movies::movie_delay_profiles(&pool).await.unwrap();
    assert_eq!(delays.len(), 2, "{delays:?}");
    let default = delays.iter().find(|profile| profile.id == 1).unwrap();
    assert_eq!(default.torrent_delay, 60);
    let tagged = delays.iter().find(|profile| profile.id != 1).unwrap();
    assert_eq!(
        (
            tagged.usenet_delay,
            tagged.preferred_protocol.as_str(),
            tagged.tags.as_slice()
        ),
        (30, "torrent", [kids].as_slice())
    );
    let releases = movies::movie_release_profiles(&pool).await.unwrap();
    assert_eq!(releases.len(), 1);
    assert_eq!(
        (
            releases[0].required.as_slice(),
            releases[0].indexer_id,
            releases[0].tags.as_slice()
        ),
        (["proper".to_owned()].as_slice(), 0, [kids].as_slice())
    );

    // Again: what's here stays, profiles and formats are replaced again.
    let again = run_radarr_import(&pool, &path, "sqlite3", false)
        .await
        .unwrap();
    assert_eq!(again.log.as_ref().unwrap().failures, 0);
    let text = again.text();
    for line in [
        "Tags: 0 to create, 0 to update, 1 skipped",
        "Root folders: 0 to create, 0 to update, 1 skipped",
        "Quality definitions: 0 to create, 0 to update, 0 skipped",
        "Delay profiles: 0 to create, 1 to update, 1 skipped",
        "Release profiles: 0 to create, 0 to update, 1 skipped",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert_eq!(movies::movie_delay_profiles(&pool).await.unwrap().len(), 2);
    assert_eq!(
        movies::movie_release_profiles(&pool).await.unwrap().len(),
        1
    );
    assert_eq!(
        movies::movie_quality_profiles(&pool).await.unwrap().len(),
        profiles.len()
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_radarr_import_command_reports_as_its_message(pool: PgPool) {
    use denkeeper_db::commands::{self, Priority, Trigger};
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = radarr_database(folder.path(), "") else {
        return;
    };
    let registry = denkeeper_server::commands::registry(pool.clone(), None, None);
    let new = registry
        .new_command(
            "ImportRadarr",
            json!({"path": path, "dryRun": true}),
            Priority::Normal,
            Trigger::Manual,
        )
        .unwrap();
    let command = commands::push(&pool, &new).await.unwrap().command().clone();
    let message = registry
        .get("ImportRadarr")
        .unwrap()
        .start(command)
        .await
        .unwrap()
        .unwrap();
    assert!(
        message.contains("Quality profiles: 1 to create, 1 to update"),
        "{message}"
    );
    assert!(
        message.ends_with("Dry run: nothing was written."),
        "{message}"
    );
    let missing = registry
        .new_command(
            "ImportRadarr",
            json!({"path": "/nowhere/radarr.db"}),
            Priority::Normal,
            Trigger::Manual,
        )
        .unwrap();
    let command = commands::push(&pool, &missing)
        .await
        .unwrap()
        .command()
        .clone();
    let error = registry
        .get("ImportRadarr")
        .unwrap()
        .start(command)
        .await
        .unwrap_err();
    assert!(error.message.contains("doesn't exist"), "{}", error.message);
}

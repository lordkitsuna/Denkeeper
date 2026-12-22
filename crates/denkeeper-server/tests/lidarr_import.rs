//! The Lidarr import (D177, 19l) against PostgreSQL (`db-tests`). Needs
//! the `sqlite3` program; each test passes without it.
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// helper functions.
#![allow(clippy::unwrap_used)]

use denkeeper_db::music;
use denkeeper_profiles::Library;
use denkeeper_server::lidarr_import::lidarr_run::run_lidarr_import;
use denkeeper_server::lidarr_import::test_fixture::lidarr_database;
use sqlx::PgPool;

/// Lidarr's settings land in the music library; a second run changes
/// nothing; a dry run writes nothing.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn lidarrs_settings_come_over_into_the_music_library(pool: PgPool) {
    let folder = tempfile::tempdir().unwrap();
    let Some(path) = lidarr_database(folder.path(), "") else {
        return;
    };
    let before = music::music_quality_profiles(&pool).await.unwrap();
    let dry = run_lidarr_import(&pool, &path, "sqlite3", true)
        .await
        .unwrap();
    assert!(dry.log.is_none());
    assert!(dry.text().ends_with("Dry run: nothing was written."));
    assert_eq!(music::music_quality_profiles(&pool).await.unwrap(), before);

    let report = run_lidarr_import(&pool, &path, "sqlite3", false)
        .await
        .unwrap();
    let log = report.log.as_ref().unwrap();
    assert_eq!(log.failures, 0, "{}", report.text());

    let tags = denkeeper_db::library::tags(&pool).await.unwrap();
    let loud = tags.iter().find(|tag| tag.label == "loud").unwrap().id;

    let lossless = music::music_quality_profiles(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|profile| profile.name == "Lossless")
        .unwrap();
    assert_eq!(lossless.cutoff, 1000);
    assert!(lossless.upgrade_allowed);
    let formats = denkeeper_db::profiles::formats_in(&pool, Library::Music)
        .await
        .unwrap();
    let flac = formats
        .iter()
        .find(|format| format.name == "FLAC release")
        .unwrap();
    assert!(!formats.iter().any(|format| format.name == "Broken"));
    assert_eq!(
        lossless.format_items,
        [(flac.id, 10)],
        "the broken one's score dropped"
    );
    assert_eq!(lossless.cutoff_format_score, 10);
    let listed = lossless
        .items
        .iter()
        .map(|item| item.items.len().max(1))
        .sum::<usize>();
    assert_eq!(listed, 38, "every quality listed, those it lacked added");
    assert!(
        report
            .text()
            .contains("Music quality profile Lossless: 34 qualities it didn't list added")
    );

    let metadata = music::music_metadata_profiles(&pool).await.unwrap();
    let albums_only = metadata
        .iter()
        .find(|profile| profile.name == "Albums only")
        .unwrap();
    assert_eq!(albums_only.release_statuses.len(), 2);
    assert!(
        !metadata
            .iter()
            .any(|profile| profile.name == "Nothing official")
    );
    assert_eq!(
        metadata
            .iter()
            .filter(|profile| profile.name == "None")
            .count(),
        1,
        "Denkeeper's own None kept"
    );

    let roots = music::music_root_folders(&pool).await.unwrap();
    let root = roots.iter().find(|root| root.path == "/music").unwrap();
    assert_eq!(root.settings.name, "Music");
    assert_eq!(root.settings.default_metadata_profile_id, albums_only.id);
    assert_eq!(root.settings.default_quality_profile_id, lossless.id);
    assert_eq!(root.settings.default_monitor_option, "first");
    assert_eq!(root.settings.default_new_item_monitor_option, "new");
    assert_eq!(root.settings.default_tags, [loud]);

    let flac_definition = music::music_quality_definitions(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.quality == 6)
        .unwrap();
    assert_eq!(
        (
            flac_definition.title.as_str(),
            flac_definition.min_size,
            flac_definition.max_size,
            flac_definition.preferred_size
        ),
        ("FLAC lossless", Some(10.0), Some(1400.0), Some(1000.0))
    );

    let delays = music::music_delay_profiles(&pool).await.unwrap();
    let default = delays
        .iter()
        .find(|profile| profile.tags.is_empty())
        .unwrap();
    assert_eq!(
        (
            default.preferred_protocol.as_str(),
            default.usenet_delay,
            default.bypass_if_highest_quality
        ),
        ("torrent", 45, true)
    );
    let tagged = delays
        .iter()
        .find(|profile| profile.tags == [loud])
        .unwrap();
    assert_eq!(
        (
            tagged.enable_torrent,
            tagged.bypass_if_above_custom_format_score,
            tagged.minimum_custom_format_score
        ),
        (false, true, 50)
    );

    let releases = music::music_release_profiles(&pool).await.unwrap();
    let summary: Vec<(Vec<String>, bool, Vec<i32>)> = releases
        .iter()
        .map(|profile| {
            (
                profile.required.clone(),
                profile.enabled,
                profile.tags.clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (vec!["FLAC".to_owned()], true, vec![loud]),
            (vec!["WEB".to_owned()], false, vec![]),
        ],
        "the indexer's one added disabled, the empty one left"
    );

    let naming = music::music_naming_config(&pool).await.unwrap();
    assert!(naming.rename_tracks);
    assert_eq!(naming.standard_track_format, "{track:00} {Track Title}");

    // Again: everything is there, nothing is added twice.
    let again = run_lidarr_import(&pool, &path, "sqlite3", false)
        .await
        .unwrap();
    assert_eq!(again.log.as_ref().unwrap().failures, 0, "{}", again.text());
    assert_eq!(music::music_release_profiles(&pool).await.unwrap().len(), 2);
    assert_eq!(music::music_delay_profiles(&pool).await.unwrap().len(), 2);
    assert_eq!(
        music::music_root_folders(&pool).await.unwrap().len(),
        roots.len()
    );
    assert_eq!(
        music::music_metadata_profiles(&pool).await.unwrap().len(),
        metadata.len()
    );
    assert!(
        again.text().contains("Root folders: 0 to create"),
        "{}",
        again.text()
    );
}

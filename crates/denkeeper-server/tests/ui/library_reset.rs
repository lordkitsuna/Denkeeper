//! System > Library Reset (D217): the music library's records counted,
//! the reset confirmed and queued, run after a backup, and refused when
//! the backup fails; files on disk and the settings stay.

use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use denkeeper_db::music::MusicImportListDefinition;
use denkeeper_db::sqlx::PgPool;
use denkeeper_server::backup::Sources;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::command;
use denkeeper_test_support::page::sign_in;
use serde_json::json;

use crate::{app, setup, signed_in};

/// What [`seed`] made that the tests look at again.
struct Seeded {
    track_file: PathBuf,
    tracked_download_id: i32,
}

/// A music root folder under `disk` with one artist, one album of one
/// track, its file on disk, an extra and a metadata file's records, a
/// history row, a Library Import row, an exclusion, a tracked download
/// linked to the album, a reflink's record and two queued commands, one
/// for the artist.
async fn seed(pool: &PgPool, disk: &Path) -> Seeded {
    let root = disk.join("music");
    let album_folder = root.join("Made Up Band").join("First");
    std::fs::create_dir_all(&album_folder).unwrap();
    let track_file = album_folder.join("01 One.flac");
    std::fs::write(&track_file, b"flac bytes").unwrap();
    let quality = denkeeper_db::music::music_quality_profiles(pool)
        .await
        .unwrap()[0]
        .id;
    let metadata = denkeeper_db::music::music_metadata_profiles(pool)
        .await
        .unwrap()[0]
        .id;
    let root_folder = denkeeper_db::music::insert_music_root_folder(
        pool,
        &root.to_string_lossy(),
        &denkeeper_db::music::MusicRootFolderSettings {
            name: "Music".to_owned(),
            default_metadata_profile_id: metadata,
            default_quality_profile_id: quality,
            default_monitor_option: "all".to_owned(),
            default_new_item_monitor_option: "all".to_owned(),
            default_tags: Vec::new(),
        },
    )
    .await
    .unwrap();
    let album_id: i32 = sqlx::query_scalar(
        "WITH m AS (INSERT INTO artist_metadata (foreign_artist_id, name, sort_name)
                    VALUES ('reset-artist', 'Made Up Band', 'Made Up Band') RETURNING id),
              a AS (INSERT INTO artists (artist_metadata_id, clean_name, sort_name, path,
                                         quality_profile_id, metadata_profile_id)
                    SELECT m.id, 'madeupband', 'Made Up Band', $1, $2, $3 FROM m)
         INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title, album_type)
         SELECT m.id, 'reset-album', 'First', 'first', 'Album' FROM m
         RETURNING id",
    )
    .bind(root.join("Made Up Band").to_string_lossy().into_owned())
    .bind(quality)
    .bind(metadata)
    .fetch_one(pool)
    .await
    .unwrap();
    let artist_id: i32 = sqlx::query_scalar("SELECT id FROM artists")
        .fetch_one(pool)
        .await
        .unwrap();
    let track_file_id: i32 = sqlx::query_scalar(
        "WITH r AS (INSERT INTO album_releases (album_id, foreign_release_id, title, status,
                                                track_count, monitored)
                    VALUES ($1, 'reset-release', 'First', 'Official', 1, true) RETURNING id),
              f AS (INSERT INTO track_files (album_id, path, size, modified, quality_id)
                    VALUES ($1, $2, 10, now(), (SELECT min(quality) FROM music_quality_definitions))
                    RETURNING id),
              t AS (INSERT INTO tracks (album_release_id, foreign_track_id, foreign_recording_id,
                                        artist_metadata_id, track_number, absolute_track_number,
                                        title, medium_number, track_file_id)
                    SELECT r.id, 'reset-t1', 'reset-r1',
                           (SELECT artist_metadata_id FROM albums WHERE id = $1), '1', 1, 'One', 1,
                           f.id
                    FROM r, f)
         SELECT id FROM f",
    )
    .bind(album_id)
    .bind(track_file.to_string_lossy().into_owned())
    .fetch_one(pool)
    .await
    .unwrap();
    for (kind, relative_path, extension) in [
        ("lyric", "First/01 One.lrc", ".lrc"),
        ("metadata", "First/album.nfo", ".nfo"),
    ] {
        sqlx::query(
            "INSERT INTO music_extra_files (artist_id, album_id, track_file_id, kind,
                                            relative_path, extension)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(artist_id)
        .bind(album_id)
        .bind(track_file_id)
        .bind(kind)
        .bind(relative_path)
        .bind(extension)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO music_history (artist_id, album_id, event_type, quality_id, source_title)
         VALUES ($1, $2, 'grabbed', (SELECT min(quality) FROM music_quality_definitions),
                 'Made Up Band - First')",
    )
    .bind(artist_id)
    .bind(album_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO music_folder_albums (root_folder_id, folder, name, files, status, chosen,
                                          album_id)
         VALUES ($1, $2, 'First', ARRAY['01 One.flac'], 'added', 'reset-album', $3)",
    )
    .bind(root_folder.id)
    .bind(album_folder.to_string_lossy().into_owned())
    .bind(album_id)
    .execute(pool)
    .await
    .unwrap();
    denkeeper_db::music::insert_music_exclusion(pool, "excluded-artist", "Excluded Band")
        .await
        .unwrap();
    let client = denkeeper_db::downloads::insert_download_client(
        pool,
        denkeeper_profiles::Library::Music,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings: serde_json::Map::new(),
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let tracked_download_id: i32 = sqlx::query_scalar(
        "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
             output_path, total_size, remaining_size, client_status, state, artist_id)
         VALUES ($1, 'RESETHASH', 'torrent', 'Made Up Band - First', '/downloads/First', 10, 0,
                 'completed', 'imported', $2)
         RETURNING id",
    )
    .bind(client)
    .bind(artist_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tracked_download_albums (tracked_download_id, album_id, position)
         VALUES ($1, $2, 0)",
    )
    .bind(tracked_download_id)
    .bind(album_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO reflinked_sources (library_path, source_dev, source_ino, source_size,
                                        library_dev, library_ino)
         VALUES ($1, 1, 2, 10, 1, 3)",
    )
    .bind(track_file.to_string_lossy().into_owned())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO commands (name, body) VALUES ('RefreshArtist', jsonb_build_object('artistId', $1::int4)),
                                                  ('RssSync', '{}')",
    )
    .bind(artist_id)
    .execute(pool)
    .await
    .unwrap();
    Seeded {
        track_file,
        tracked_download_id,
    }
}

async fn count(pool: &PgPool, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Every music record [`seed`] made, by table, to compare before and
/// after.
async fn music_records(pool: &PgPool) -> Vec<(&'static str, i64)> {
    let mut counts = Vec::new();
    for table in [
        "artists",
        "artist_metadata",
        "albums",
        "album_releases",
        "tracks",
        "track_files",
        "music_extra_files",
        "music_history",
        "music_folder_albums",
        "tracked_download_albums",
    ] {
        counts.push((table, count(pool, table).await));
    }
    counts
}

/// The backup folder set to `folder`.
async fn backups_in(pool: &PgPool, folder: &Path) {
    denkeeper_db::client_settings::save_general_settings(
        pool,
        &json!({"backupFolder": folder.to_string_lossy()}),
    )
    .await
    .unwrap();
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_reset_page_counts_and_queues_only_once_confirmed(pool: PgPool) {
    setup(&pool).await;
    let disk = tempfile::tempdir().unwrap();
    seed(&pool, disk.path()).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let page = signed_in(&app, "GET", "/system/libraryreset", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for row in [
        "<td class=\"narrow nowrap\">1</td><td>artists</td>",
        "<td class=\"narrow nowrap\">1</td><td>track file records</td>",
        "<td class=\"narrow nowrap\">1</td><td>lyric and other extra file records</td>",
        "<td class=\"narrow nowrap\">1</td><td>metadata file records</td>",
        "<td class=\"narrow nowrap\">1</td><td>music history entries</td>",
        "<td class=\"narrow nowrap\">1</td><td>Music &#62; Library Import albums</td>",
    ] {
        assert!(
            page.body.contains(row),
            "the page counts what goes ({row}): {}",
            page.body
        );
    }
    assert!(
        page.body
            .contains("1 tracked music download(s) lose their link"),
        "the page counts the linked downloads: {}",
        page.body
    );
    assert!(
        page.body.contains("/system/libraryreset"),
        "System's menu and the form name the page: {}",
        page.body
    );

    let before = music_records(&pool).await;
    for typed in ["", "reset music", "RESET"] {
        let refused = signed_in(
            &app,
            "POST",
            "/system/libraryreset",
            &cookie,
            Some(&format!("confirmation={typed}")),
        )
        .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
        assert!(
            refused.body.contains("Type RESET MUSIC to confirm"),
            "the page says what to type: {}",
            refused.body
        );
    }
    assert_eq!(
        count(&pool, "commands WHERE name = 'ResetMusicLibrary'").await,
        0,
        "nothing is queued without the exact text"
    );
    assert_eq!(music_records(&pool).await, before, "and nothing is removed");

    let queued = signed_in(
        &app,
        "POST",
        "/system/libraryreset",
        &cookie,
        Some("confirmation=RESET+MUSIC"),
    )
    .await;
    assert_eq!(queued.status, StatusCode::SEE_OTHER, "{}", queued.body);
    assert_eq!(
        queued.location.as_deref(),
        Some("/system/tasks?queued=ResetMusicLibrary"),
        "the reset is shown on System > Tasks"
    );
    let (confirmation, exclusive, disk_access): (Option<String>, bool, bool) = sqlx::query_as(
        "SELECT body->>'confirmation', is_exclusive, requires_disk_access FROM commands
         WHERE name = 'ResetMusicLibrary' AND status = 'queued'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        confirmation.as_deref(),
        Some("RESET MUSIC"),
        "the command carries the confirmation"
    );
    assert!(
        exclusive && disk_access,
        "the reset runs alone, holding the disk lock"
    );
    assert_eq!(
        music_records(&pool).await,
        before,
        "queuing removes nothing yet"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_reset_removes_the_music_records_and_keeps_files_and_settings(pool: PgPool) {
    setup(&pool).await;
    let disk = tempfile::tempdir().unwrap();
    let seeded = seed(&pool, disk.path()).await;
    let backups = disk.path().join("backups");
    backups_in(&pool, &backups).await;
    let config = disk.path().join("config.toml");
    std::fs::write(&config, b"# config").unwrap();
    let kept_before = (
        count(&pool, "root_folders WHERE library = 'music'").await,
        count(&pool, "music_quality_profiles").await,
        count(&pool, "music_metadata_profiles").await,
        count(&pool, "music_import_list_exclusions").await,
        count(&pool, "reflinked_sources").await,
    );

    let message = denkeeper_server::music_library_reset::reset_music_library(
        &pool,
        Sources {
            config: Some(config),
            dump: None,
        },
    )
    .await
    .unwrap()
    .unwrap_or_default();
    assert!(
        message.contains("1 artists, 1 albums and 1 track files removed"),
        "the message counts what went: {message}"
    );

    for (table, left) in music_records(&pool).await {
        assert_eq!(left, 0, "{table} is emptied");
    }
    for table in [
        "music_blocklist",
        "music_pending_releases",
        "music_library_leftovers",
    ] {
        assert_eq!(count(&pool, table).await, 0, "{table} is emptied");
    }
    assert_eq!(
        (
            count(&pool, "root_folders WHERE library = 'music'").await,
            count(&pool, "music_quality_profiles").await,
            count(&pool, "music_metadata_profiles").await,
            count(&pool, "music_import_list_exclusions").await,
            count(&pool, "reflinked_sources").await,
        ),
        kept_before,
        "root folders, profiles, exclusions and reflinks' records stay"
    );
    let artist: Option<i32> =
        sqlx::query_scalar("SELECT artist_id FROM tracked_downloads WHERE id = $1")
            .bind(seeded.tracked_download_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(artist, None, "the download stays, without its artist");
    assert!(
        seeded.track_file.is_file(),
        "the track file stays on disk: {}",
        seeded.track_file.display()
    );
    let statuses: Vec<(String, String)> = sqlx::query_as(
        "SELECT name, status FROM commands WHERE name IN ('RefreshArtist', 'RssSync')
             ORDER BY name",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        statuses,
        [
            ("RefreshArtist".to_owned(), "cancelled".to_owned()),
            ("RssSync".to_owned(), "queued".to_owned()),
        ],
        "the artist's queued refresh is cancelled, other work stays queued"
    );
    let written: Vec<_> = std::fs::read_dir(backups.join("manual"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        written.len() == 1 && written[0].ends_with(".zip"),
        "a manual backup is written first: {written:?}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_reset_whose_backup_fails_changes_nothing(pool: PgPool) {
    setup(&pool).await;
    let disk = tempfile::tempdir().unwrap();
    seed(&pool, disk.path()).await;
    // In the test's folder: the default one is relative to the working
    // directory when there is no config file.
    backups_in(&pool, &disk.path().join("backups")).await;
    let before = music_records(&pool).await;
    let commands_before = count(&pool, "commands WHERE status = 'queued'").await;
    let folders = TestFolders::new();
    let registry = denkeeper_server::commands::registry(pool.clone(), None, None, folders.cloned());
    let definition = registry.get("ResetMusicLibrary").unwrap();

    // Queued by its name alone: refused.
    let unconfirmed = definition
        .start(command("ResetMusicLibrary", json!({})))
        .await
        .unwrap_err();
    assert!(
        unconfirmed.message.contains("RESET MUSIC"),
        "{}",
        unconfirmed.message
    );

    // As the worker runs it here: no config file and no database dump,
    // so there is nothing to back up.
    let nothing = definition
        .start(command(
            "ResetMusicLibrary",
            json!({"confirmation": "RESET MUSIC"}),
        ))
        .await
        .unwrap_err();
    assert!(
        nothing
            .message
            .starts_with("Backup failed, nothing was reset"),
        "{}",
        nothing.message
    );

    // A backup folder that can't be made: under a file.
    let blocker = disk.path().join("not-a-folder");
    std::fs::write(&blocker, b"x").unwrap();
    backups_in(&pool, &blocker.join("backups")).await;
    let config = disk.path().join("config.toml");
    std::fs::write(&config, b"# config").unwrap();
    let unwritable = denkeeper_server::music_library_reset::reset_music_library(
        &pool,
        Sources {
            config: Some(config),
            dump: None,
        },
    )
    .await
    .unwrap_err();
    assert!(
        unwritable
            .message
            .starts_with("Backup failed, nothing was reset"),
        "{}",
        unwritable.message
    );

    assert_eq!(
        music_records(&pool).await,
        before,
        "no music record is removed"
    );
    assert_eq!(
        count(&pool, "commands WHERE status = 'queued'").await,
        commands_before,
        "no queued command is cancelled"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_reset_waits_for_library_import_to_finish_adding(pool: PgPool) {
    setup(&pool).await;
    let disk = tempfile::tempdir().unwrap();
    seed(&pool, disk.path()).await;
    sqlx::query("UPDATE music_folder_albums SET status = 'adding'")
        .execute(&pool)
        .await
        .unwrap();
    let before = music_records(&pool).await;
    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;

    let refused = signed_in(
        &app,
        "POST",
        "/system/libraryreset",
        &cookie,
        Some("confirmation=RESET+MUSIC"),
    )
    .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert!(
        refused.body.contains("Library Import is adding albums"),
        "{}",
        refused.body
    );

    let backups = disk.path().join("backups");
    backups_in(&pool, &backups).await;
    let config = disk.path().join("config.toml");
    std::fs::write(&config, b"# config").unwrap();
    let error = denkeeper_server::music_library_reset::reset_music_library(
        &pool,
        Sources {
            config: Some(config),
            dump: None,
        },
    )
    .await
    .unwrap_err();
    assert!(
        error.message.contains("Library Import is adding albums"),
        "{}",
        error.message
    );
    assert!(!backups.exists(), "a refused reset takes no backup");
    assert_eq!(music_records(&pool).await, before, "nothing is removed");
}

/// A music import list as the reset tests need it, `on` or off.
fn music_list(name: &str, on: bool, quality: i32, metadata: i32) -> MusicImportListDefinition {
    MusicImportListDefinition {
        name: name.to_owned(),
        implementation: "LidarrLists".to_owned(),
        config_contract: "LidarrListsSettings".to_owned(),
        settings: serde_json::Map::new(),
        enable_automatic_add: on,
        should_monitor: "entireArtist".to_owned(),
        should_monitor_existing: false,
        should_search: true,
        root_folder_path: "/music".to_owned(),
        monitor_new_items: "all".to_owned(),
        quality_profile_id: quality,
        metadata_profile_id: metadata,
        tags: Vec::new(),
    }
}

/// The music lists by name: whether automatic add is on, and whether
/// the reset paused them.
async fn music_lists(pool: &PgPool) -> Vec<(String, bool, bool)> {
    sqlx::query_as(
        "SELECT name, enable_automatic_add, paused_by_reset FROM music_import_lists ORDER BY name",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The reset pauses the music import lists that were on, and only those
/// (TV's stay on), so a list sync doesn't add the artists back before
/// Library Import has listed them; Music > Library Import says so and
/// turns exactly those back on with one button; a list turned on by hand
/// loses its mark. A download whose file the library had isn't offered
/// on Activity > Cleanup as removed from the library.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_reset_pauses_the_music_lists_until_library_import_turns_them_on(pool: PgPool) {
    setup(&pool).await;
    let disk = tempfile::tempdir().unwrap();
    let seeded = seed(&pool, disk.path()).await;
    sqlx::query(
        "INSERT INTO download_files (tracked_download_id, relative_path, size, state,
                                     track_file_id)
         VALUES ($1, '01 One.flac', 10, 'imported', (SELECT id FROM track_files))",
    )
    .bind(seeded.tracked_download_id)
    .execute(&pool)
    .await
    .unwrap();
    let quality = denkeeper_db::music::music_quality_profiles(&pool)
        .await
        .unwrap()[0]
        .id;
    let metadata = denkeeper_db::music::music_metadata_profiles(&pool)
        .await
        .unwrap()[0]
        .id;
    let mut ids = Vec::new();
    for (name, on) in [("Off", false), ("On", true), ("Other", true)] {
        ids.push(
            denkeeper_db::music::insert_music_import_list(
                &pool,
                &music_list(name, on, quality, metadata),
            )
            .await
            .unwrap(),
        );
    }
    sqlx::query(
        "INSERT INTO import_lists (name, implementation, config_contract, enable_automatic_add,
                                   quality_profile_id, root_folder_path)
         VALUES ('TV', 'PlexImport', 'PlexListSettings', true,
                 (SELECT min(id) FROM quality_profiles), '/tv')",
    )
    .execute(&pool)
    .await
    .unwrap();
    backups_in(&pool, &disk.path().join("backups")).await;
    let config = disk.path().join("config.toml");
    std::fs::write(&config, b"# config").unwrap();

    let message = denkeeper_server::music_library_reset::reset_music_library(
        &pool,
        Sources {
            config: Some(config),
            dump: None,
        },
    )
    .await
    .unwrap()
    .unwrap_or_default();
    assert!(
        message.contains("2 music import lists paused"),
        "the message says the lists were paused: {message}"
    );
    let paused = |name: &str, on: bool, mark: bool| (name.to_owned(), on, mark);
    assert_eq!(
        music_lists(&pool).await,
        [
            paused("Off", false, false),
            paused("On", false, true),
            paused("Other", false, true)
        ],
        "the lists that were on are off and marked"
    );
    assert_eq!(
        count(&pool, "import_lists WHERE enable_automatic_add").await,
        1,
        "the TV list stays on"
    );

    // Its file's track file is forgotten, but the download isn't taken
    // for removed from the library.
    let client: i32 =
        sqlx::query_scalar("SELECT download_client_id FROM tracked_downloads WHERE id = $1")
            .bind(seeded.tracked_download_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let outcomes = denkeeper_db::downloads::download_outcomes(&pool, client)
        .await
        .unwrap();
    assert_eq!(outcomes.len(), 1, "{outcomes:?}");
    assert_eq!(
        (outcomes[0].imported, outcomes[0].in_library),
        (1, 1),
        "the imported file still counts as in the library: {outcomes:?}"
    );

    // Turned on by hand: no longer the reset's to turn on.
    let mut connection = pool.acquire().await.unwrap();
    assert!(
        denkeeper_db::music::update_music_import_list(
            &mut connection,
            ids[2],
            &music_list("Other", true, quality, metadata),
        )
        .await
        .unwrap(),
        "the list is saved"
    );
    drop(connection);
    assert_eq!(
        music_lists(&pool).await[2],
        paused("Other", true, false),
        "the list turned on by hand loses its mark"
    );

    let app = app(&pool, "");
    let cookie = sign_in(&app, false).await;
    let page = signed_in(&app, "GET", "/music/libraryimport", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        page.body.contains(
            "1 import lists were paused by the library reset. Turn them back on once your albums are added."
        ),
        "Library Import says so: {}",
        page.body
    );
    let resumed = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some("action=resumeLists"),
    )
    .await;
    assert_eq!(resumed.status, StatusCode::SEE_OTHER, "{}", resumed.body);
    assert_eq!(
        resumed.location.as_deref(),
        Some("/music/libraryimport?notice=listsResumed&count=1"),
        "back to the page, saying how many"
    );
    assert_eq!(
        music_lists(&pool).await,
        [
            paused("Off", false, false),
            paused("On", true, false),
            paused("Other", true, false)
        ],
        "exactly the paused list is on again, its mark gone"
    );
    let page = signed_in(&app, "GET", "/music/libraryimport", &cookie, None).await;
    assert!(
        !page.body.contains("paused by the library reset"),
        "the notice is gone: {}",
        page.body
    );
}

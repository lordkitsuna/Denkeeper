//! Rescans of an artist's files.

use axum::http::StatusCode;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::command;
use denkeeper_test_support::http::send;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{app_with_folders, rescan_library, tagged_flac};

/// Lidarr's `UpdateTrackFileService` on `ArtistScannedEvent`: with the
/// album release date as the file date, a rescan of the artist dates
/// its files by their album's release.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_rescan_dates_the_artists_files_by_release(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (_music, artist, artist_path) = rescan_library(&pool, &server_folders).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let track = artist_path.join("First (2001)/01 One.flac");
    std::fs::create_dir_all(track.parent().unwrap()).unwrap();
    tagged_flac(&track, "Made Up Band", "First", "One", 1);
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let rescan = |body: Value| {
        let registry = &registry;
        async move {
            registry
                .get("RescanFolders")
                .unwrap()
                .start(command("RescanFolders", body))
                .await
                .unwrap()
        }
    };
    let folders = json!({"folders": [artist_path.display().to_string()]});
    rescan(folders).await;
    let recorded: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM track_files WHERE path = $1 AND album_id IS NOT NULL",
    )
    .bind(track.to_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(recorded, 1, "the file is the album's");

    let mut media = send(&app, "GET", "/api/v1/config/mediamanagement", None)
        .await
        .body;
    media["fileDate"] = json!("albumReleaseDate");
    let saved = send(&app, "PUT", "/api/v1/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let released: chrono::NaiveDate =
        sqlx::query_scalar("SELECT release_date FROM albums WHERE title = 'First'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let wanted = u64::try_from(
        released
            .and_time(chrono::NaiveTime::MIN)
            .and_utc()
            .timestamp(),
    )
    .unwrap();
    let modified = || {
        std::fs::metadata(&track)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    assert_ne!(modified(), wanted, "written now, not in {released}");
    rescan(json!({"artistIds": [artist]})).await;
    assert_eq!(modified(), wanted, "dated by First's release, {released}");
}

/// `RescanFolders` naming artists and no folders (the recycle bin's
/// restore sends it) reads those artists' folders, not every root
/// folder's.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_rescan_of_artists_alone_reads_only_their_folders(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (music, artist, artist_path) = rescan_library(&pool, &server_folders).await;
    let track = artist_path.join("First (2001)/01 One.flac");
    std::fs::create_dir_all(track.parent().unwrap()).unwrap();
    tagged_flac(&track, "Made Up Band", "First", "One", 1);
    let elsewhere = music.path().join("Elsewhere/01 One.flac");
    std::fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    tagged_flac(&elsewhere, "Made Up Band", "First", "One", 1);
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let scanned = registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let recorded: Vec<(String, bool)> =
        sqlx::query_as("SELECT path, album_id IS NOT NULL FROM track_files ORDER BY path")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        recorded,
        [(track.display().to_string(), true)],
        "only the artist's folder was read: {scanned:?}"
    );
}

/// A track file linked from a disk that went offline: Lidarr's `GetFiles`
/// lists a broken link without reading it, so the scan keeps its record
/// rather than deleting it as missing from disk.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_rescan_keeps_a_track_file_behind_a_broken_link(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (_music, _artist, artist_path) = rescan_library(&pool, &server_folders).await;
    let other_disk = tempfile::tempdir().unwrap();
    let target = other_disk.path().join("01 One.flac");
    tagged_flac(&target, "Made Up Band", "First", "One", 1);
    let album = artist_path.join("First (2001)");
    std::fs::create_dir_all(&album).unwrap();
    let linked = album.join("01 One.flac");
    std::os::unix::fs::symlink(&target, &linked).unwrap();
    let plain = album.join("02 Two.flac");
    tagged_flac(&plain, "Made Up Band", "First", "Two", 2);
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let rescan = || async {
        registry
            .get("RescanFolders")
            .unwrap()
            .start(command(
                "RescanFolders",
                json!({"folders": [artist_path.display().to_string()]}),
            ))
            .await
            .unwrap()
    };
    let recorded = || async {
        sqlx::query_scalar::<_, String>("SELECT path FROM track_files ORDER BY path")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let scanned = rescan().await;
    let both = [linked.display().to_string(), plain.display().to_string()];
    assert_eq!(recorded().await, both, "both files recorded: {scanned:?}");

    // The other disk goes offline.
    std::fs::remove_file(&target).unwrap();
    let scanned = rescan().await;
    assert_eq!(
        scanned.as_deref(),
        Some("0 track files imported, 0 unmapped, 0 updated, 0 removed")
    );
    assert_eq!(
        recorded().await,
        both,
        "the record behind the broken link is kept"
    );
    let deleted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM music_history WHERE event_type = 'trackFileDeleted'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(deleted, 0, "no deletion in the history");
}

/// An extra linked from another disk is read through its link, as the
/// track files are: the scan keeps its record, and keeps it still once
/// the link is broken (the disk offline). Only an extra gone from the
/// folder loses its record.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_rescan_keeps_a_linked_extra_and_one_behind_a_broken_link(pool: PgPool) {
    let server_folders = TestFolders::new();
    let (_music, artist, artist_path) = rescan_library(&pool, &server_folders).await;
    let album = artist_path.join("First (2001)");
    std::fs::create_dir_all(&album).unwrap();
    tagged_flac(
        &album.join("01 One.flac"),
        "Made Up Band",
        "First",
        "One",
        1,
    );
    let other_disk = tempfile::tempdir().unwrap();
    let target = other_disk.path().join("booklet.pdf");
    std::fs::write(&target, b"booklet").unwrap();
    let linked = album.join("booklet.pdf");
    std::os::unix::fs::symlink(&target, &linked).unwrap();
    sqlx::query(
        "INSERT INTO music_extra_files (artist_id, kind, relative_path, extension)
         VALUES ($1, 'other', 'First (2001)/booklet.pdf', '.pdf')",
    )
    .bind(i32::try_from(artist).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let rescan = || async {
        registry
            .get("RescanFolders")
            .unwrap()
            .start(command(
                "RescanFolders",
                // The artist named, as an artist's rescan names it: the
                // extras are checked once its scan is done (Lidarr's
                // `ArtistScannedEvent`), which a scan of folders alone skips.
                json!({"folders": [artist_path.display().to_string()], "artistIds": [artist]}),
            ))
            .await
            .unwrap()
    };
    let recorded = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT relative_path FROM music_extra_files WHERE kind = 'other'",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };

    let scanned = rescan().await;
    assert_eq!(
        recorded().await,
        ["First (2001)/booklet.pdf"],
        "the linked extra is on disk: {scanned:?}"
    );
    // The other disk goes offline.
    std::fs::remove_file(&target).unwrap();
    let scanned = rescan().await;
    assert_eq!(
        recorded().await,
        ["First (2001)/booklet.pdf"],
        "the record behind the broken link is kept: {scanned:?}"
    );
    // The link itself goes: the extra is gone.
    std::fs::remove_file(&linked).unwrap();
    let scanned = rescan().await;
    assert!(
        recorded().await.is_empty(),
        "an extra gone from the folder is forgotten: {scanned:?}"
    );
}

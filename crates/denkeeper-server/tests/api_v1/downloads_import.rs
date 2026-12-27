//! Finished downloads imported, and the library they fill scanned,
//! wanted, renamed, rescanned and imported into by hand; replacing
//! albums, cue sheet images and leftover folders.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use denkeeper_db::commands::Registry;
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_fakes::webhook::FakeReceiver;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_server::folders::Folders;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{ARTIST, command};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;
use tempfile::TempDir;

use crate::{
    SPEC, app, app_with_folders, delivered, music_hook, rescan_library, serve_artist, tagged_flac,
};

/// What [`imported_artist`] sets up.
struct Imported {
    server_folders: TestFolders,
    app: Router,
    hook: FakeReceiver,
    /// Serves the artist to the app's MusicBrainz client.
    _musicbrainz: FakeMusicBrainz,
    /// The root folder.
    _music: TempDir,
    artist: i64,
    artist_path: PathBuf,
    _nzb_folder: TempDir,
    _watch_folder: TempDir,
    /// The blackhole's.
    client_id: i32,
    downloads: Downloads,
}

/// What the finished download tests share: the fake MusicBrainz
/// artist added under a music root folder and refreshed, the music's
/// Webhook, tracks renamed on import, and a usenet blackhole keeping
/// what it downloads.
async fn imported_artist(pool: PgPool) -> Imported {
    let server_folders = TestFolders::new();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
        server_folders.cloned(),
    );
    let app = app_with_folders(pool.clone(), Some(client), &server_folders);
    let hook = music_hook(&app).await;
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    let artist_path = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["renameTracks"] = json!(true);
    send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Music,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Music drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: false,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let downloads = Downloads {
        pool,
        server_folders: server_folders.cloned(),
        watch_folder: watch_folder.path().to_owned(),
    };
    Imported {
        server_folders,
        app,
        hook,
        _musicbrainz: fake,
        _music: music,
        artist,
        artist_path,
        _nzb_folder: nzb_folder,
        _watch_folder: watch_folder,
        client_id,
        downloads,
    }
}

/// Downloads finishing in the blackhole's watch folder, with what
/// became of them.
#[derive(Clone)]
struct Downloads {
    pool: PgPool,
    server_folders: Folders,
    watch_folder: PathBuf,
}

impl Downloads {
    /// A download in the watch folder with its files, tracked by the
    /// poll, then finished: its tracked download's id and its folder.
    async fn finish(
        self,
        title: &'static str,
        files: &'static [(&'static str, &'static str, u32)],
    ) -> (i32, PathBuf) {
        let Self {
            pool,
            server_folders,
            watch_folder,
        } = self;
        let folder = watch_folder.join(title);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("info.txt"), b"notes").unwrap();
        for (album, title, number) in files {
            let path = folder.join(format!("0{number} {title}.flac"));
            tagged_flac(&path, "Made Up Band", album, title, *number);
        }
        denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
            .await
            .unwrap();
        let tracked_id: i32 = sqlx::query_scalar(
            "UPDATE tracked_downloads SET state = 'importPending' WHERE title = $1
             RETURNING id",
        )
        .bind(title)
        .fetch_one(&pool)
        .await
        .unwrap();
        (tracked_id, folder)
    }

    /// A tracked download's state, status and status messages.
    async fn outcome(self, tracked_id: i32) -> (String, String, Value) {
        let pool = self.pool;
        sqlx::query_as::<_, (String, String, Value)>(
            "SELECT state, status, status_messages FROM tracked_downloads WHERE id = $1",
        )
        .bind(tracked_id)
        .fetch_one(&pool)
        .await
        .unwrap()
    }

    /// The music history's events and their tracks, oldest first.
    async fn events(self) -> Vec<(String, Option<i32>)> {
        let pool = self.pool;
        sqlx::query_as::<_, (String, Option<i32>)>(
            "SELECT event_type::text, track_id FROM music_history ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    }
}

/// What [`finished_music_downloads_are_imported_failed_or_left_pending`]
/// changes, without its checks: First imported, half of Second failed
/// and a download with no audio left pending.
async fn finish_three_downloads(
    pool: &PgPool,
    server_folders: &TestFolders,
    client_id: i32,
    downloads: &Downloads,
) {
    use denkeeper_server::music_import::music_import_download::process_music_imports;
    downloads
        .clone()
        .finish(
            "Made Up Band - First (2001) [FLAC]",
            &[("First", "One", 1), ("First", "Two", 2)],
        )
        .await;
    process_music_imports(pool, server_folders, client_id)
        .await
        .unwrap();
    downloads
        .clone()
        .finish(
            "Made Up Band - Second (2005) [FLAC]",
            &[("Second", "One", 1)],
        )
        .await;
    process_music_imports(pool, server_folders, client_id)
        .await
        .unwrap();
    downloads
        .clone()
        .finish("Made Up Band - First (2001) [MP3]", &[])
        .await;
    process_music_imports(pool, server_folders, client_id)
        .await
        .unwrap();
}

/// What [`a_downloaded_albums_scan_imports_a_folder_with_its_extras`]
/// changes, without its checks: extras and Kodi's and WDTV's files
/// turned on, Second's folder scanned in, and the scans that fail.
async fn scan_second(app: &Router, pool: &PgPool, server_folders: &TestFolders) {
    use denkeeper_server::music_import::downloaded_albums_scan::run_downloaded_albums_scan;
    let outside = tempfile::tempdir().unwrap();
    let scanned = outside.path().join("Made Up Band - Second (2005) [FLAC]");
    std::fs::create_dir_all(&scanned).unwrap();
    std::fs::write(scanned.join("info.txt"), b"notes").unwrap();
    let mut settings = send(app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["importExtraFiles"] = json!(true);
    settings["extraFileExtensions"] = json!("lrc, .srt");
    send(
        app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    for index in [0, 2] {
        let mut consumer = send(app, "GET", "/api/v1/metadata", None).await.body[index].clone();
        consumer["enable"] = json!(true);
        let id = consumer["id"].clone();
        send(
            app,
            "PUT",
            &format!("/api/v1/metadata/{id}"),
            Some(consumer),
        )
        .await;
    }
    std::fs::write(scanned.join("01 One.lrc"), b"[00:01.00]la").unwrap();
    std::fs::write(scanned.join("02 Two.srt"), b"1").unwrap();
    for (title, number) in [("One", 1), ("Two", 2)] {
        tagged_flac(
            &scanned.join(format!("0{number} {title}.flac")),
            "Made Up Band",
            "Second",
            title,
            number,
        );
    }
    let scan = move |body: Value| async move {
        run_downloaded_albums_scan(pool, server_folders, &command("DownloadedAlbumsScan", body))
            .await
    };
    scan(json!({"path": scanned.display().to_string()}))
        .await
        .unwrap();
    let nobody = outside.path().join("Nobody Here - Nothing (2010) [FLAC]");
    std::fs::create_dir_all(&nobody).unwrap();
    tagged_flac(
        &nobody.join("01 One.flac"),
        "Nobody Here",
        "Nothing",
        "One",
        1,
    );
    scan(json!({"Path": nobody.display().to_string(), "importMode": "Copy"}))
        .await
        .unwrap_err();
    scan(json!({"path": "/nowhere/at/all"})).await.unwrap_err();
    scan(json!({})).await.unwrap_err();
}

/// What [`wanted_albums_and_renamed_files_follow_the_music_library`]
/// changes, without its checks: First's second file deleted, the
/// artist on the Lossless profile with Second's first file below its
/// cutoff, the cutoff unmet search run with Second's failed download
/// and without, and the artist's files renamed to a new track format.
async fn lose_a_file_and_rename(
    app: &Router,
    pool: &PgPool,
    server_folders: &TestFolders,
    artist: i64,
) {
    let files = send(
        app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    let lost = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|file| {
            file["path"]
                .as_str()
                .unwrap()
                .ends_with("First - 02 - Two.flac")
        })
        .unwrap()["id"]
        .clone();
    send(app, "DELETE", &format!("/api/v1/trackfile/{lost}"), None).await;
    let lossless: i32 =
        sqlx::query_scalar("SELECT id FROM music_quality_profiles WHERE name = 'Lossless'")
            .fetch_one(pool)
            .await
            .unwrap();
    sqlx::query("UPDATE artists SET quality_profile_id = $1")
        .bind(lossless)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE track_files SET quality_id = 4 WHERE path LIKE '%Second - 01 - One.flac'")
        .execute(pool)
        .await
        .unwrap();
    denkeeper_server::music_search::music_search_commands::cutoff_unmet_album_search(
        pool,
        &command("CutoffUnmetAlbumSearch", json!({})),
    )
    .await
    .unwrap();
    sqlx::query(
        "DELETE FROM tracked_downloads WHERE title = 'Made Up Band - Second (2005) [FLAC]'",
    )
    .execute(pool)
    .await
    .unwrap();
    denkeeper_server::music_search::music_search_commands::cutoff_unmet_album_search(
        pool,
        &command("CutoffUnmetAlbumSearch", json!({})),
    )
    .await
    .unwrap();
    let mut naming = send(app, "GET", "/api/v1/config/naming", None).await.body;
    naming["standardTrackFormat"] =
        json!("{Album Title} ({Release Year})/{track:00} {Track Title}");
    send(app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    let previews = send(
        app,
        "GET",
        &format!("/api/v1/rename?artistId={artist}"),
        None,
    )
    .await;
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let one = previews.body[2]["trackFileId"].clone();
    registry
        .get("RenameFiles")
        .unwrap()
        .start(command(
            "RenameFiles",
            json!({"artistId": artist, "files": [one]}),
        ))
        .await
        .unwrap();
    registry
        .get("RenameArtist")
        .unwrap()
        .start(command("RenameArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
}

/// Finished downloads: a whole album imported, half of one failed
/// with the albums' history saying so, one with no audio left pending.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn finished_music_downloads_are_imported_failed_or_left_pending(pool: PgPool) {
    let Imported {
        server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist: _,
        artist_path,
        _nzb_folder,
        _watch_folder,
        client_id,
        downloads,
    } = imported_artist(pool.clone()).await;
    use denkeeper_server::music_import::music_import_download::process_music_imports;
    let finish = |title: &'static str, files: &'static [(&'static str, &'static str, u32)]| {
        downloads.clone().finish(title, files)
    };
    let outcome = |tracked_id: i32| downloads.clone().outcome(tracked_id);
    let events = || downloads.clone().events();

    // The whole album: imported, its files moved under their names.
    let (whole, folder) = finish(
        "Made Up Band - First (2001) [FLAC]",
        &[("First", "One", 1), ("First", "Two", 2)],
    )
    .await;
    assert_eq!(
        process_music_imports(&pool, &server_folders, client_id)
            .await
            .unwrap(),
        1
    );
    assert_eq!(outcome(whole).await.0, "imported");
    let album_folder = artist_path.join("First (2001)");
    for (title, number) in [("One", 1), ("Two", 2)] {
        assert!(
            album_folder
                .join(format!("Made Up Band - First - 0{number} - {title}.flac"))
                .is_file(),
            "{title} in the library"
        );
        assert!(
            !folder.join(format!("0{number} {title}.flac")).exists(),
            "a usenet download's file is moved"
        );
    }
    let kinds: Vec<String> = events().await.into_iter().map(|(kind, _)| kind).collect();
    assert_eq!(
        kinds,
        ["trackFileImported", "trackFileImported", "downloadImported"]
    );
    let settled: Vec<(String, String)> = sqlx::query_as(
        "SELECT relative_path, state FROM download_files WHERE tracked_download_id = $1
         ORDER BY relative_path",
    )
    .bind(whole)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        settled,
        [
            ("01 One.flac".to_owned(), "imported".to_owned()),
            ("02 Two.flac".to_owned(), "imported".to_owned())
        ]
    );
    // Each keeps the track file it became, for the cleanup (D181).
    let kept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM download_files f JOIN track_files t ON t.id = f.track_file_id
         WHERE f.tracked_download_id = $1",
    )
    .bind(whole)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept, 2);

    // Half an album: the file is rejected, the download failed with the
    // albums' history saying so; the queue shows Lidarr's state.
    let (half, _) = finish(
        "Made Up Band - Second (2005) [FLAC]",
        &[("Second", "One", 1)],
    )
    .await;
    assert_eq!(
        process_music_imports(&pool, &server_folders, client_id)
            .await
            .unwrap(),
        0
    );
    let (state, status, messages) = outcome(half).await;
    assert_eq!(
        (state.as_str(), status.as_str()),
        ("importFailed", "warning")
    );
    assert_eq!(
        messages[0]["title"],
        "One or more tracks expected in this release were not imported or missing from the release"
    );
    assert_eq!(messages[1]["title"], "01 One.flac");
    assert_eq!(messages[1]["messages"], json!(["Has missing tracks"]));
    let incomplete: Vec<(String, String)> = sqlx::query_as(
        "SELECT source_title, data->>'statusMessages' FROM music_history
         WHERE event_type = 'albumImportIncomplete'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(incomplete.len(), 1);
    assert_eq!(incomplete[0].0, "Made Up Band - Second (2005) [FLAC]");
    assert!(
        incomplete[0].1.contains("Has missing tracks"),
        "{}",
        incomplete[0].1
    );
    let queue = send(&app, "GET", "/api/v1/queue", None).await;
    let failed = queue.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["title"] == "Made Up Band - Second (2005) [FLAC]")
        .unwrap()
        .clone();
    assert_eq!(failed["trackedDownloadState"], "importFailed");
    SPEC.check("get", "/api/v1/queue", queue.status, &queue.body);

    // No audio files: still pending, with Lidarr's warning.
    let (empty, folder) = finish("Made Up Band - First (2001) [MP3]", &[]).await;
    assert_eq!(
        process_music_imports(&pool, &server_folders, client_id)
            .await
            .unwrap(),
        0
    );
    let (state, status, messages) = outcome(empty).await;
    assert_eq!(
        (state.as_str(), status.as_str()),
        ("importPending", "warning")
    );
    assert_eq!(
        messages[0]["messages"],
        json!([format!(
            "No files found are eligible for import in {}",
            folder.display()
        )])
    );
}

/// Lidarr's `DownloadedAlbumsScan`, after the finished downloads.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_downloaded_albums_scan_imports_a_folder_with_its_extras(pool: PgPool) {
    let Imported {
        server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist: _,
        artist_path,
        _nzb_folder,
        _watch_folder,
        client_id,
        downloads,
    } = imported_artist(pool.clone()).await;
    finish_three_downloads(&pool, &server_folders, client_id, &downloads).await;

    // `DownloadedAlbumsScan`: a folder of the artist's imported, the folder
    // gone once only other files are left; an unknown artist's and a
    // missing path say why.
    use denkeeper_server::music_import::downloaded_albums_scan::run_downloaded_albums_scan;
    let outside = tempfile::tempdir().unwrap();
    let scanned = outside.path().join("Made Up Band - Second (2005) [FLAC]");
    std::fs::create_dir_all(&scanned).unwrap();
    std::fs::write(scanned.join("info.txt"), b"notes").unwrap();
    // Extras named after a track come with it when the settings ask.
    let mut settings = send(&app, "GET", "/api/v5/settings/mediamanagement", None)
        .await
        .body;
    settings["importExtraFiles"] = json!(true);
    settings["extraFileExtensions"] = json!("lrc, .srt");
    let saved = send(
        &app,
        "PUT",
        "/api/v5/settings/mediamanagement/1",
        Some(settings),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    // Kodi's and WDTV's files come with imports and scans.
    for index in [0, 2] {
        let mut consumer = send(&app, "GET", "/api/v1/metadata", None).await.body[index].clone();
        consumer["enable"] = json!(true);
        let id = consumer["id"].clone();
        let saved = send(
            &app,
            "PUT",
            &format!("/api/v1/metadata/{id}"),
            Some(consumer),
        )
        .await;
        assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    }
    std::fs::write(scanned.join("01 One.lrc"), b"[00:01.00]la").unwrap();
    std::fs::write(scanned.join("02 Two.srt"), b"1").unwrap();
    for (title, number) in [("One", 1), ("Two", 2)] {
        tagged_flac(
            &scanned.join(format!("0{number} {title}.flac")),
            "Made Up Band",
            "Second",
            title,
            number,
        );
    }
    let scan = |body: Value| {
        let pool = pool.clone();
        let server_folders = server_folders.cloned();
        async move {
            run_downloaded_albums_scan(
                &pool,
                &server_folders,
                &command("DownloadedAlbumsScan", body),
            )
            .await
        }
    };
    let done = scan(json!({"path": scanned.display().to_string()})).await;
    assert_eq!(done.unwrap().as_deref(), Some("Imported 2 track file(s)"));
    assert!(
        artist_path
            .join("Second (2005)/Made Up Band - Second - 02 - Two.flac")
            .is_file(),
        "the scan places the second track under the naming format"
    );
    assert!(!scanned.exists(), "moved, the folder deleted");
    let extras = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, String, bool)>(
                "SELECT kind, relative_path, track_file_id IS NOT NULL FROM music_extra_files
                 WHERE kind <> 'metadata' ORDER BY relative_path",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(
        extras().await,
        [
            (
                "lyric".to_owned(),
                "Second (2005)/Made Up Band - Second - 01 - One.lrc".to_owned(),
                true
            ),
            (
                "other".to_owned(),
                "Second (2005)/Made Up Band - Second - 02 - Two.srt".to_owned(),
                true
            ),
        ]
    );
    assert!(
        artist_path
            .join("Second (2005)/Made Up Band - Second - 01 - One.lrc")
            .is_file(),
        "the track's lyrics follow it into the album folder under its new name"
    );
    // The import made the album's folder: its `album.nfo`; each file's
    // WDTV `.xml`. The artist's folder was there: no `artist.nfo` yet.
    let album_nfo = std::fs::read_to_string(artist_path.join("Second (2005)/album.nfo")).unwrap();
    assert!(
        album_nfo.starts_with("<album>\n  <title>Second</title>"),
        "{album_nfo}"
    );
    let track_xml = std::fs::read_to_string(
        artist_path.join("Second (2005)/Made Up Band - Second - 01 - One.xml"),
    )
    .unwrap();
    assert!(
        track_xml.contains("<track_name>One</track_name>"),
        "{track_xml}"
    );
    assert!(
        !artist_path.join("artist.nfo").exists(),
        "the artist's folder was already there, so the import writes no artist.nfo"
    );
    // Images come from covers kept under the shared `MediaCover` folder,
    // which other tests in this binary write for the same ids: left out.
    let metadata = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, String)>(
                "SELECT metadata_type, relative_path FROM music_extra_files
                 WHERE kind = 'metadata' AND metadata_type NOT LIKE '%Image'
                 ORDER BY relative_path",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(metadata().await.len(), 3, "{:?}", metadata().await);
    let nobody = outside.path().join("Nobody Here - Nothing (2010) [FLAC]");
    std::fs::create_dir_all(&nobody).unwrap();
    tagged_flac(
        &nobody.join("01 One.flac"),
        "Nobody Here",
        "Nothing",
        "One",
        1,
    );
    let unknown = scan(json!({"Path": nobody.display().to_string(), "importMode": "Copy"})).await;
    assert_eq!(
        unknown.unwrap_err().message,
        "Failed to import: Unknown Artist"
    );
    let missing = scan(json!({"path": "/nowhere/at/all"})).await;
    assert_eq!(
        missing.unwrap_err().message,
        "Folder/File specified for import scan [/nowhere/at/all] doesn't exist"
    );
    assert_eq!(
        scan(json!({})).await.unwrap_err().message,
        "A path must be provided"
    );
}

/// Lidarr's Wanted lists and renames, after the finished downloads and
/// the scan, and the Webhook's events.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn wanted_albums_and_renamed_files_follow_the_music_library(pool: PgPool) {
    let Imported {
        server_folders,
        app,
        hook,
        _musicbrainz,
        _music,
        artist,
        artist_path,
        _nzb_folder,
        _watch_folder,
        client_id,
        downloads,
    } = imported_artist(pool.clone()).await;
    finish_three_downloads(&pool, &server_folders, client_id, &downloads).await;
    scan_second(&app, &pool, &server_folders).await;
    let extras = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, String, bool)>(
                "SELECT kind, relative_path, track_file_id IS NOT NULL FROM music_extra_files
                 WHERE kind <> 'metadata' ORDER BY relative_path",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };

    // Lidarr's Wanted lists: an album that lost a track file is missing;
    // one with a file below its artist's profile's cutoff is cutoff
    // unmet, and `CutoffUnmetAlbumSearch` searches it.
    let spec: &Spec = &SPEC;
    let nothing = send(&app, "GET", "/api/v1/wanted/missing", None).await;
    assert_eq!(nothing.status, StatusCode::OK, "{}", nothing.body);
    spec.check(
        "get",
        "/api/v1/wanted/missing",
        nothing.status,
        &nothing.body,
    );
    assert_eq!(nothing.body["totalRecords"], 0, "{}", nothing.body);
    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    let lost = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|file| {
            file["path"]
                .as_str()
                .unwrap()
                .ends_with("First - 02 - Two.flac")
        })
        .unwrap()["id"]
        .clone();
    let deleted = send(&app, "DELETE", &format!("/api/v1/trackfile/{lost}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    let missing = send(
        &app,
        "GET",
        "/api/v1/wanted/missing?includeArtist=true&sortKey=albums.title&sortDirection=ascending",
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/wanted/missing",
        missing.status,
        &missing.body,
    );
    assert_eq!(missing.body["totalRecords"], 1);
    assert_eq!(missing.body["sortKey"], "albums.title");
    assert_eq!(missing.body["sortDirection"], "ascending");
    let first = &missing.body["records"][0];
    assert_eq!(first["title"], "First");
    assert_eq!(first["artist"]["artistName"], "Made Up Band");
    assert_eq!(first["statistics"]["trackFileCount"], 1);
    let by_id = send(
        &app,
        "GET",
        &format!("/api/v1/wanted/missing/{}", first["id"]),
        None,
    )
    .await;
    assert_eq!(by_id.status, StatusCode::OK);
    assert_eq!(by_id.body["title"], "First");
    let unmonitored = send(&app, "GET", "/api/v1/wanted/missing?monitored=false", None).await;
    assert!(
        unmonitored.body["records"]
            .as_array()
            .unwrap()
            .iter()
            .all(|record| record["title"] != "First"),
        "a monitored album isn't among the unmonitored"
    );

    let none_below = send(&app, "GET", "/api/v1/wanted/cutoff", None).await;
    spec.check(
        "get",
        "/api/v1/wanted/cutoff",
        none_below.status,
        &none_below.body,
    );
    assert_eq!(none_below.body["totalRecords"], 0, "{}", none_below.body);
    let lossless: i32 =
        sqlx::query_scalar("SELECT id FROM music_quality_profiles WHERE name = 'Lossless'")
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query("UPDATE artists SET quality_profile_id = $1")
        .bind(lossless)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE track_files SET quality_id = 4 WHERE path LIKE '%Second - 01 - One.flac'")
        .execute(&pool)
        .await
        .unwrap();
    let below = send(&app, "GET", "/api/v1/wanted/cutoff", None).await;
    spec.check("get", "/api/v1/wanted/cutoff", below.status, &below.body);
    assert_eq!(below.body["totalRecords"], 1, "{}", below.body);
    assert_eq!(below.body["sortKey"], "releaseDate");
    assert_eq!(below.body["sortDirection"], "descending");
    assert_eq!(below.body["records"][0]["title"], "Second");
    assert!(
        below.body["records"][0].get("artist").is_none(),
        "the cutoff list leaves the album's artist out: {}",
        below.body
    );
    let search = || {
        let pool = pool.clone();
        async move {
            denkeeper_server::music_search::music_search_commands::cutoff_unmet_album_search(
                &pool,
                &command("CutoffUnmetAlbumSearch", json!({})),
            )
            .await
            .unwrap()
        }
    };
    assert_eq!(
        search().await.as_deref(),
        Some("Completed search for 0 albums. 0 reports downloaded."),
        "the album's failed download is still queued"
    );
    sqlx::query(
        "DELETE FROM tracked_downloads WHERE title = 'Made Up Band - Second (2005) [FLAC]'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        search().await.as_deref(),
        Some("Completed search for 1 albums. 0 reports downloaded.")
    );

    // Renaming: a new track format previews each file's new place (by
    // album and track, newest first), `RenameFiles` moves one file with
    // its history and `RenameArtist` the rest; the old folders go.
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["standardTrackFormat"] =
        json!("{Album Title} ({Release Year})/{track:00} {Track Title}");
    let saved = send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let previews = send(
        &app,
        "GET",
        &format!("/api/v1/rename?artistId={artist}"),
        None,
    )
    .await;
    assert_eq!(previews.status, StatusCode::OK, "{}", previews.body);
    spec.check("get", "/api/v1/rename", previews.status, &previews.body);
    let listed: Vec<(String, Value)> = previews
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|preview| {
            (
                preview["newPath"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches(artist_path.to_str().unwrap())
                    .to_owned(),
                preview["trackNumbers"].clone(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("/Second (2005)/02 Two.flac".to_owned(), json!([2])),
            ("/Second (2005)/01 One.flac".to_owned(), json!([1])),
            ("/First (2001)/01 One.flac".to_owned(), json!([1])),
        ]
    );
    let first_album = previews.body[2]["albumId"].clone();
    let one_album = send(
        &app,
        "GET",
        &format!("/api/v1/rename?artistId={artist}&albumId={first_album}"),
        None,
    )
    .await;
    assert_eq!(one_album.body.as_array().unwrap().len(), 1);
    let nobody = send(&app, "GET", "/api/v1/rename?artistId=999", None).await;
    assert_eq!(nobody.status, StatusCode::NOT_FOUND);

    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let one = previews.body[2]["trackFileId"].clone();
    let renamed = registry
        .get("RenameFiles")
        .unwrap()
        .start(command(
            "RenameFiles",
            json!({"artistId": artist, "files": [one]}),
        ))
        .await
        .unwrap();
    assert_eq!(
        renamed.as_deref(),
        Some("1 selected track files renamed for Made Up Band")
    );
    assert!(
        artist_path.join("First (2001)/01 One.flac").is_file(),
        "renaming the selected file gives it the new format's name"
    );
    assert!(
        !artist_path
            .join("First (2001)/Made Up Band - First - 01 - One.flac")
            .exists(),
        "the renamed file leaves nothing under its old name"
    );
    let history: Vec<(String, String)> = sqlx::query_as(
        "SELECT data->>'sourcePath', data->>'path' FROM music_history
         WHERE event_type = 'trackFileRenamed'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(history.len(), 1);
    assert!(
        history[0]
            .0
            .ends_with("First (2001)/Made Up Band - First - 01 - One.flac"),
        "the rename's history keeps the old path: {:?}",
        history[0]
    );
    assert!(
        history[0].1.ends_with("First (2001)/01 One.flac"),
        "the rename's history keeps the new path: {:?}",
        history[0]
    );
    let all = registry
        .get("RenameArtist")
        .unwrap()
        .start(command("RenameArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    assert_eq!(
        all.as_deref(),
        Some("2 track files renamed for Made Up Band")
    );
    assert!(
        artist_path.join("Second (2005)/02 Two.flac").is_file(),
        "renaming the whole artist renames its other album's file too"
    );
    // The extras follow their files' new names, the metadata too.
    assert!(
        artist_path.join("Second (2005)/01 One.xml").is_file(),
        "the metadata file follows its track's new name"
    );
    assert!(
        !artist_path
            .join("Second (2005)/Made Up Band - Second - 01 - One.xml")
            .exists(),
        "the metadata file leaves nothing under its old name"
    );
    assert!(
        artist_path.join("Second (2005)/album.nfo").is_file(),
        "the album's own metadata file stays in place"
    );
    assert!(
        artist_path.join("Second (2005)/01 One.lrc").is_file(),
        "the lyrics follow their track's new name"
    );
    assert!(
        artist_path.join("Second (2005)/02 Two.srt").is_file(),
        "the subtitle follows its track's new name"
    );
    assert_eq!(
        extras()
            .await
            .into_iter()
            .map(|(_, path, _)| path)
            .collect::<Vec<_>>(),
        ["Second (2005)/01 One.lrc", "Second (2005)/02 Two.srt"]
    );
    let left = send(
        &app,
        "GET",
        &format!("/api/v1/rename?artistId={artist}"),
        None,
    )
    .await;
    assert_eq!(left.body, json!([]), "everything in its place");
    let paths: Vec<String> = sqlx::query_scalar("SELECT path FROM track_files ORDER BY path")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert!(
        paths
            .iter()
            .all(|path| path.ends_with(" One.flac") || path.ends_with(" Two.flac")),
        "every track file has its renamed path: {:?}",
        paths
    );
    assert!(
        paths.iter().all(|path| !path.contains("Made Up Band - ")),
        "{paths:?}"
    );

    // The music's Webhook heard Lidarr's events: the add, each finished
    // download's albums imported, the incomplete one, the renames.
    let bodies = delivered(&pool, &hook).await;
    let mut events: Vec<&str> = bodies
        .iter()
        .map(|body| body["eventType"].as_str().unwrap())
        .collect();
    events.dedup();
    for event in ["ArtistAdd", "Download", "ImportFailure", "Rename"] {
        assert!(events.contains(&event), "{event} in {events:?}");
    }
    let import = bodies
        .iter()
        .find(|body| body["eventType"] == "Download")
        .unwrap();
    assert_eq!(import["artist"]["id"], artist);
    assert_eq!(import["album"]["title"], "First");
    assert_eq!(import["isUpgrade"], false);
    assert_eq!(import["downloadClient"], "Music drop");
    assert_eq!(import["downloadClientType"], "UsenetBlackhole");
    assert!(
        !import["trackFiles"].as_array().unwrap().is_empty(),
        "the import event lists the track files it imported: {}",
        import
    );
    assert_eq!(
        import["tracks"].as_array().unwrap().len(),
        import["trackFiles"].as_array().unwrap().len()
    );
    let failure = bodies
        .iter()
        .find(|body| body["eventType"] == "ImportFailure")
        .unwrap();
    assert_eq!(failure.get("artist"), None, "{failure}");
    let rename = bodies
        .iter()
        .find(|body| body["eventType"] == "Rename")
        .unwrap();
    assert!(
        rename["renamedTrackFiles"][0]["previousPath"].is_string(),
        "{rename}"
    );
}

/// Rescans, an album edited and manual imports, after the finished
/// downloads, the scan, the lost file and the renames.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn rescans_and_manual_imports_match_the_music_library_again(pool: PgPool) {
    let Imported {
        server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist,
        artist_path,
        _nzb_folder,
        _watch_folder,
        client_id,
        downloads,
    } = imported_artist(pool.clone()).await;
    finish_three_downloads(&pool, &server_folders, client_id, &downloads).await;
    scan_second(&app, &pool, &server_folders).await;
    lose_a_file_and_rename(&app, &pool, &server_folders, artist).await;
    let finish = |title: &'static str, files: &'static [(&'static str, &'static str, u32)]| {
        downloads.clone().finish(title, files)
    };
    let outcome = |tracked_id: i32| downloads.clone().outcome(tracked_id);
    let spec: &Spec = &SPEC;
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let extras = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, String, bool)>(
                "SELECT kind, relative_path, track_file_id IS NOT NULL FROM music_extra_files
                 WHERE kind <> 'metadata' ORDER BY relative_path",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    // Images come from covers kept under the shared `MediaCover` folder,
    // which other tests in this binary write for the same ids: left out.
    let metadata = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, String)>(
                "SELECT metadata_type, relative_path FROM music_extra_files
                 WHERE kind = 'metadata' AND metadata_type NOT LIKE '%Image'
                 ORDER BY relative_path",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };

    // `RescanFolders`: a file put in the artist's folder is imported where
    // it is, one gone from disk forgets its record (with history), one no
    // track matches is kept unmapped and a hidden folder is left alone; a
    // second scan finds nothing new.
    tagged_flac(
        &artist_path.join("First (2001)/02 Two.flac"),
        "Made Up Band",
        "First",
        "Two",
        2,
    );
    std::fs::remove_file(artist_path.join("Second (2005)/02 Two.flac")).unwrap();
    std::fs::remove_file(artist_path.join("Second (2005)/01 One.lrc")).unwrap();
    std::fs::write(artist_path.join("Stray.mp3"), b"not really audio").unwrap();
    std::fs::create_dir_all(artist_path.join(".hidden")).unwrap();
    tagged_flac(
        &artist_path.join(".hidden/01 One.flac"),
        "Made Up Band",
        "First",
        "One",
        1,
    );
    let rescan = json!({"folders": [artist_path.display().to_string()], "artistIds": [artist]});
    let scanned = registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", rescan.clone()))
        .await
        .unwrap();
    assert_eq!(
        scanned.as_deref(),
        Some("1 track files imported, 1 unmapped, 0 updated, 1 removed")
    );
    let recorded: Vec<(String, bool)> =
        sqlx::query_as("SELECT f.path, f.album_id IS NOT NULL FROM track_files f ORDER BY f.path")
            .fetch_all(&pool)
            .await
            .unwrap();
    let recorded: Vec<(String, bool)> = recorded
        .into_iter()
        .map(|(path, mapped)| {
            (
                path.trim_start_matches(artist_path.to_str().unwrap())
                    .to_owned(),
                mapped,
            )
        })
        .collect();
    assert_eq!(
        recorded,
        [
            ("/First (2001)/01 One.flac".to_owned(), true),
            ("/First (2001)/02 Two.flac".to_owned(), true),
            ("/Second (2005)/01 One.flac".to_owned(), true),
            ("/Stray.mp3".to_owned(), false),
        ]
    );
    // D182: the album's other file, matched again with the new one,
    // keeps the media info its tags gave.
    let kept: Option<String> = sqlx::query_scalar(
        "SELECT media_info->>'audioFormat' FROM track_files WHERE path LIKE '%First (2001)/01 One.flac'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept.as_deref(), Some("Flac Audio"));
    let missing: Vec<String> = sqlx::query_scalar(
        "SELECT data->>'reason' FROM music_history WHERE event_type = 'trackFileDeleted'
         AND source_title LIKE '%Second (2005)/02 Two.flac'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(missing, ["MissingFromDisk"]);
    // The missing file's extra goes with it (no recycle bin: deleted);
    // the extra gone from disk is forgotten.
    assert!(
        !artist_path.join("Second (2005)/02 Two.srt").exists(),
        "the missing file's subtitle is deleted with it"
    );
    assert!(
        !artist_path.join("Second (2005)/02 Two.xml").exists(),
        "the missing file's metadata file is deleted with it"
    );
    assert_eq!(extras().await, []);
    // The scan writes what the consumers want: the artist's NFO, each
    // album's, each file's `.xml`.
    let artist_nfo = std::fs::read_to_string(artist_path.join("artist.nfo")).unwrap();
    assert!(
        artist_nfo.contains("<name>Made Up Band</name>"),
        "{artist_nfo}"
    );
    assert!(
        artist_path.join("First (2001)/album.nfo").is_file(),
        "the album's metadata file is written for the album folder"
    );
    assert!(
        artist_path.join("First (2001)/02 Two.xml").is_file(),
        "each track's metadata file is written beside it"
    );
    let recorded: Vec<(String, String)> = metadata().await;
    let expected = [
        ("TrackMetadata", "First (2001)/01 One.xml"),
        ("TrackMetadata", "First (2001)/02 Two.xml"),
        ("AlbumMetadata", "First (2001)/album.nfo"),
        ("TrackMetadata", "Second (2005)/01 One.xml"),
        ("AlbumMetadata", "Second (2005)/album.nfo"),
        ("ArtistMetadata", "artist.nfo"),
    ];
    assert_eq!(
        recorded,
        expected.map(|(kind, path)| (kind.to_owned(), path.to_owned()))
    );
    // An image put in by hand is recorded by the next scan as Kodi's.
    std::fs::write(artist_path.join("fanart.jpg"), b"image").unwrap();
    let again = registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", rescan))
        .await
        .unwrap();
    assert_eq!(
        again.as_deref(),
        Some("0 track files imported, 0 unmapped, 0 updated, 0 removed")
    );
    let fanart: Option<String> = sqlx::query_scalar(
        "SELECT metadata_type FROM music_extra_files WHERE relative_path = 'fanart.jpg'",
    )
    .fetch_optional(&pool)
    .await
    .unwrap();
    assert_eq!(fanart.as_deref(), Some("ArtistImage"));

    // An album whose releases all become acceptable again loses its
    // files' tracks until the scan queued for the artist's folder
    // matches them again (Lidarr's `AlbumEditedService`).
    let first_album: i32 = sqlx::query_scalar("SELECT id FROM albums WHERE title = 'First'")
        .fetch_one(&pool)
        .await
        .unwrap();
    for ok in [false, true] {
        let put = send(
            &app,
            "PUT",
            &format!("/api/v1/album/{first_album}"),
            Some(json!({"anyReleaseOk": ok})),
        )
        .await;
        assert_eq!(put.status, StatusCode::ACCEPTED, "{}", put.body);
    }
    let linked = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM tracks t
                 JOIN album_releases r ON r.id = t.album_release_id
                 WHERE r.album_id = $1 AND t.track_file_id IS NOT NULL",
            )
            .bind(first_album)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(linked().await, 0);
    let queued: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'RescanFolders' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        queued,
        json!({"folders": [artist_path.display().to_string()], "filter": "matched",
               "addNewArtists": false, "artistIds": null})
    );
    let rematched = registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", queued))
        .await
        .unwrap();
    assert_eq!(
        rematched.as_deref(),
        Some("2 track files imported, 0 unmapped, 0 updated, 0 removed")
    );
    assert_eq!(linked().await, 2);

    // Manual import: a folder's files decided with the artist its name
    // gives (the album's library files listed after them when they're
    // kept), a single file, a path or download that isn't there; the
    // user's match decided again.
    let offered = tempfile::tempdir().unwrap();
    let folder = offered.path().join("Made Up Band - Second (2005) [FLAC]");
    std::fs::create_dir_all(&folder).unwrap();
    for (title, number) in [("One", 1), ("Two", 2)] {
        tagged_flac(
            &folder.join(format!("0{number} {title}.flac")),
            "Made Up Band",
            "Second",
            title,
            number,
        );
    }
    // The path as a query value (spaces and brackets escaped).
    let query_path = |path: &std::path::Path| {
        path.display()
            .to_string()
            .replace(' ', "%20")
            .replace('[', "%5B")
            .replace(']', "%5D")
    };
    let listed = send(
        &app,
        "GET",
        &format!("/api/v1/manualimport?folder={}", query_path(&folder)),
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    spec.check("get", "/api/v1/manualimport", listed.status, &listed.body);
    let items = listed.body.as_array().unwrap();
    let second: i32 = sqlx::query_scalar("SELECT id FROM albums WHERE title = 'Second'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let summary: Vec<(String, Value, Value, usize, Value)> = items
        .iter()
        .map(|item| {
            (
                item["name"].as_str().unwrap().to_owned(),
                item["artist"]["id"].clone(),
                item["album"]["id"].clone(),
                item["tracks"].as_array().unwrap().len(),
                item["rejections"].clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                "01 One".to_owned(),
                json!(artist),
                json!(second),
                1,
                json!([])
            ),
            (
                "02 Two".to_owned(),
                json!(artist),
                json!(second),
                1,
                json!([])
            ),
        ]
    );
    assert_eq!(items[1]["quality"]["quality"]["name"], "FLAC");
    assert_eq!(items[1]["audioTags"]["albumTitle"], "Second");
    assert_eq!(items[1]["replaceExistingFiles"], true);
    let kept = send(
        &app,
        "GET",
        &format!(
            "/api/v1/manualimport?folder={}&replaceExistingFiles=false",
            query_path(&folder)
        ),
        None,
    )
    .await;
    let additional: Vec<&Value> = kept
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["additionalFile"] == true)
        .collect();
    assert_eq!(additional.len(), 1, "{}", kept.body);
    assert!(
        additional[0]["path"]
            .as_str()
            .unwrap()
            .starts_with(artist_path.to_str().unwrap()),
        "the extra item is the file already in the artist's folder: {}",
        kept.body
    );
    let one_file = folder.join("02 Two.flac");
    let single = send(
        &app,
        "GET",
        &format!("/api/v1/manualimport?folder={}", query_path(&one_file)),
        None,
    )
    .await;
    assert_eq!(single.body.as_array().unwrap().len(), 1);
    assert_eq!(single.body[0]["album"]["id"], json!(second));
    for nothing in [
        "/api/v1/manualimport?folder=/nowhere/at/all",
        "/api/v1/manualimport?downloadId=UNKNOWN",
    ] {
        assert_eq!(send(&app, "GET", nothing, None).await.body, json!([]));
    }
    let release = items[1]["albumReleaseId"].clone();
    let reprocessed = send(
        &app,
        "POST",
        "/api/v1/manualimport",
        Some(json!([{
            "path": one_file.display().to_string(), "artistId": artist, "albumId": second,
            "albumReleaseId": release, "quality": {"quality": {"id": 0}, "revision": {"version": 1}},
            "replaceExistingFiles": false
        }])),
    )
    .await;
    assert_eq!(
        reprocessed.status,
        StatusCode::ACCEPTED,
        "{}",
        reprocessed.body
    );
    // The album's library file is counted (and listed after): with it
    // the release is complete. Replacing it would leave one file of two
    // ("Has missing tracks", as Lidarr's).
    assert_eq!(reprocessed.body.as_array().unwrap().len(), 2);
    assert_eq!(reprocessed.body[1]["additionalFile"], true);
    assert_eq!(reprocessed.body[0]["tracks"][0]["title"], "Two");
    assert_eq!(
        reprocessed.body[0]["quality"]["quality"]["name"], "FLAC",
        "an unknown quality is the file's"
    );
    assert_eq!(reprocessed.body[0]["rejections"], json!([]));

    // `ManualImport` for music: a file matched by hand is copied in; a
    // download's files brought in by hand import the download and its
    // folder goes once only other files are left.
    let track_of = |album: &'static str, title: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (i32, i32, i32)>(
                "SELECT al.id, r.id, t.id FROM tracks t
                 JOIN album_releases r ON r.id = t.album_release_id AND r.monitored
                 JOIN albums al ON al.id = r.album_id
                 WHERE al.title = $1 AND t.title = $2",
            )
            .bind(album)
            .bind(title)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let manual = |files: Value, mode: &'static str| {
        let registry = &registry;
        async move {
            registry
                .get("ManualImport")
                .unwrap()
                .start(command(
                    "ManualImport",
                    json!({"files": files, "importMode": mode, "replaceExistingFiles": true}),
                ))
                .await
                .unwrap()
        }
    };
    let (album, release, track) = track_of("Second", "Two").await;
    let copied = manual(
        json!([{"path": one_file.display().to_string(), "artistId": artist, "albumId": album,
                "albumReleaseId": release, "trackIds": [track],
                "quality": {"quality": {"id": 6}, "revision": {"version": 1}}}]),
        "copy",
    )
    .await;
    assert_eq!(copied.as_deref(), Some("Imported 1 track file(s)"));
    assert!(
        artist_path.join("Second (2005)/02 Two.flac").is_file(),
        "a copy import places the track in the album folder"
    );
    assert!(one_file.is_file(), "copied");
    let (by_hand, by_hand_folder) = finish(
        "Made Up Band - First (2001) [WEB FLAC]",
        &[("First", "One", 1), ("First", "Two", 2)],
    )
    .await;
    let download_id: String =
        sqlx::query_scalar("SELECT download_id FROM tracked_downloads WHERE id = $1")
            .bind(by_hand)
            .fetch_one(&pool)
            .await
            .unwrap();
    let mut files = Vec::new();
    for (title, number) in [("One", 1), ("Two", 2)] {
        let (album, release, track) = track_of("First", title).await;
        files.push(json!({
            "path": by_hand_folder.join(format!("0{number} {title}.flac")).display().to_string(),
            "artistId": artist, "albumId": album, "albumReleaseId": release,
            "trackIds": [track], "downloadId": download_id,
        }));
    }
    let brought = manual(Value::Array(files), "auto").await;
    assert_eq!(brought.as_deref(), Some("Imported 2 track file(s)"));
    assert_eq!(outcome(by_hand).await.0, "imported");
    assert!(!by_hand_folder.exists(), "only the notes were left");
}

/// D206 for music: a track's `.xml` and an album's `album.nfo` kept under
/// their old names by a rename (files no row knows hold the new ones)
/// stay there with their rows through the next scan, which neither moves
/// them over those files nor writes there.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_metadata_never_takes_a_new_name_another_file_holds(pool: PgPool) {
    let Imported {
        server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist,
        artist_path,
        _nzb_folder,
        _watch_folder,
        client_id,
        downloads,
    } = imported_artist(pool.clone()).await;
    finish_three_downloads(&pool, &server_folders, client_id, &downloads).await;
    scan_second(&app, &pool, &server_folders).await;
    let (old_xml, old_nfo) = (
        "Second (2005)/Made Up Band - Second - 01 - One.xml",
        "Second (2005)/album.nfo",
    );
    let (new_xml, new_nfo) = ("Second/01 One.xml", "Second/album.nfo");
    let read = |relative: &str| {
        std::fs::read_to_string(artist_path.join(relative))
            .unwrap_or_else(|error| panic!("{relative}: {error}"))
    };
    assert!(
        read(old_xml).contains("<track_name>One</track_name>"),
        "the scan wrote the track's XML: {}",
        read(old_xml)
    );
    assert!(
        read(old_nfo).starts_with("<album>"),
        "the scan wrote the album's NFO: {}",
        read(old_nfo)
    );
    let recorded = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT relative_path FROM music_extra_files
                 WHERE metadata_type IN ('AlbumMetadata', 'TrackMetadata')",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    let on_old_names = |rows: &[String]| {
        [old_xml, old_nfo]
            .iter()
            .all(|old| rows.iter().any(|row| row == old))
            && [new_xml, new_nfo]
                .iter()
                .all(|new| rows.iter().all(|row| row != new))
    };

    // The album's new folder holds files no row knows at both new names.
    std::fs::create_dir_all(artist_path.join("Second")).unwrap();
    for taken in [new_xml, new_nfo] {
        std::fs::write(artist_path.join(taken), b"mine").unwrap();
    }
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["standardTrackFormat"] = json!("{Album Title}/{track:00} {Track Title}");
    send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    registry
        .get("RenameArtist")
        .unwrap()
        .start(command("RenameArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    assert!(
        artist_path.join("Second/01 One.flac").is_file(),
        "the rename moves the track into the album's new folder"
    );
    let rows = recorded().await;
    assert!(
        on_old_names(&rows),
        "the rename leaves both files' rows on their old names: {rows:?}"
    );

    let rescan = json!({"folders": [artist_path.display().to_string()], "artistIds": [artist]});
    registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", rescan))
        .await
        .unwrap();
    for taken in [new_xml, new_nfo] {
        assert_eq!(
            read(taken),
            "mine",
            "{taken}: the file at a metadata file's new name is neither replaced nor written over"
        );
    }
    assert!(
        read(old_xml).contains("<track_name>One</track_name>"),
        "the track's metadata stays under its old name: {}",
        read(old_xml)
    );
    assert!(
        read(old_nfo).starts_with("<album>"),
        "the album's metadata stays under its old name: {}",
        read(old_nfo)
    );
    let rows = recorded().await;
    assert!(
        on_old_names(&rows),
        "the scan leaves both files' rows on their old names: {rows:?}"
    );
}

/// An artist deleted while one of its downloads is in the client.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn deleting_an_artist_removes_its_downloads_from_the_client(pool: PgPool) {
    let Imported {
        server_folders: _server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist,
        artist_path: _,
        _nzb_folder,
        _watch_folder,
        client_id: _,
        downloads,
    } = imported_artist(pool.clone()).await;
    let finish = |title: &'static str, files: &'static [(&'static str, &'static str, u32)]| {
        downloads.clone().finish(title, files)
    };

    // Deleting the artist removes its downloads from the client (D188):
    // the command commits with the delete, so it finds the artist gone
    // and the download no longer in use (D192).
    let (tracked_id, waiting_folder) = finish(
        "Made Up Band - Second (2005) [FLAC]",
        &[("Second", "One", 1)],
    )
    .await;
    // Only Denkeeper's grabs go with their item (D212): this one was
    // grabbed, not just matched by the poll.
    sqlx::query("UPDATE tracked_downloads SET added = now() WHERE id = $1")
        .bind(tracked_id)
        .execute(&pool)
        .await
        .unwrap();
    let deleted = send(&app, "DELETE", &format!("/api/v1/artist/{artist}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    let body: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'RemoveDeletedDownloads' AND status = 'queued'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let message = denkeeper_server::downloads::cleanup::remove_deleted_downloads(
        &pool,
        &command("RemoveDeletedDownloads", body),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(message.starts_with("Removed "), "{message}");
    assert!(!waiting_folder.exists(), "{message}");
}

/// An import replacing an album's files keeps them until the new ones
/// are in (as D181's shows and movies): a download that can't be placed
/// leaves the album's files and records, with no recycle bin; one that is
/// placed replaces them, a file at a new name set aside and recycled
/// after the commit, the album's other files once all are in; a manual
/// import of the album's own file keeps it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_replacing_music_import_keeps_the_album_until_the_new_files_are_in(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::music_import::downloaded_albums_scan::run_downloaded_albums_scan;
    use std::path::{Path, PathBuf};
    let (_music, artist, artist_path) = rescan_library(&pool, &server_folders).await;
    sqlx::query("UPDATE music_naming_config SET rename_tracks = true WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    let album_folder = artist_path.join("First (2001)");
    std::fs::create_dir_all(&album_folder).unwrap();
    let old: Vec<PathBuf> = ["01 One.flac", "02 Two.flac"]
        .iter()
        .map(|name| album_folder.join(name))
        .collect();
    tagged_flac(&old[0], "Made Up Band", "First", "One", 1);
    tagged_flac(&old[1], "Made Up Band", "First", "Two", 2);
    let named: Vec<PathBuf> = ["01 - One", "02 - Two"]
        .iter()
        .map(|name| album_folder.join(format!("Made Up Band - First - {name}.flac")))
        .collect();
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    registry
        .get("RescanFolders")
        .unwrap()
        .start(command("RescanFolders", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let recorded = || {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (i32, String)>("SELECT id, path FROM track_files ORDER BY path")
                .fetch_all(&pool)
                .await
                .unwrap()
        }
    };
    let paths_of = |rows: &[(i32, String)]| -> Vec<String> {
        rows.iter().map(|(_, path)| path.clone()).collect()
    };
    let shown = |paths: &[PathBuf]| -> Vec<String> {
        paths
            .iter()
            .map(|path| path.display().to_string())
            .collect()
    };
    let before = recorded().await;
    assert_eq!(paths_of(&before), shown(&old), "the album's files");
    let download = |parent: &Path| {
        let folder = parent.join("Made Up Band - First (2001) [FLAC]");
        std::fs::create_dir_all(&folder).unwrap();
        for (title, number) in [("One", 1), ("Two", 2)] {
            let path = folder.join(format!("0{number} {title}.flac"));
            tagged_flac(&path, "Made Up Band", "First", title, number);
        }
        folder
    };
    let scan = |folder: PathBuf| {
        let pool = pool.clone();
        let server_folders = server_folders.cloned();
        async move {
            let body = json!({"path": folder.display().to_string()});
            run_downloaded_albums_scan(
                &pool,
                &server_folders,
                &command("DownloadedAlbumsScan", body),
            )
            .await
        }
    };

    // Files no one recorded at both new names: neither track can be
    // placed, and the album's files stay, records and all.
    for path in &named {
        std::fs::write(path, b"not ours").unwrap();
    }
    let outside = tempfile::tempdir().unwrap();
    let first = download(outside.path());
    let failed = scan(first.clone()).await.unwrap_err().message;
    assert!(failed.contains("A file already exists"), "{failed}");
    assert_eq!(recorded().await, before, "the records stay: {failed}");
    for path in &old {
        assert!(path.is_file(), "{} kept: {failed}", path.display());
    }
    for path in &named {
        assert_eq!(
            std::fs::read(path).unwrap(),
            b"not ours",
            "{} untouched",
            path.display()
        );
    }

    // Placed: each new file replaces its track's old one, recycled once
    // the new one is in.
    for path in &named {
        std::fs::remove_file(path).unwrap();
    }
    let bin = tempfile::tempdir().unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"recycleBin": bin.path().to_string_lossy()}),
    )
    .await
    .unwrap();
    let recycled = bin
        .path()
        .join(artist_path.file_name().unwrap())
        .join("First (2001)");
    let done = scan(first).await.unwrap();
    assert_eq!(
        done.as_deref(),
        Some("Imported 2 track file(s)"),
        "{done:?}"
    );
    let placed = recorded().await;
    assert_eq!(paths_of(&placed), shown(&named), "only the new files");
    for (path, name) in old.iter().zip(["01 One.flac", "02 Two.flac"]) {
        assert!(!path.exists(), "{} replaced", path.display());
        assert!(recycled.join(name).is_file(), "{name} recycled");
    }

    // Again, onto the same names, with a file of the album holding none
    // of the download's tracks: the files at the names are set aside and
    // recycled after each commit, the other file once all are in.
    let bonus = album_folder.join("bonus.flac");
    std::fs::write(&bonus, b"bonus").unwrap();
    sqlx::query(
        "INSERT INTO track_files (album_id, path, size, modified, quality_id)
         SELECT album_id, $1, 5, now(), quality_id FROM track_files LIMIT 1",
    )
    .bind(bonus.display().to_string())
    .execute(&pool)
    .await
    .unwrap();
    let again = tempfile::tempdir().unwrap();
    let done = scan(download(again.path())).await.unwrap();
    assert_eq!(
        done.as_deref(),
        Some("Imported 2 track file(s)"),
        "{done:?}"
    );
    let replaced = recorded().await;
    assert_eq!(paths_of(&replaced), shown(&named), "only the new files");
    assert!(
        replaced.iter().all(|row| !placed.contains(row)),
        "new records: {replaced:?} after {placed:?}"
    );
    for name in [
        "Made Up Band - First - 01 - One.flac",
        "Made Up Band - First - 02 - Two.flac",
        "bonus.flac",
    ] {
        assert!(recycled.join(name).is_file(), "{name} recycled");
    }
    for path in &named {
        assert!(path.is_file(), "{} placed", path.display());
    }
    assert!(!bonus.exists(), "the album's other file recycled");
    assert!(
        !album_folder.join(".replaced~").exists(),
        "nothing left set aside"
    );

    // A manual import of the album's own file, replacing the album's
    // files: the file stays and is recorded again, the album's other
    // file goes (Lidarr's "replace existing files").
    let (album, release, track) = sqlx::query_as::<_, (i32, i32, i32)>(
        "SELECT al.id, r.id, t.id FROM tracks t
         JOIN album_releases r ON r.id = t.album_release_id AND r.monitored
         JOIN albums al ON al.id = r.album_id
         WHERE al.title = 'First' AND t.title = 'One'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let files = json!([{"path": named[0].display().to_string(), "artistId": artist,
                        "albumId": album, "albumReleaseId": release, "trackIds": [track]}]);
    let imported = registry
        .get("ManualImport")
        .unwrap()
        .start(command(
            "ManualImport",
            json!({"files": files, "importMode": "auto", "replaceExistingFiles": true}),
        ))
        .await
        .unwrap();
    assert_eq!(
        imported.as_deref(),
        Some("Imported 1 track file(s)"),
        "{imported:?}"
    );
    assert!(named[0].is_file(), "the album's own file is kept");
    assert_eq!(
        paths_of(&recorded().await),
        shown(&named[..1]),
        "recorded again, the album's only file"
    );
    assert!(!named[1].exists(), "the album's other file replaced");
}

/// D181: a music import's leftover folder check (no audio left) never
/// deletes another library's folder, which holds no audio either.
/// A single-file album with its cue sheet (D191, 21e): the image cut
/// into FLAC tracks, imported as the album's, the cut files' folder gone
/// and the image left where it was.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_cue_sheet_image_is_cut_and_imported(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_server::music_import::downloaded_albums_scan::run_downloaded_albums_scan;
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        None,
        server_folders.cloned(),
    );
    let app = app_with_folders(pool.clone(), Some(client), &server_folders);
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
            "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let artist = added.body["id"].as_i64().unwrap();
    let artist_path = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["renameTracks"] = json!(true);
    send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;

    // Two seconds of 16-bit stereo cut into "One" and "Two", a second
    // each, as the fake's releases have them.
    let image = |folder: &std::path::Path, album: &str| {
        std::fs::create_dir_all(folder).unwrap();
        let frames: u32 = 44_100 * 2;
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + frames * 4).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(44_100u32.to_le_bytes());
        wav.extend((44_100u32 * 4).to_le_bytes());
        wav.extend(4u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend((frames * 4).to_le_bytes());
        for index in 0..frames * 2 {
            let sample = i16::try_from((index * 37) % 20_000).unwrap() - 10_000;
            wav.extend(sample.to_le_bytes());
        }
        std::fs::write(folder.join(format!("{album}.wav")), wav).unwrap();
        std::fs::write(
            folder.join(format!("{album}.cue")),
            format!(
                "PERFORMER \"Made Up Band\"\nTITLE \"{album}\"\nFILE \"{album}.wav\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"One\"\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    TITLE \"Two\"\n    INDEX 01 00:01:00\n"
            ),
        )
        .unwrap();
    };
    // The staging folders an import made, by their names (D192).
    let staging_left = |folder: &std::path::Path| {
        std::fs::read_dir(folder)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".denkeeper-split-")
            })
            .count()
    };
    let outside = tempfile::tempdir().unwrap();
    let scanned = outside.path().join("Made Up Band - First (2001) [FLAC]");
    image(&scanned, "First");
    // A folder of the staging name the download brings, here a link to
    // another folder holding the image's stem: never used or removed.
    let victim = tempfile::tempdir().unwrap();
    std::fs::create_dir(victim.path().join("First")).unwrap();
    std::fs::write(victim.path().join("First/keep.flac"), b"mine").unwrap();
    std::os::unix::fs::symlink(victim.path(), scanned.join(".denkeeper-split")).unwrap();
    let done = run_downloaded_albums_scan(
        &pool,
        &server_folders,
        &command(
            "DownloadedAlbumsScan",
            json!({"path": scanned.display().to_string()}),
        ),
    )
    .await;
    assert_eq!(done.unwrap().as_deref(), Some("Imported 2 track file(s)"));
    for name in [
        "Made Up Band - First - 01 - One.flac",
        "Made Up Band - First - 02 - Two.flac",
    ] {
        let path = artist_path.join("First (2001)").join(name);
        let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(bytes.starts_with(b"fLaC"), "{name}");
    }
    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await
    .body;
    assert_eq!(files.as_array().unwrap().len(), 2, "{files}");
    assert_eq!(files[0]["quality"]["quality"]["name"], "FLAC", "{files}");
    assert_eq!(staging_left(&scanned), 0, "the cut files' folder is gone");
    assert!(scanned.join("First.wav").is_file(), "the image is left");
    assert_eq!(
        std::fs::read(victim.path().join("First/keep.flac")).unwrap(),
        b"mine",
        "the download's own folder of the staging name is left alone"
    );
    assert!(
        std::fs::symlink_metadata(scanned.join(".denkeeper-split"))
            .unwrap()
            .file_type()
            .is_symlink(),
        "the download's own staging-named link is left as it was"
    );

    // A finished download holding an image: cut by the poll's import,
    // the image's row in `download_files` imported with a track file.
    use denkeeper_server::music_import::music_import_download::process_music_imports;
    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    let client_id = denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Music,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Music drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: false,
            remove_failed_downloads: false,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let title = "Made Up Band - Second (2005) [FLAC]";
    let downloaded = watch_folder.path().join(title);
    image(&downloaded, "Second");
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let tracked_id: i32 = sqlx::query_scalar(
        "UPDATE tracked_downloads SET state = 'importPending' WHERE title = $1 RETURNING id",
    )
    .bind(title)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        process_music_imports(&pool, &server_folders, client_id)
            .await
            .unwrap(),
        1
    );
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads WHERE id = $1")
        .bind(tracked_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "imported");
    assert!(
        artist_path
            .join("Second (2005)/Made Up Band - Second - 02 - Two.flac")
            .is_file(),
        "the tracked download's track is placed in the album folder"
    );
    let settled: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT relative_path, state, track_file_id IS NOT NULL FROM download_files
         WHERE tracked_download_id = $1",
    )
    .bind(tracked_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        settled,
        [("Second.wav".to_owned(), "imported".to_owned(), true)]
    );
    assert_eq!(
        staging_left(&downloaded),
        0,
        "the cut files' folder is gone"
    );
    assert!(downloaded.join("Second.wav").is_file(), "the image is left");
}

/// A scan naming a known download imports for the download's artist
/// whatever the folder is called, so a folder that is neither the
/// download's output folder nor named after the artist (one many
/// releases share) stays after the move, with what else is in it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_scan_for_a_download_leaves_a_folder_that_isnt_its_own(pool: PgPool) {
    use denkeeper_server::music_import::downloaded_albums_scan::run_downloaded_albums_scan;
    let Imported {
        server_folders,
        app: _app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist: _,
        artist_path,
        _nzb_folder,
        _watch_folder,
        client_id: _,
        downloads,
    } = imported_artist(pool.clone()).await;
    let (tracked_id, _) = downloads
        .finish("Made Up Band - First (2001) [FLAC]", &[])
        .await;
    let download_id: String =
        sqlx::query_scalar("SELECT download_id FROM tracked_downloads WHERE id = $1")
            .bind(tracked_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let outside = tempfile::tempdir().unwrap();
    let shared = outside.path().join("incoming");
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("notes.txt"), b"mine").unwrap();
    for (title, number) in [("One", 1), ("Two", 2)] {
        tagged_flac(
            &shared.join(format!("0{number} {title}.flac")),
            "Made Up Band",
            "First",
            title,
            number,
        );
    }
    let done = run_downloaded_albums_scan(
        &pool,
        &server_folders,
        &command(
            "DownloadedAlbumsScan",
            json!({"path": shared.display().to_string(), "downloadClientId": download_id,
                   "importMode": "move"}),
        ),
    )
    .await;
    assert_eq!(done.unwrap().as_deref(), Some("Imported 2 track file(s)"));
    assert!(
        artist_path
            .join("First (2001)/Made Up Band - First - 01 - One.flac")
            .is_file(),
        "the download's artist takes the tracks"
    );
    assert!(
        !shared.join("01 One.flac").exists(),
        "the track is moved out of the folder"
    );
    assert!(
        shared.join("notes.txt").is_file(),
        "the folder isn't the download's: it stays with what else is in it"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_music_import_never_deletes_another_librarys_folder(pool: PgPool) {
    use denkeeper_server::import::source_folder::{delete_if_done, delete_music_folder_if_done};
    let disk = tempfile::tempdir().unwrap();
    let movies = disk.path().join("movies");
    std::fs::create_dir_all(movies.join("A Film (2001)")).unwrap();
    std::fs::write(movies.join("A Film (2001)/a.mkv"), b"video").unwrap();
    sqlx::query("INSERT INTO root_folders (path, library) VALUES ($1, 'movies')")
        .bind(movies.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        !delete_music_folder_if_done(&pool, &movies).await.unwrap(),
        "a movies root folder is never deleted by a music import"
    );
    assert!(
        !delete_music_folder_if_done(&pool, disk.path())
            .await
            .unwrap(),
        "a folder no root folder belongs to is never deleted by a music import"
    );
    assert!(
        movies.join("A Film (2001)/a.mkv").is_file(),
        "the movie's file stays on disk"
    );

    let music = disk.path().join("music");
    std::fs::create_dir_all(music.join("Band")).unwrap();
    std::fs::write(music.join("Band/cover.jpg"), b"image").unwrap();
    let app = app(pool.clone());
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let added = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": music, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert!(
        !delete_if_done(&pool, &music).await.unwrap(),
        "a music root folder itself is never deleted"
    );
    assert!(
        music.join("Band/cover.jpg").is_file(),
        "the music root folder keeps its files"
    );
}

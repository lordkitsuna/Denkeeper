//! Approved track files imported, retagged and placed by an import script.

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_db::commands::Registry;
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{ARTIST, command};
use denkeeper_test_support::http::send;
use denkeeper_test_support::program::stand_in_program;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app_with_folders, delivered, music_hook, serve_artist, tagged_flac};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn approved_music_files_are_imported_as_lidarrs(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_profiles::upgradable::ProperDownloadTypes;
    use denkeeper_server::import::transfer::Mode;
    use denkeeper_server::music_import::music_import_approved::{
        ImportOptions, ImportedDownload, MusicImportResultType, import_approved_tracks,
    };
    use denkeeper_server::music_import::music_import_decision::{
        DownloadSource, MusicImportRequest, MusicImportSettings, music_import_decisions,
    };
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
    let artist_path = added.body["path"].as_str().unwrap().to_owned();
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

    let download = tempfile::tempdir().unwrap();
    let folder = download.path().join("Made Up Band - First");
    std::fs::create_dir_all(&folder).unwrap();
    let paths: Vec<std::path::PathBuf> = ["One", "Two"]
        .iter()
        .zip(1..)
        .map(|(title, number)| {
            let path = folder.join(format!("0{number} {title}.flac"));
            tagged_flac(&path, "Made Up Band", "First", title, number);
            path
        })
        .collect();
    let settings = MusicImportSettings {
        propers: ProperDownloadTypes::PreferAndUpgrade,
        minimum_free_space: None,
        working_folders: Vec::new(),
        fingerprinting: None,
    };
    let request = MusicImportRequest {
        download: Some(DownloadSource {
            title: "Made Up Band - First (2001) [FLAC]".to_owned(),
            download_id: "hash".to_owned(),
        }),
        new_download: true,
        ..MusicImportRequest::default()
    };
    let options = ImportOptions {
        replace_existing: false,
        download: Some(ImportedDownload {
            download_id: "hash",
            client_name: Some("Transmission"),
            client_type: Some("Transmission"),
            output_path: Some(&folder),
        }),
        mode: Mode::Copy,
        folder: None,
        cut_tracks: &[],
        always_rename: false,
        folders: &server_folders,
    };
    let decide = || music_import_decisions(&pool, paths.clone(), &request, &settings, 2026);
    let results = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    let types: Vec<MusicImportResultType> =
        results.iter().map(|result| result.result_type()).collect();
    assert_eq!(
        types,
        [
            MusicImportResultType::Imported,
            MusicImportResultType::Imported
        ]
    );
    let album_folder = std::path::Path::new(&artist_path).join("First (2001)");
    for (title, number) in [("One", 1), ("Two", 2)] {
        assert!(
            album_folder
                .join(format!("Made Up Band - First - 0{number} - {title}.flac"))
                .is_file(),
            "{title} named by the default format"
        );
    }
    assert!(paths.iter().all(|path| path.is_file()), "copied, not moved");

    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    let files = files.body.as_array().unwrap().clone();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0]["quality"]["quality"]["name"], "FLAC");
    let first_ids: Vec<i64> = files
        .iter()
        .map(|file| file["id"].as_i64().unwrap())
        .collect();
    let history = send(&app, "GET", "/api/v1/history?page=1&pageSize=20", None).await;
    let events: Vec<(&str, &str)> = history.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| {
            (
                record["eventType"].as_str().unwrap(),
                record["downloadId"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        events,
        [("trackFileImported", "hash"), ("trackFileImported", "hash")]
    );
    let imported = &history.body["records"][0]["data"];
    assert_eq!(imported["downloadClient"], "Transmission");
    assert!(
        imported["droppedPath"]
            .as_str()
            .unwrap()
            .contains("Made Up Band - First/"),
        "the downloaded file's path"
    );

    // The same files again replace the ones imported: their records go
    // with an upgrade's history, the names stay.
    let again = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    assert!(
        again
            .iter()
            .all(|result| result.result_type() == MusicImportResultType::Imported),
        "importing the same files again replaces the imported ones: {:?}",
        again
    );
    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    let ids: Vec<i64> = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().all(|id| !first_ids.contains(id)), "new records");
    assert!(
        album_folder
            .join("Made Up Band - First - 01 - One.flac")
            .is_file(),
        "the replacement keeps the named file in the album folder"
    );
    let deleted: Vec<String> = sqlx::query_scalar(
        "SELECT data->>'reason' FROM music_history WHERE event_type = 'trackFileDeleted'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(deleted, ["Upgrade", "Upgrade"]);

    // A file already in its place is recorded as it is, without history.
    let placed = album_folder.join("Made Up Band - First - 01 - One.flac");
    let in_place = music_import_decisions(
        &pool,
        vec![placed.clone()],
        &MusicImportRequest::default(),
        &settings,
        2026,
    )
    .await
    .unwrap();
    let kept = import_approved_tracks(
        &pool,
        in_place,
        &ImportOptions {
            download: None,
            ..options
        },
    )
    .await
    .unwrap();
    assert_eq!(
        kept[0].result_type(),
        MusicImportResultType::Imported,
        "{:?}",
        kept[0].errors
    );
    let paths_now: Vec<String> = sqlx::query_scalar("SELECT path FROM track_files ORDER BY path")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(paths_now.len(), 2);
    assert!(
        paths_now.contains(&placed.to_string_lossy().into_owned()),
        "the file imported in place keeps its own path: {:?}",
        paths_now
    );
    let history_rows: i64 = sqlx::query_scalar("SELECT count(*) FROM music_history")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(history_rows, 6, "four imports and two upgrades");

    // Under "write audio tags" for new files, a new download's file is
    // tagged from the library once placed (Lidarr's `WriteTags`).
    let saved = send(
        &app,
        "PUT",
        "/api/v1/config/metadataprovider/1",
        Some(json!({"metadataSource": "", "writeAudioTags": "newFiles",
                    "scrubAudioTags": false, "embedCoverArt": true})),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let tagged = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    assert!(
        tagged
            .iter()
            .all(|result| result.result_type() == MusicImportResultType::Imported),
        "with tag writing on, every file still imports: {:?}",
        tagged
    );
    let (album_mbid, release_mbid, size): (String, String, i64) = sqlx::query_as(
        "SELECT al.foreign_album_id, r.foreign_release_id, tf.size
         FROM track_files tf JOIN tracks t ON t.track_file_id = tf.id
         JOIN album_releases r ON r.id = t.album_release_id JOIN albums al ON al.id = r.album_id
         WHERE tf.path = $1",
    )
    .bind(placed.to_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    let read = denkeeper_server::music_import::audio_tag::read_audio_tag(&placed);
    assert_eq!(
        read.musicbrainz_release_group_id.as_deref(),
        Some(album_mbid.as_str())
    );
    assert_eq!(
        read.musicbrainz_release_id.as_deref(),
        Some(release_mbid.as_str())
    );
    assert_eq!(read.musicbrainz_release_artist_id.as_deref(), Some(ARTIST));
    assert_eq!(read.album_artists, ["Made Up Band"]);
    assert_eq!(read.track, 1);
    assert_eq!(
        u64::try_from(size).unwrap(),
        std::fs::metadata(&placed).unwrap().len(),
        "the new size kept"
    );
    let retagged: Vec<String> = sqlx::query_scalar(
        "SELECT data->>'tagsScrubbed' FROM music_history WHERE event_type = 'trackFileRetagged'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(retagged, ["False", "False"]);

    // Under "sync", a refresh rewrites files whose tags differ.
    let mut drifted = read.clone();
    drifted.title = Some("Wrong".to_owned());
    denkeeper_server::music_import::audio_tag_write::write_audio_tag(&placed, &drifted, None)
        .unwrap();
    send(
        &app,
        "PUT",
        "/api/v1/config/metadataprovider/1",
        Some(json!({"metadataSource": "", "writeAudioTags": "sync",
                    "scrubAudioTags": false, "embedCoverArt": true})),
    )
    .await;
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let read = denkeeper_server::music_import::audio_tag::read_audio_tag(&placed);
    assert_eq!(read.title.as_deref(), Some("One"));
    let retagged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM music_history WHERE event_type = 'trackFileRetagged'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(retagged, 3, "only the drifted file rewritten");

    // `/api/v1/retag` previews what a retag changes, whatever the
    // setting; `RetagFiles` and `RetagArtist` write it.
    send(
        &app,
        "PUT",
        "/api/v1/config/metadataprovider/1",
        Some(json!({"metadataSource": "", "writeAudioTags": "no",
                    "scrubAudioTags": false, "embedCoverArt": true})),
    )
    .await;
    drifted.title = Some("Wrong".to_owned());
    denkeeper_server::music_import::audio_tag_write::write_audio_tag(&placed, &drifted, None)
        .unwrap();
    let spec: &Spec = &SPEC;
    let previews = send(
        &app,
        "GET",
        &format!("/api/v1/retag?artistId={artist}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/retag", previews.status, &previews.body);
    let file_id: i32 = sqlx::query_scalar("SELECT id FROM track_files WHERE path = $1")
        .bind(placed.to_str().unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        previews.body,
        json!([{"id": 0, "artistId": artist, "albumId": previews.body[0]["albumId"],
                "trackNumbers": [1], "trackFileId": file_id,
                "path": placed.to_str().unwrap(),
                "changes": [{"field": "Title", "oldValue": "Wrong", "newValue": "One"}]}])
    );
    let album_id = previews.body[0]["albumId"].as_i64().unwrap();
    let by_album = send(
        &app,
        "GET",
        &format!("/api/v1/retag?artistId={artist}&albumId={album_id}"),
        None,
    )
    .await;
    assert_eq!(by_album.body, previews.body);
    let retag = |name: &str, body: Value| {
        let pool = pool.clone();
        let server_folders = server_folders.cloned();
        let command = command(name, body);
        let name = name.to_owned();
        async move {
            use denkeeper_server::music_import::track_retag::{retag_artists, retag_files};
            if name == "RetagFiles" {
                retag_files(&pool, &server_folders, &command).await.unwrap()
            } else {
                retag_artists(&pool, &server_folders, &command)
                    .await
                    .unwrap()
            }
        }
    };
    let message = retag(
        "RetagFiles",
        json!({"artistId": artist, "files": [file_id]}),
    )
    .await;
    assert_eq!(
        message.as_deref(),
        Some("Selected track files re-tagged for Made Up Band")
    );
    let read = denkeeper_server::music_import::audio_tag::read_audio_tag(&placed);
    assert_eq!(read.title.as_deref(), Some("One"));
    let none = send(
        &app,
        "GET",
        &format!("/api/v1/retag?artistId={artist}"),
        None,
    )
    .await;
    assert_eq!(none.body, json!([]));
    denkeeper_server::music_import::audio_tag_write::write_audio_tag(&placed, &drifted, None)
        .unwrap();
    let message = retag("RetagArtist", json!({"artistIds": [artist]})).await;
    assert_eq!(
        message.as_deref(),
        Some("All track files re-tagged for Made Up Band")
    );
    let read = denkeeper_server::music_import::audio_tag::read_audio_tag(&placed);
    assert_eq!(read.title.as_deref(), Some("One"));

    // The music's Webhook heard each retag with its file.
    let bodies = delivered(&pool, &hook).await;
    let retag = bodies
        .iter()
        .find(|body| body["eventType"] == "Retag")
        .unwrap_or_else(|| panic!("{bodies:?}"));
    assert_eq!(retag["artist"]["id"], artist);
    assert!(retag["trackFile"]["path"].is_string(), "{retag}");

    // D181: a file this import doesn't replace keeps its name, as
    // Lidarr's `DestinationAlreadyExistsException`: here Two's file once
    // its record is gone (a file not scanned yet).
    let two = album_folder.join("Made Up Band - First - 02 - Two.flac");
    sqlx::query("DELETE FROM track_files WHERE path = $1")
        .bind(two.to_str().unwrap())
        .execute(&pool)
        .await
        .unwrap();
    std::fs::write(&two, b"not this import's").unwrap();
    let results = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    let refused: Vec<&Vec<String>> = results
        .iter()
        .filter(|result| result.result_type() != MusicImportResultType::Imported)
        .map(|result| &result.errors)
        .collect();
    assert_eq!(refused.len(), 1, "One is an upgrade, Two is refused");
    assert!(
        refused[0]
            .iter()
            .any(|error| error.starts_with("A file already exists at")),
        "{refused:?}"
    );
    assert_eq!(std::fs::read(&two).unwrap(), b"not this import's");
}

/// Lidarr's script import (D96): the media management settings' script
/// runs for each track file with Lidarr's environment, and its exit code
/// says what it did: 3 leaves the file to Denkeeper, 0 means it placed
/// the file itself, anything else fails the import with Lidarr's
/// message.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_music_import_script_places_the_file_by_its_exit_code(pool: PgPool) {
    let server_folders = TestFolders::new();

    use denkeeper_profiles::upgradable::ProperDownloadTypes;
    use denkeeper_server::import::transfer::Mode;
    use denkeeper_server::music_import::music_import_approved::{
        ImportOptions, ImportedDownload, MusicImportResultType, import_approved_tracks,
    };
    use denkeeper_server::music_import::music_import_decision::{
        DownloadSource, MusicImportRequest, MusicImportSettings, music_import_decisions,
    };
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
    let artist_path = added.body["path"].as_str().unwrap().to_owned();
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

    // The script fails while `fail` exists; else it leaves One to
    // Denkeeper and puts Two in place itself, a byte longer.
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("import.sh");
    let fail = scripts.path().join("fail");
    stand_in_program(
        &script,
        &format!(
            "#!/bin/sh\n[ -e '{fail}' ] && exit 1\n\
             env | grep ^Lidarr_ | sort > \"{seen}/$(basename \"$1\").env\"\n\
             case \"$1\" in *One*) exit 3;; esac\n\
             mkdir -p \"$(dirname \"$2\")\" && cat \"$1\" > \"$2\" && printf x >> \"$2\" || exit 1\n\
             exit 0\n",
            fail = fail.display(),
            seen = scripts.path().display()
        ),
    );
    // Saved through Lidarr's resource, which has the shared fields.
    let spec: &Spec = &SPEC;
    let mut media = send(&app, "GET", "/api/v1/config/mediamanagement", None)
        .await
        .body;
    assert_eq!(media["useScriptImport"], false, "off by default: {media}");
    media["useScriptImport"] = json!(true);
    media["scriptImportPath"] = json!(script.to_string_lossy());
    let saved = send(&app, "PUT", "/api/v1/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check(
        "put",
        "/api/v1/config/mediamanagement/{id}",
        saved.status,
        &saved.body,
    );
    let again = send(&app, "GET", "/api/v1/config/mediamanagement", None).await;
    assert_eq!(again.body["useScriptImport"], true, "{}", again.body);
    assert_eq!(
        again.body["scriptImportPath"],
        script.to_string_lossy().as_ref(),
        "{}",
        again.body
    );
    sqlx::query(
        r#"UPDATE general_config SET settings = '{"applicationUrl": "https://music.example"}'"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let download = tempfile::tempdir().unwrap();
    let folder = download.path().join("Made Up Band - First");
    std::fs::create_dir_all(&folder).unwrap();
    let paths: Vec<std::path::PathBuf> = ["One", "Two"]
        .iter()
        .zip(1..)
        .map(|(title, number)| {
            let path = folder.join(format!("0{number} {title}.flac"));
            tagged_flac(&path, "Made Up Band", "First", title, number);
            path
        })
        .collect();
    let settings = MusicImportSettings {
        propers: ProperDownloadTypes::PreferAndUpgrade,
        minimum_free_space: None,
        working_folders: Vec::new(),
        fingerprinting: None,
    };
    let request = MusicImportRequest {
        download: Some(DownloadSource {
            title: "Made Up Band - First (2001) [FLAC]".to_owned(),
            download_id: "hash".to_owned(),
        }),
        new_download: true,
        ..MusicImportRequest::default()
    };
    let options = ImportOptions {
        replace_existing: false,
        download: Some(ImportedDownload {
            download_id: "hash",
            client_name: Some("Transmission"),
            client_type: Some("Transmission"),
            output_path: Some(&folder),
        }),
        mode: Mode::Copy,
        folder: None,
        cut_tracks: &[],
        always_rename: false,
        folders: &server_folders,
    };
    let decide = || music_import_decisions(&pool, paths.clone(), &request, &settings, 2026);
    let results = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    assert_eq!(results.len(), 2, "both tried");
    for result in &results {
        assert_eq!(
            result.result_type(),
            MusicImportResultType::Imported,
            "{:?}",
            result.errors
        );
    }
    let album_folder = std::path::Path::new(&artist_path).join("First (2001)");
    let named = |number: u32, title: &str| {
        album_folder.join(format!("Made Up Band - First - 0{number} - {title}.flac"))
    };
    let size = |path: &std::path::Path| std::fs::metadata(path).unwrap().len();
    assert_eq!(
        size(&named(1, "One")),
        size(&paths[0]),
        "One placed by Denkeeper (exit code 3)"
    );
    assert_eq!(
        size(&named(2, "Two")),
        size(&paths[1]) + 1,
        "Two placed by the script (exit code 0)"
    );
    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    let recorded: Vec<&str> = files
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect();
    assert!(
        recorded.contains(&named(2, "Two").to_str().unwrap()),
        "the script's file recorded: {recorded:?}"
    );
    assert_eq!(recorded.len(), 2, "{recorded:?}");

    let seen = std::fs::read_to_string(scripts.path().join("02 Two.flac.env")).unwrap();
    for line in [
        format!("Lidarr_SourcePath={}", paths[1].display()),
        format!("Lidarr_DestinationPath={}", named(2, "Two").display()),
        format!("Lidarr_Artist_Id={artist}"),
        format!("Lidarr_Artist_Path={artist_path}"),
        format!("Lidarr_Artist_MBId={ARTIST}"),
        "Lidarr_InstanceName=Denkeeper".to_owned(),
        "Lidarr_ApplicationUrl=https://music.example".to_owned(),
        "Lidarr_TransferMode=Copy".to_owned(),
        "Lidarr_Artist_Name=Made Up Band".to_owned(),
        "Lidarr_Album_Title=First".to_owned(),
        "Lidarr_Album_MBId=a1".to_owned(),
        "Lidarr_TrackFile_TrackCount=1".to_owned(),
        "Lidarr_TrackFile_TrackNumbers=2".to_owned(),
        "Lidarr_TrackFile_TrackTitles=Two".to_owned(),
        "Lidarr_TrackFile_Quality=FLAC".to_owned(),
        "Lidarr_Download_Client=Transmission".to_owned(),
        "Lidarr_Download_Client_Type=Transmission".to_owned(),
        "Lidarr_Download_Id=hash".to_owned(),
    ] {
        assert!(seen.lines().any(|seen| seen == line), "{line} in {seen}");
    }
    assert!(
        scripts.path().join("01 One.flac.env").is_file(),
        "the script ran for One too"
    );

    // A script that fails: the import fails with Lidarr's message, the
    // files stay as they are.
    std::fs::write(&fail, b"").unwrap();
    let failed = import_approved_tracks(&pool, decide().await.unwrap(), &options)
        .await
        .unwrap();
    for result in &failed {
        assert_eq!(
            result.result_type(),
            MusicImportResultType::Skipped,
            "{:?}",
            result.errors
        );
        assert_eq!(
            result.errors,
            ["Moving with script failed! Exit code 1"],
            "Lidarr's message"
        );
    }
    assert_eq!(failed.len(), 2, "both tried");
    assert_eq!(
        size(&named(2, "Two")),
        size(&paths[1]) + 1,
        "left as it was"
    );
}

/// Records a track file of no track at `path`, as the disk scan keeps a
/// file it can't match (D224).
async fn unmapped_record(pool: &PgPool, path: &std::path::Path) {
    sqlx::query(
        "INSERT INTO track_files (path, size, modified, quality_id)
         VALUES ($1, 0, now(),
                 (SELECT quality FROM music_quality_definitions ORDER BY quality LIMIT 1))",
    )
    .bind(path.to_string_lossy().into_owned())
    .execute(pool)
    .await
    .unwrap();
}

/// A copy leaves its source's record of no track, the file staying (D224
/// forgets it only when the file moves away); a stale record of no track
/// at a file's name, nothing on disk there, gives way instead of failing
/// the import on the path's uniqueness.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_copy_keeps_its_sources_unmapped_record_and_a_stale_one_at_its_name_goes(pool: PgPool) {
    let server_folders = TestFolders::new();
    use denkeeper_profiles::upgradable::ProperDownloadTypes;
    use denkeeper_server::import::transfer::Mode;
    use denkeeper_server::music_import::music_import_approved::{
        ImportOptions, MusicImportResultType, import_approved_tracks,
    };
    use denkeeper_server::music_import::music_import_decision::{
        MusicImportRequest, MusicImportSettings, music_import_decisions,
    };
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
    let artist_path = added.body["path"].as_str().unwrap().to_owned();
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

    // The files sit in the root folder, the scan having kept them as of
    // no track; a stale record names Two's destination.
    let folder = music.path().join("rips").join("Made Up Band - First");
    std::fs::create_dir_all(&folder).unwrap();
    let paths: Vec<std::path::PathBuf> = ["One", "Two"]
        .iter()
        .zip(1..)
        .map(|(title, number)| {
            let path = folder.join(format!("0{number} {title}.flac"));
            tagged_flac(&path, "Made Up Band", "First", title, number);
            path
        })
        .collect();
    for path in &paths {
        unmapped_record(&pool, path).await;
    }
    let album_folder = std::path::Path::new(&artist_path).join("First (2001)");
    let stale = album_folder.join("Made Up Band - First - 02 - Two.flac");
    unmapped_record(&pool, &stale).await;

    let settings = MusicImportSettings {
        propers: ProperDownloadTypes::PreferAndUpgrade,
        minimum_free_space: None,
        working_folders: Vec::new(),
        fingerprinting: None,
    };
    let request = MusicImportRequest {
        new_download: true,
        ..MusicImportRequest::default()
    };
    let options = ImportOptions {
        replace_existing: false,
        download: None,
        mode: Mode::Copy,
        folder: None,
        cut_tracks: &[],
        always_rename: false,
        folders: &server_folders,
    };
    let decisions = music_import_decisions(&pool, paths.clone(), &request, &settings, 2026)
        .await
        .unwrap();
    let results = import_approved_tracks(&pool, decisions, &options)
        .await
        .unwrap();
    for result in &results {
        assert_eq!(
            result.result_type(),
            MusicImportResultType::Imported,
            "{:?}",
            result.errors
        );
    }
    assert_eq!(results.len(), 2, "both files decided on");
    assert!(stale.is_file(), "Two copied to its name");
    assert!(paths.iter().all(|path| path.is_file()), "copied, not moved");
    let records: Vec<(String, Option<i32>)> =
        sqlx::query_as("SELECT path, album_id FROM track_files ORDER BY path")
            .fetch_all(&pool)
            .await
            .unwrap();
    let album_of = |path: &std::path::Path| {
        let path = path.to_string_lossy().into_owned();
        records
            .iter()
            .find(|(recorded, _)| *recorded == path)
            .map(|(_, album)| *album)
    };
    for path in &paths {
        assert_eq!(
            album_of(path),
            Some(None),
            "the copied source keeps its record of no track: {records:?}"
        );
    }
    assert!(
        matches!(album_of(&stale), Some(Some(_))),
        "the stale record gave way to the album's file: {records:?}"
    );
}

//! Health, the calendar and the system routes.

use std::sync::Arc;
use std::time::Duration;

use axum::body::{self, Body};
use axum::http::{Request, StatusCode};
use denkeeper_db::commands::Registry;
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_test_support::app::{KEY, TestFolders};
use denkeeper_test_support::fixtures::{ARTIST, command};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

use crate::{SPEC, app, app_with_folders, serve_artist};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_health_is_lidarrs(pool: PgPool) {
    let server_folders = TestFolders::new();
    let spec: &Spec = &SPEC;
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
    let root = music.path().join("Music");
    std::fs::create_dir(&root).unwrap();
    let root = root.to_str().unwrap().to_owned();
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
    let healthy = send(&app, "GET", "/api/v1/health", None).await;
    spec.check("get", "/api/v1/health", healthy.status, &healthy.body);
    let sources = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|issue| issue["source"].as_str().unwrap().to_owned())
            .collect()
    };
    assert!(
        !sources(&healthy.body).contains(&"RootFolderCheck".to_owned()),
        "a music root folder on disk raises no root folder issue: {}",
        healthy.body
    );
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
    let refresh = |registry: &Registry| {
        registry
            .get("RefreshArtist")
            .unwrap()
            .start(command("RefreshArtist", json!({"artistIds": [artist]})))
    };
    refresh(&registry).await.unwrap();

    // MusicBrainz no longer has the artist: marked deleted, kept.
    let gone = FakeMusicBrainz::start().await;
    let mut later = Registry::new();
    denkeeper_server::music_artists::register(
        &mut later,
        pool.clone(),
        Some(Arc::new(
            MusicBrainzClient::with_base_url(gone.base_url.clone(), Duration::ZERO).unwrap(),
        )),
        None,
        server_folders.cloned(),
    );
    refresh(&later).await.unwrap();
    let kept = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    spec.check("get", "/api/v1/artist/{id}", kept.status, &kept.body);
    assert_eq!(kept.body["status"], "deleted");
    assert_eq!(kept.body["statistics"]["albumCount"], 2, "albums kept");

    // The root folder gone too.
    std::fs::remove_dir_all(&root).unwrap();
    let health = send(&app, "GET", "/api/v1/health", None).await;
    spec.check("get", "/api/v1/health", health.status, &health.body);
    let issue = |source: &str| {
        health
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|issue| issue["source"] == source)
            .cloned()
            .unwrap_or_else(|| panic!("no {source}: {}", health.body))
    };
    assert_eq!(
        issue("RemovedArtistCheck"),
        json!({"id": 0, "source": "RemovedArtistCheck", "type": "error",
               "message": format!("Artist Made Up Band (mbid {ARTIST}) was removed from MusicBrainz"),
               "wikiUrl": "https://wiki.servarr.com/lidarr/system#artist-removed-from-musicbrainz"})
    );
    assert_eq!(
        issue("RootFolderCheck")["message"],
        format!("Missing root folder: {root}")
    );
    let shows = send(&app, "GET", "/api/v5/health", None).await;
    assert!(
        !sources(&shows.body).contains(&"RemovedArtistCheck".to_owned()),
        "the shows' report is the shows'"
    );

    // Found again: MusicBrainz's status back.
    refresh(&registry).await.unwrap();
    let back = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    assert_ne!(back.body["status"], "deleted");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_music_calendar_is_lidarrs(pool: PgPool) {
    let server_folders = TestFolders::new();
    let spec: &Spec = &SPEC;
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
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    // "First" out today, "Second" tomorrow and not monitored.
    let today = chrono::Utc::now().date_naive();
    let tomorrow = today + chrono::TimeDelta::days(1);
    sqlx::query("UPDATE albums SET release_date = $1 WHERE title = 'First'")
        .bind(today)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE albums SET release_date = $1, monitored = false WHERE title = 'Second'")
        .bind(tomorrow)
        .execute(&pool)
        .await
        .unwrap();

    let titles = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|album| album["title"].as_str().unwrap().to_owned())
            .collect()
    };
    let calendar = send(&app, "GET", "/api/v1/calendar", None).await;
    spec.check("get", "/api/v1/calendar", calendar.status, &calendar.body);
    assert_eq!(titles(&calendar.body), ["First"]);
    assert!(
        calendar.body[0].get("artist").is_none(),
        "the calendar leaves the album's artist out: {}",
        calendar.body
    );
    let all = send(
        &app,
        "GET",
        "/api/v1/calendar?unmonitored=true&includeArtist=true",
        None,
    )
    .await;
    spec.check("get", "/api/v1/calendar", all.status, &all.body);
    assert_eq!(titles(&all.body), ["First", "Second"]);
    assert_eq!(all.body[1]["artist"]["artistName"], "Made Up Band");
    let later = send(
        &app,
        "GET",
        &format!("/api/v1/calendar?unmonitored=true&start={tomorrow}T00:00:00Z&end={tomorrow}"),
        None,
    )
    .await;
    assert_eq!(titles(&later.body), ["Second"]);
    // Past midnight, the day's albums are behind the start, as Lidarr's.
    let past = send(
        &app,
        "GET",
        &format!("/api/v1/calendar?start={today}T00:00:01Z"),
        None,
    )
    .await;
    assert_eq!(titles(&past.body), Vec::<String>::new());
    let tag = send(
        &app,
        "POST",
        "/api/v1/tag",
        Some(json!({"label": "elsewhere"})),
    )
    .await;
    let tagged = send(
        &app,
        "GET",
        &format!("/api/v1/calendar?tags={}", tag.body["id"]),
        None,
    )
    .await;
    assert_eq!(titles(&tagged.body), Vec::<String>::new());

    let id = calendar.body[0]["id"].as_i64().unwrap();
    let one = send(&app, "GET", &format!("/api/v1/calendar/{id}"), None).await;
    spec.check("get", "/api/v1/calendar/{id}", one.status, &one.body);
    assert_eq!(one.body["artist"]["artistName"], "Made Up Band");

    let response = app
        .clone()
        .oneshot(
            Request::get("/feed/v1/calendar/Lidarr.ics?unmonitored=true")
                .header("X-Api-Key", KEY)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let feed = String::from_utf8(bytes.to_vec()).unwrap();
    // D182: days past chrono's dates are refused, not a panic.
    let far = app
        .clone()
        .oneshot(
            Request::get("/feed/v1/calendar/Lidarr.ics?pastDays=999999999")
                .header("X-Api-Key", KEY)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(far.status(), StatusCode::BAD_REQUEST);
    assert!(
        feed.starts_with("BEGIN:VCALENDAR\r\nPRODID:-//lidarr.audio//Lidarr//EN\r\n"),
        "{feed}"
    );
    assert!(
        feed.contains("X-WR-CALNAME:Lidarr Music Schedule\r\n"),
        "{feed}"
    );
    assert!(
        feed.contains(&format!("UID:Lidarr_album_{id}\r\n")),
        "{feed}"
    );
    assert!(feed.contains("SUMMARY:Made Up Band - Second\r\n"), "{feed}");
    assert!(
        feed.contains(&format!(
            "DTSTART;VALUE=DATE:{}\r\n",
            today.format("%Y%m%d")
        )),
        "{feed}"
    );
    assert!(!feed.contains("STATUS:"), "{feed}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn lidarrs_system_routes_read_the_shared_state(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    denkeeper_db::client_settings::save_general_settings(
        &pool,
        &json!({"backupFolder": root, "backupInterval": 7, "backupRetention": 28}),
    )
    .await
    .unwrap();
    std::fs::create_dir_all(format!("{root}/manual")).unwrap();
    let manual = "sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip";
    std::fs::write(format!("{root}/manual/{manual}"), b"zip!").unwrap();
    let app = app(pool.clone());
    sqlx::query(
        "INSERT INTO logs.events (time, level, logger, message)
         VALUES (now(), 'warn', 'denkeeper_server::search', 'indexer slow')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let log = send(&app, "GET", "/api/v1/log?page=1&pageSize=5", None).await;
    spec.check("get", "/api/v1/log", log.status, &log.body);
    assert_eq!(log.body["records"][0]["message"], "indexer slow");
    let files = send(&app, "GET", "/api/v1/log/file", None).await;
    spec.check("get", "/api/v1/log/file", files.status, &files.body);
    let backups = send(&app, "GET", "/api/v1/system/backup", None).await;
    spec.check(
        "get",
        "/api/v1/system/backup",
        backups.status,
        &backups.body,
    );
    assert_eq!(backups.body[0]["name"], manual);
    let id = backups.body[0]["id"].as_i64().unwrap();
    let deleted = send(&app, "DELETE", &format!("/api/v1/system/backup/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK, "Lidarr's 200");
    assert!(
        !std::path::Path::new(&format!("{root}/manual/{manual}")).exists(),
        "deleting the backup removes its file from disk"
    );

    denkeeper_db::commands::ensure_scheduled_task(&pool, "RssSync", 15)
        .await
        .unwrap();
    let tasks = send(&app, "GET", "/api/v1/system/task", None).await;
    spec.check("get", "/api/v1/system/task", tasks.status, &tasks.body);
    assert_eq!(tasks.body[0]["lastExecution"], "0001-01-01T00:00:00Z");
    let first = tasks.body[0]["id"].as_i64().unwrap();
    let task = send(&app, "GET", &format!("/api/v1/system/task/{first}"), None).await;
    spec.check("get", "/api/v1/system/task/{id}", task.status, &task.body);
    let restart = send(&app, "POST", "/api/v1/system/restart", None).await;
    // Lidarr's spec documents no body; its controller sends this.
    assert_eq!(restart.status, StatusCode::OK);
    assert_eq!(restart.body, json!({"restarting": true}));

    // The file system; media files are audio files.
    let music = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(music.path().join("Album")).unwrap();
    std::fs::write(music.path().join("Album/01 One.flac"), b"flac").unwrap();
    std::fs::write(music.path().join("Album/clip.mkv"), b"mkv").unwrap();
    let path = music.path().to_str().unwrap();
    let listed = send(
        &app,
        "GET",
        &format!("/api/v1/filesystem?path={path}/"),
        None,
    )
    .await;
    // Lidarr's spec documents no body; its controller sends the listing.
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(listed.body["directories"][0]["name"], "Album");
    let media = send(
        &app,
        "GET",
        &format!("/api/v1/filesystem/mediafiles?path={path}"),
        None,
    )
    .await;
    assert_eq!(media.status, StatusCode::OK);
    assert_eq!(
        media.body,
        json!([{"path": format!("{path}/Album/01 One.flac"), "name": "01 One.flac"}])
    );
    let kind = send(
        &app,
        "GET",
        &format!("/api/v1/filesystem/type?path={path}"),
        None,
    )
    .await;
    assert_eq!(kind.body["type"], "folder");
    let space = send(&app, "GET", "/api/v1/diskspace", None).await;
    spec.check("get", "/api/v1/diskspace", space.status, &space.body);

    // Custom filters are the shared ones, located under v1.
    let made = send(
        &app,
        "POST",
        "/api/v1/customfilter",
        Some(json!({"type": "artistIndex", "label": "Loud", "filters": []})),
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let id = made.body["id"].as_i64().unwrap();
    assert_eq!(
        made.location.as_deref(),
        Some(format!("/api/v1/customfilter/{id}").as_str())
    );
    let listed = send(&app, "GET", "/api/v1/customfilter", None).await;
    spec.check("get", "/api/v1/customfilter", listed.status, &listed.body);
    let gone = send(&app, "DELETE", &format!("/api/v1/customfilter/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::OK);

    // Lidarr's own short list of languages, by name.
    let languages = send(&app, "GET", "/api/v1/language", None).await;
    spec.check("get", "/api/v1/language", languages.status, &languages.body);
    let names: Vec<&str> = languages
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|language| language["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 34);
    assert_eq!(&names[..3], ["Any", "Arabic", "Bulgarian"]);
    let one = send(&app, "GET", "/api/v1/language/30", None).await;
    spec.check("get", "/api/v1/language/{id}", one.status, &one.body);
    assert_eq!(one.body["name"], "Portuguese (Brazil)");
    assert_eq!(
        send(&app, "GET", "/api/v1/language/99", None).await.status,
        StatusCode::NOT_FOUND
    );
}

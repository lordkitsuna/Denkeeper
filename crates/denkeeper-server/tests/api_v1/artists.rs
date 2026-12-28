//! Artists: looked up, added, refreshed, edited, moved and deleted.

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_db::commands::Registry;
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{ARTIST, command};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{SPEC, app_with, app_with_folders, delivered, music_hook, serve_artist, tagged_flac};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn artists_are_looked_up_added_refreshed_edited_and_deleted(pool: PgPool) {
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
    let hook = music_hook(&app).await;
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let folder = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(folder.status, StatusCode::CREATED);

    let found = send(
        &app,
        "GET",
        "/api/v1/artist/lookup?term=Made%20Up%20Band",
        None,
    )
    .await;
    spec.check("get", "/api/v1/artist/lookup", found.status, &found.body);
    assert_eq!(found.body[0]["artistName"], "Made Up Band");
    assert_eq!(found.body[0]["folder"], "Made Up Band");
    assert_eq!(found.body[0]["id"], 0);

    let refused = send(&app, "POST", "/api/v1/artist", Some(json!({}))).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let fields: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(
        fields,
        [
            "QualityProfileId",
            "MetadataProfileId",
            "Path",
            "ArtistName",
            "ForeignArtistId"
        ]
    );

    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata, "monitored": true,
            "monitorNewItems": "new",
            // Lidarr reads names in any case and the enum by number
            // (4 is Latest).
            "addOptions": {"Monitor": 4, "searchForMissingAlbums": false},
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    spec.check("post", "/api/v1/artist", added.status, &added.body);
    let id = added.body["id"].as_i64().unwrap();
    assert_eq!(
        added.location.as_deref(),
        Some(format!("/api/v1/artist/{id}").as_str())
    );
    assert_eq!(added.body["path"], format!("{root}/Made Up Band"));
    assert_eq!(added.body["sortName"], "made up band");
    assert_eq!(added.body["cleanName"], "madeupband");
    assert_eq!(added.body["rootFolderPath"], root);
    assert_eq!(added.body["links"][0]["name"], "official homepage");
    let queued: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RefreshArtist'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(queued, [json!({"artistIds": [id], "isNewArtist": true})]);

    let again = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(
            json!({"artistName": "Made Up Band", "foreignArtistId": ARTIST,
                    "rootFolderPath": root, "qualityProfileId": quality,
                    "metadataProfileId": metadata}),
        ),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.body[0]["errorCode"], "ArtistExistsValidator");

    let refreshed = registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", queued[0].clone()))
        .await
        .unwrap();
    assert_eq!(refreshed.as_deref(), Some("Refreshed 1 artists"));
    let got = send(&app, "GET", &format!("/api/v1/artist/{id}"), None).await;
    spec.check("get", "/api/v1/artist/{id}", got.status, &got.body);
    // The new root folder is scanned whole (Lidarr's
    // `RootFolderService.Add`); the new artist's folder was scanned for
    // matches with its refresh, before its add options applied (Lidarr's
    // `RescanArtists` and `ArtistScannedHandler`), so none is queued.
    let rescans: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RescanFolders' ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rescans,
        [
            json!({"folders": [root], "filter": "none", "addNewArtists": true,
                "artistIds": null})
        ]
    );
    assert_eq!(
        got.body["statistics"]["albumCount"], 2,
        "the single isn't wanted"
    );
    assert_eq!(got.body["statistics"]["totalTrackCount"], 4);
    assert_eq!(
        got.body["statistics"]["trackCount"], 2,
        "only the latest is monitored"
    );
    assert!(
        got.body.get("addOptions").is_none(),
        "the add options are done"
    );
    let monitored: Vec<String> =
        sqlx::query_scalar("SELECT foreign_album_id FROM albums WHERE monitored ORDER BY 1")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(monitored, ["a3"], "addOptions.monitor = latest");
    let searches: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'MissingAlbumSearch'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(searches, 0, "searchForMissingAlbums = false");

    // A later refresh (Lidarr's `AlbumRefreshedService`): an album
    // flagged on add is searched, and, the add being done, a monitored
    // album the refresh adds that came out lately.
    sqlx::query("UPDATE albums SET search_on_add = true WHERE foreign_album_id = 'a1'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE artists SET monitor_new_items = 'all'")
        .execute(&pool)
        .await
        .unwrap();
    let recent = (chrono::Utc::now() - chrono::Duration::days(10))
        .date_naive()
        .to_string();
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 3, "release-groups": [
            {"id": "a1", "title": "First", "primary-type": "Album", "first-release-date": "2001"},
            {"id": "a3", "title": "Second", "primary-type": "Album", "first-release-date": "2005-06"},
            {"id": "a4", "title": "Third", "primary-type": "Album", "first-release-date": recent}
        ]}),
    );
    fake.serve(
        "/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group=a4",
        json!({"release-count": 1, "releases": [{"id": "b4", "title": "Release",
               "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                   {"id": "b4-t1", "number": "1", "title": "One", "position": 1,
                    "length": 1000, "recording": {"id": "b4-r1"}}]}]}]}),
    );
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [id]})))
        .await
        .unwrap();
    let album_id = |foreign: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i32>("SELECT id FROM albums WHERE foreign_album_id = $1")
                .bind(foreign)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let (a1, a4) = (album_id("a1").await, album_id("a4").await);
    let searched: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'AlbumSearch'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(searched, [json!({"albumIds": [a1, a4]})]);
    let flagged: i64 = sqlx::query_scalar("SELECT count(*) FROM albums WHERE search_on_add")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(flagged, 0, "the flag is cleared");

    // Lidarr's `RefreshAlbum`: one album, and for a new one its artist's
    // folder scanned.
    fake.serve(
        "/release-group/a1?inc=artist-credits",
        json!({"id": "a1", "title": "First (Remastered)", "primary-type": "Album",
               "first-release-date": "2001",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    registry
        .get("RefreshAlbum")
        .unwrap()
        .start(command(
            "RefreshAlbum",
            json!({"albumId": a1, "isNewAlbum": true}),
        ))
        .await
        .unwrap();
    let title: String = sqlx::query_scalar("SELECT title FROM albums WHERE id = $1")
        .bind(a1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(title, "First (Remastered)");
    let rescan: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'RescanFolders' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        rescan,
        json!({"folders": [got.body["path"]], "filter": "matched",
               "addNewArtists": false, "artistIds": null})
    );

    let listed = send(&app, "GET", &format!("/api/v1/artist?mbId={ARTIST}"), None).await;
    spec.check("get", "/api/v1/artist", listed.status, &listed.body);
    assert_eq!(listed.body.as_array().unwrap().len(), 1);
    let none = send(
        &app,
        "GET",
        "/api/v1/artist?mbId=99999999-2222-3333-4444-555555555555",
        None,
    )
    .await;
    assert_eq!(none.body, json!([]));
    let found = send(
        &app,
        "GET",
        "/api/v1/artist/lookup?term=Made%20Up%20Band",
        None,
    )
    .await;
    assert_eq!(found.body[0]["id"], id, "the library's artist");

    let tag = send(&app, "POST", "/api/v1/tag", Some(json!({"label": "rock"})))
        .await
        .body["id"]
        .clone();
    let mut edit = got.body.clone();
    edit["monitored"] = json!(false);
    edit["path"] = json!(format!("{root}/Elsewhere"));
    edit["tags"] = json!([tag]);
    edit["monitorNewItems"] = json!("none");
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/artist/{id}"),
        Some(edit.clone()),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check("put", "/api/v1/artist/{id}", edited.status, &edited.body);
    assert_eq!(
        (
            &edited.body["monitored"],
            &edited.body["path"],
            &edited.body["tags"],
            &edited.body["monitorNewItems"]
        ),
        (
            &json!(false),
            &json!(format!("{root}/Elsewhere")),
            &json!([tag]),
            &json!("none")
        )
    );
    // Lidarr's enum converter takes the number too; anything else is a
    // 400 and changes nothing.
    edit["monitorNewItems"] = json!(2);
    let by_number = send(
        &app,
        "PUT",
        &format!("/api/v1/artist/{id}"),
        Some(edit.clone()),
    )
    .await;
    assert_eq!(by_number.status, StatusCode::ACCEPTED, "{}", by_number.body);
    assert_eq!(by_number.body["monitorNewItems"], "new", "2 is New");
    edit["monitorNewItems"] = json!("sometimes");
    let unknown = send(
        &app,
        "PUT",
        &format!("/api/v1/artist/{id}"),
        Some(edit.clone()),
    )
    .await;
    assert_eq!(
        unknown.status,
        StatusCode::BAD_REQUEST,
        "an unknown monitorNewItems: {}",
        unknown.body
    );
    let kept = send(&app, "GET", &format!("/api/v1/artist/{id}"), None).await;
    assert_eq!(kept.body["monitorNewItems"], "new", "not turned into all");
    edit["monitorNewItems"] = json!("NONE");
    let details = send(&app, "GET", "/api/v1/tag/detail", None).await;
    assert_eq!(details.body[0]["artistIds"], json!([id]));
    edit["qualityProfileId"] = json!(99);
    edit["path"] = json!(root);
    let bad = send(&app, "PUT", &format!("/api/v1/artist/{id}"), Some(edit)).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let codes: Vec<&str> = bad
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorCode"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        ["QualityProfileExistsValidator", "RootFolderValidator"]
    );

    let deleted = send(&app, "DELETE", &format!("/api/v1/artist/{id}"), None).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(
        send(&app, "GET", &format!("/api/v1/artist/{id}"), None)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let albums: i64 = sqlx::query_scalar("SELECT count(*) FROM albums")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(albums, 0, "its albums go with it");

    // The music's Webhook heard the add (after the first refresh) and
    // the delete, as Lidarr's payloads.
    let bodies = delivered(&pool, &hook).await;
    let events: Vec<&str> = bodies
        .iter()
        .map(|body| body["eventType"].as_str().unwrap())
        .collect();
    assert_eq!(events, ["ArtistAdd", "ArtistDelete"], "{bodies:?}");
    assert_eq!(bodies[0]["artist"]["id"], id);
    assert_eq!(bodies[0]["artist"]["mbId"], ARTIST);
    assert_eq!(bodies[0]["instanceName"], "Denkeeper");
    assert_eq!(bodies[1]["deletedFiles"], false);
}

/// Lidarr's `ArtistScannedHandler`: a new artist's add options apply
/// once its folder is scanned, so an album whose files are already there
/// counts as had (`monitor: missing` leaves it unmonitored, and the
/// missing album search never picks it), in one go with the add's single
/// `ArtistAdd` notice and search, the options cleared.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_new_artists_add_options_see_the_files_already_there(pool: PgPool) {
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
    let folder = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(folder.status, StatusCode::CREATED, "{}", folder.body);
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata, "monitored": true,
            "addOptions": {"monitor": "missing", "searchForMissingAlbums": true},
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let id = added.body["id"].as_i64().unwrap();
    // First's two tracks are on disk before the first refresh.
    let artist_path = std::path::PathBuf::from(added.body["path"].as_str().unwrap());
    for (number, title) in [(1, "One"), (2, "Two")] {
        let track = artist_path.join(format!("First (2001)/0{number} {title}.flac"));
        std::fs::create_dir_all(track.parent().unwrap()).unwrap();
        tagged_flac(&track, "Made Up Band", "First", title, number);
    }
    let refresh = || async {
        registry
            .get("RefreshArtist")
            .unwrap()
            .start(command(
                "RefreshArtist",
                json!({"artistIds": [id], "isNewArtist": true}),
            ))
            .await
            .unwrap()
    };
    refresh().await;

    let first_files: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM track_files f JOIN albums a ON a.id = f.album_id \
         WHERE a.foreign_album_id = 'a1'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        first_files, 2,
        "the refresh scanned the new artist's folder"
    );
    let monitored: Vec<(String, bool)> =
        sqlx::query_as("SELECT foreign_album_id, monitored FROM albums ORDER BY 1")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        monitored,
        [("a1".to_owned(), false), ("a3".to_owned(), true)],
        "missing: First's files are there, Second's aren't"
    );
    let options: Option<Value> =
        sqlx::query_scalar("SELECT add_options FROM artists WHERE id = $1")
            .bind(i32::try_from(id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(options, None, "the add options are cleared");
    let searches = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Value>(
                "SELECT body FROM commands WHERE name = 'MissingAlbumSearch' ORDER BY id",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(
        searches().await,
        [json!({"artistId": id})],
        "searchForMissingAlbums, after the scan"
    );

    // A second refresh finishes nothing again.
    refresh().await;
    assert_eq!(searches().await.len(), 1, "an add searches once");
    let bodies = delivered(&pool, &hook).await;
    let events: Vec<&str> = bodies
        .iter()
        .map(|body| body["eventType"].as_str().unwrap())
        .collect();
    assert_eq!(events, ["ArtistAdd"], "one add notice: {bodies:?}");
}

/// Lidarr's `AlbumDeletedEvent` for an album a refresh removes (its
/// `RefreshAlbumService.DeleteEntity`, `DeleteAlbum(id, true)`): the
/// music's connections hear `AlbumDelete`, queued with the delete.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_album_a_refresh_removes_is_told_as_lidarrs(pool: PgPool) {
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
    // Lidarr's WebhookBase sends the configured Application URL.
    sqlx::query(
        r#"UPDATE general_config SET settings = '{"applicationUrl": "https://music.example"}'"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let hook = music_hook(&app).await;
    assert_eq!(
        hook.received()[0].body["applicationUrl"],
        "https://music.example",
        "the save test's payload, as Lidarr's BuildTestPayload"
    );
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let folder = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(folder.status, StatusCode::CREATED, "{}", folder.body);
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "rootFolderPath": root,
            "qualityProfileId": quality, "metadataProfileId": metadata,
        })),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let id = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [id], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    // MusicBrainz no longer lists Second (a3).
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 1, "release-groups": [
            {"id": "a1", "title": "First", "primary-type": "Album", "first-release-date": "2001"}
        ]}),
    );
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [id]})))
        .await
        .unwrap();
    let left: Vec<String> = sqlx::query_scalar("SELECT foreign_album_id FROM albums ORDER BY 1")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(left, ["a1"], "a3 is removed");
    let bodies = delivered(&pool, &hook).await;
    let deleted: Vec<&Value> = bodies
        .iter()
        .filter(|body| body["eventType"] == "AlbumDelete")
        .collect();
    assert_eq!(deleted.len(), 1, "one AlbumDelete: {bodies:?}");
    assert_eq!(deleted[0]["album"]["title"], "Second", "{}", deleted[0]);
    assert_eq!(deleted[0]["artist"]["id"], id, "{}", deleted[0]);
    assert_eq!(
        deleted[0]["deletedFiles"], true,
        "Lidarr's DeleteAlbum(id, true)"
    );
    assert_eq!(
        deleted[0]["applicationUrl"], "https://music.example",
        "{}",
        deleted[0]
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn artists_are_moved_and_edited_in_bulk(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let app = app_with(pool.clone(), Some(client));
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    for (name, root) in [("One", &first), ("Two", &second)] {
        let made = send(
            &app,
            "POST",
            "/api/v1/rootfolder",
            Some(json!({"name": name, "path": root.path(),
                        "defaultMetadataProfileId": metadata,
                        "defaultQualityProfileId": quality})),
        )
        .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    }
    // The folder comes from the naming settings, in lookups and adds.
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["artistFolderFormat"] = json!("{Artist.Name}");
    let saved = send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let found = send(
        &app,
        "GET",
        "/api/v1/artist/lookup?term=Made%20Up%20Band",
        None,
    )
    .await;
    assert_eq!(found.body[0]["folder"], "Made.Up.Band");
    let added = send(
        &app,
        "POST",
        "/api/v1/artist",
        Some(json!({
            "artistName": "Made Up Band", "foreignArtistId": ARTIST,
            "rootFolderPath": first.path(), "qualityProfileId": quality,
            "metadataProfileId": metadata, "addOptions": {"monitor": "all"},
        })),
    )
    .await;
    let id = added.body["id"].as_i64().unwrap();
    let old = first.path().join("Made.Up.Band");
    assert_eq!(added.body["path"], json!(old.to_str().unwrap()));
    std::fs::create_dir_all(old.join("First")).unwrap();
    std::fs::write(old.join("First/01 One.flac"), b"flac").unwrap();
    sqlx::query(
        "INSERT INTO track_files (path, size, modified, quality_id)
         SELECT $1, 4, now(), min(quality) FROM music_quality_definitions",
    )
    .bind(old.join("First/01 One.flac").to_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let track_path = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT path FROM track_files")
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };

    // A new path with `moveFiles`: queued, the path kept until it moves.
    let mut artist = send(&app, "GET", &format!("/api/v1/artist/{id}"), None)
        .await
        .body;
    let moved = second.path().join("Moved Band");
    artist["path"] = json!(moved);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/artist/{id}?moveFiles=true"),
        Some(artist.clone()),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    spec.check("put", "/api/v1/artist/{id}", saved.status, &saved.body);
    assert_eq!(saved.body["path"], json!(old.to_str().unwrap()));
    let body: Value = sqlx::query_scalar("SELECT body FROM commands WHERE name = 'MoveArtist'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(body["destinationPath"], json!(moved.to_str().unwrap()));
    // Another change while it is pending keeps the path.
    artist["path"] = json!(first.path().join("Elsewhere"));
    let kept = send(
        &app,
        "PUT",
        &format!("/api/v1/artist/{id}"),
        Some(artist.clone()),
    )
    .await;
    assert_eq!(kept.body["path"], json!(old.to_str().unwrap()));
    denkeeper_server::import::series_folder::move_artist(&pool, &command("MoveArtist", body))
        .await
        .unwrap();
    assert!(
        moved.join("First/01 One.flac").is_file(),
        "moving the artist carries its album folder to the new path"
    );
    assert!(
        !old.exists(),
        "moving the artist leaves nothing at the old path"
    );
    let got = send(&app, "GET", &format!("/api/v1/artist/{id}"), None)
        .await
        .body;
    assert_eq!(got["path"], json!(moved.to_str().unwrap()));
    assert_eq!(
        track_path().await,
        moved.join("First/01 One.flac").to_str().unwrap()
    );

    // A new path without: set, the track files' paths following.
    let mut artist = got;
    artist["path"] = json!(second.path().join("Renamed Band"));
    let saved = send(&app, "PUT", &format!("/api/v1/artist/{id}"), Some(artist)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(
        track_path().await,
        second
            .path()
            .join("Renamed Band/First/01 One.flac")
            .to_str()
            .unwrap()
    );

    // The editor: Lidarr's rules, then the changes.
    let bad = send(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [id], "rootFolderPath": "/not/a/root", "qualityProfileId": 999})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let codes: Vec<&str> = bad
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorCode"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        ["RootFolderExistsValidator", "QualityProfileExistsValidator"]
    );
    let tag = send(&app, "POST", "/api/v1/tag", Some(json!({"label": "loud"})))
        .await
        .body["id"]
        .clone();
    let edited = send(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(
            json!({"artistIds": [id, 9999], "monitored": false, "monitorNewItems": "none",
                    "rootFolderPath": first.path(), "tags": [tag], "applyTags": "add"}),
        ),
    )
    .await;
    // Lidarr's spec documents no body; its controller sends the artists.
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    assert_eq!(edited.body.as_array().unwrap().len(), 1);
    let one = &edited.body[0];
    assert_eq!(one["monitored"], false);
    assert_eq!(one["monitorNewItems"], "none");
    assert_eq!(one["tags"], json!([tag]));
    let unknown = send(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [id], "monitorNewItems": "sometimes"})),
    )
    .await;
    assert_eq!(
        unknown.status,
        StatusCode::BAD_REQUEST,
        "Lidarr's enum converter refuses it: {}",
        unknown.body
    );
    let kept = send(&app, "GET", &format!("/api/v1/artist/{id}"), None).await;
    assert_eq!(kept.body["monitorNewItems"], "none", "not turned into all");
    assert_eq!(
        one["path"],
        json!(first.path().join("Renamed Band").to_str().unwrap())
    );
    assert_eq!(
        track_path().await,
        first
            .path()
            .join("Renamed Band/First/01 One.flac")
            .to_str()
            .unwrap()
    );
    // With `moveFiles`, to the folder the naming settings give.
    let moving = send(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [id], "rootFolderPath": second.path(), "moveFiles": true})),
    )
    .await;
    assert_eq!(moving.status, StatusCode::ACCEPTED, "{}", moving.body);
    let body: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'MoveArtist' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        body["destinationPath"],
        json!(second.path().join("Made.Up.Band").to_str().unwrap())
    );
    // `{Artist SortName}` is MusicBrainz's sort name, not the search
    // name the artists' rows sort by (D192).
    denkeeper_server::import::series_folder::move_artist(&pool, &command("MoveArtist", body))
        .await
        .unwrap();
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["artistFolderFormat"] = json!("{Artist SortName}");
    let saved = send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let sorted = send(
        &app,
        "PUT",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [id], "rootFolderPath": first.path(), "moveFiles": true})),
    )
    .await;
    assert_eq!(sorted.status, StatusCode::ACCEPTED, "{}", sorted.body);
    let body: Value = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'MoveArtist' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        body["destinationPath"],
        json!(first.path().join("Band, Made Up").to_str().unwrap())
    );

    let deleted = send(
        &app,
        "DELETE",
        "/api/v1/artist/editor",
        Some(json!({"artistIds": [id], "deleteFiles": false})),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.body, json!({}));
    assert_eq!(
        send(&app, "GET", "/api/v1/artist", None).await.body,
        json!([])
    );
}

/// The artist-folder-as-root-folder rule checks the folder the format
/// gives; one by MusicBrainz's sort name isn't known before the artist
/// is fetched, so it isn't guessed from the name (D192).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_artist_folder_by_sort_name_is_not_guessed_from_the_name(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let app = app_with(pool.clone(), Some(client));
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("Made Up Band");
    std::fs::create_dir_all(&root).unwrap();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let made = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(json!({"name": "Named", "path": root,
                    "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality})),
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let add = json!({
        "artistName": "Made Up Band", "foreignArtistId": ARTIST, "sortName": "made up band",
        "rootFolderPath": root, "qualityProfileId": quality,
        "metadataProfileId": metadata, "addOptions": {"monitor": "none"},
    });
    // By name: the root folder is the artist's folder.
    let refused = send(&app, "POST", "/api/v1/artist", Some(add.clone())).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(
        refused.body[0]["errorCode"], "ArtistFolderAsRootFolderValidator",
        "{}",
        refused.body
    );
    // By sort name: `Band, Made Up`, inside it.
    let mut naming = send(&app, "GET", "/api/v1/config/naming", None).await.body;
    naming["artistFolderFormat"] = json!("{Artist SortName}");
    let saved = send(&app, "PUT", "/api/v1/config/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let added = send(&app, "POST", "/api/v1/artist", Some(add)).await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    assert_eq!(
        added.body["path"],
        json!(root.join("Band, Made Up").to_str().unwrap())
    );
}

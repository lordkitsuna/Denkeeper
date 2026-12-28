//! Import lists, their sync and the exclusions.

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

use crate::{SPEC, app, app_with_folders, messages, music_hook, serve_artist};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_lists_sync_as_lidarrs(pool: PgPool) {
    let server_folders = TestFolders::new();
    const SERIES: &str = "99999999-8888-7777-6666-555555555555";
    const KEPT: &str = "aaaaaaaa-0000-0000-0000-000000000001";
    const LISTED: &str = "aaaaaaaa-0000-0000-0000-000000000002";
    const EXCLUDED: &str = "aaaaaaaa-0000-0000-0000-000000000003";
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    // The artist's albums by MusicBrainz ids, as the series names them.
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 2, "release-groups": [
            {"id": KEPT, "title": "First", "primary-type": "Album", "first-release-date": "2001"},
            {"id": LISTED, "title": "Second", "primary-type": "Album", "first-release-date": "2005"}
        ]}),
    );
    for (group, release) in [(KEPT, "b1"), (LISTED, "b3")] {
        fake.serve(
            &format!("/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group={group}"),
            json!({"release-count": 1, "releases": [{"id": release, "title": "Release",
                   "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                       {"id": format!("{release}-t1"), "number": "1", "title": "One", "position": 1,
                        "length": 1000, "recording": {"id": format!("{release}-r1")}}
                   ]}]}]}),
        );
    }
    fake.serve(
        &format!("/series/{SERIES}?inc=release-group-rels"),
        json!({"id": SERIES, "relations": [
            {"type": "part of", "release_group": {"id": LISTED, "title": "Second"}},
            {"type": "part of", "release_group": {"id": EXCLUDED, "title": "Third"}}
        ]}),
    );
    for (group, title) in [(LISTED, "Second"), (EXCLUDED, "Third")] {
        fake.serve(
            &format!("/release-group/{group}?inc=artist-credits"),
            json!({"id": group, "title": title, "primary-type": "Album",
                   "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
        );
    }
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
    denkeeper_server::commands::register_import_list_sync(
        &mut registry,
        pool.clone(),
        None,
        Some(client.clone()),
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
    let excluded = send(
        &app,
        "POST",
        "/api/v1/importlistexclusion",
        Some(json!({"foreignId": EXCLUDED, "artistName": "Made Up Band - Third"})),
    )
    .await;
    assert_eq!(excluded.status, StatusCode::CREATED);
    let list = json!({
        "name": "Best Of", "implementation": "MusicBrainzSeries",
        "configContract": "MusicBrainzSeriesSettings",
        "fields": [{"name": "seriesId", "value": SERIES}],
        "enableAutomaticAdd": true, "shouldMonitor": "specificAlbum", "shouldSearch": false,
        "rootFolderPath": root, "monitorNewItems": "none",
        "qualityProfileId": quality, "metadataProfileId": metadata, "tags": [],
    });
    let tested = send(&app, "POST", "/api/v1/importlist/test", Some(list.clone())).await;
    assert_eq!(tested.status, StatusCode::NO_CONTENT, "{}", tested.body);
    let made = send(&app, "POST", "/api/v1/importlist", Some(list.clone())).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let id = made.body["id"].as_i64().unwrap();
    // Lidarr's `ImportListUpdatedHandler`: the new list syncs now.
    let queued: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'ImportListSync' ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(queued, [json!({"musicDefinitionId": id})]);

    let sync = |body: Value| {
        let registry = &registry;
        async move {
            registry
                .get("ImportListSync")
                .unwrap()
                .start(command("ImportListSync", body))
                .await
                .unwrap()
                .unwrap()
        }
    };
    assert_eq!(
        sync(json!({"musicDefinitionId": id})).await,
        "Import List Sync Completed. Items found: 2, Artists added: 1, Albums added: 1"
    );
    let artists = send(&app, "GET", "/api/v1/artist", None).await.body;
    let artist = &artists[0];
    assert_eq!(artist["foreignArtistId"], ARTIST);
    assert_eq!(artist["monitored"], true);
    assert_eq!(artist["monitorNewItems"], "none");
    assert_eq!(artist["path"], format!("{root}/Made Up Band"));
    let artist_id = artist["id"].as_i64().unwrap();
    // The new artist's refresh monitors the listed album only.
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist_id], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    let monitored = |albums: &Value| -> Vec<(String, bool)> {
        albums
            .as_array()
            .unwrap()
            .iter()
            .map(|album| {
                (
                    album["foreignAlbumId"].as_str().unwrap().to_owned(),
                    album["monitored"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    let albums = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist_id}"),
        None,
    )
    .await;
    assert_eq!(
        monitored(&albums.body),
        [(KEPT.to_owned(), false), (LISTED.to_owned(), true)]
    );

    // An album in the library: the entire artist monitored, a search.
    let mut changed = send(&app, "GET", &format!("/api/v1/importlist/{id}"), None)
        .await
        .body;
    changed["shouldMonitor"] = json!("entireArtist");
    changed["shouldMonitorExisting"] = json!(true);
    changed["shouldSearch"] = json!(true);
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/importlist/{id}"),
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(
        sync(json!({"musicDefinitionId": id})).await,
        "Import List Sync Completed. Items found: 2, Artists added: 0, Albums added: 0"
    );
    let albums = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist_id}"),
        None,
    )
    .await;
    assert_eq!(
        monitored(&albums.body),
        [(KEPT.to_owned(), true), (LISTED.to_owned(), true)]
    );
    let searches: Vec<Value> = sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'MissingAlbumSearch' ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(searches, [json!({"artistId": artist_id})]);

    // A single the metadata profile leaves out, listed for the library's
    // artist: added by hand, to be searched as the list searches, the
    // artist refreshed (Lidarr's `BulkRefreshArtistCommand`).
    const SINGLE: &str = "aaaaaaaa-0000-0000-0000-000000000004";
    fake.serve(
        &format!("/series/{SERIES}?inc=release-group-rels"),
        json!({"id": SERIES, "relations": [
            {"type": "part of", "release_group": {"id": LISTED, "title": "Second"}},
            {"type": "part of", "release_group": {"id": EXCLUDED, "title": "Third"}},
            {"type": "part of", "release_group": {"id": SINGLE, "title": "A Single"}}
        ]}),
    );
    fake.serve(
        &format!("/release-group/{SINGLE}?inc=artist-credits"),
        json!({"id": SINGLE, "title": "A Single", "primary-type": "Single",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    fake.serve(
        &format!("/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group={SINGLE}"),
        json!({"release-count": 1, "releases": [{"id": "b4", "title": "Release",
               "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                   {"id": "b4-t1", "number": "1", "title": "One", "position": 1,
                    "length": 1000, "recording": {"id": "b4-r1"}}]}]}]}),
    );
    sqlx::query("DELETE FROM commands")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        sync(json!({"musicDefinitionId": id})).await,
        "Import List Sync Completed. Items found: 3, Artists added: 0, Albums added: 1"
    );
    let single: (String, bool, bool, bool) = sqlx::query_as(
        "SELECT add_type, monitored, any_release_ok, search_on_add FROM albums
         WHERE foreign_album_id = $1",
    )
    .bind(SINGLE)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(single, ("manual".to_owned(), true, true, true));
    let refreshes: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RefreshArtist'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        refreshes,
        [json!({"artistIds": [artist_id], "isNewArtist": true})]
    );

    // Every library at once: without TMDB only the music lists sync.
    assert_eq!(
        sync(json!({})).await,
        "Import List Sync Completed. Items found: 0, Artists added: 0, Albums added: 0",
        "the list isn't due again yet"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_import_lists_are_lidarrs(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = app(pool.clone());
    let schema = send(&app, "GET", "/api/v1/importlist/schema", None).await;
    spec.check(
        "get",
        "/api/v1/importlist/schema",
        schema.status,
        &schema.body,
    );
    let kinds: Vec<(&str, &str, i64)> = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| {
            (
                kind["implementation"].as_str().unwrap(),
                kind["listType"].as_str().unwrap(),
                kind["listOrder"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("CustomImport", "advanced", 4),
            ("HeadphonesImport", "other", 3),
            ("LastFmTag", "lastFm", 2),
            ("LastFmUser", "lastFm", 2),
            ("LidarrImport", "program", 0),
            ("MusicBrainzSeries", "other", 3),
        ]
    );
    let user = schema
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|kind| kind["implementation"] == "LastFmUser")
        .unwrap()
        .clone();
    assert_eq!(user["minRefreshInterval"], "12:00:00");
    assert_eq!(user["enableAutomaticAdd"], false, "the key is missing");
    assert_eq!(
        user["infoLink"],
        "https://wiki.servarr.com/lidarr/supported#lastfmuser"
    );

    // A list over a fake custom list.
    let fake = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = axum::Router::new().route(
            "/artists",
            axum::routing::get(|| async { axum::Json(json!([{"MusicBrainzId": ARTIST}])) }),
        );
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://127.0.0.1:{port}/artists")
    };
    let body = |root: &str, quality: Value, metadata: Value| {
        json!({
            "name": "Friends", "implementation": "CustomImport", "configContract": "CustomSettings",
            "fields": [{"name": "baseUrl", "value": fake}],
            "enableAutomaticAdd": true, "shouldMonitor": "entireArtist", "shouldSearch": true,
            "rootFolderPath": root, "monitorNewItems": "new",
            "qualityProfileId": quality, "metadataProfileId": metadata, "tags": [],
        })
    };
    let refused = send(
        &app,
        "POST",
        "/api/v1/importlist",
        Some(body("/nowhere", json!(0), json!(99))),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        messages(&refused.body),
        [
            "Root folder '/nowhere' does not exist",
            "'Quality Profile Id' must be greater than '0'.",
            "Metadata profile does not exist",
        ]
    );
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
    let tested = send(
        &app,
        "POST",
        "/api/v1/importlist/test",
        Some(body(&root, quality.clone(), metadata.clone())),
    )
    .await;
    assert_eq!(tested.status, StatusCode::NO_CONTENT, "{}", tested.body);
    let made = send(
        &app,
        "POST",
        "/api/v1/importlist",
        Some(body(&root, quality.clone(), metadata.clone())),
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let id = made.body["id"].as_i64().unwrap();
    let got = send(&app, "GET", &format!("/api/v1/importlist/{id}"), None).await;
    spec.check("get", "/api/v1/importlist/{id}", got.status, &got.body);
    for (key, value) in [
        ("shouldMonitor", json!("entireArtist")),
        ("monitorNewItems", json!("new")),
        ("shouldSearch", json!(true)),
        ("shouldMonitorExisting", json!(false)),
        ("qualityProfileId", quality.clone()),
        ("metadataProfileId", metadata.clone()),
        ("listType", json!("advanced")),
        ("minRefreshInterval", json!("06:00:00")),
    ] {
        assert_eq!(got.body[key], value, "{key}");
    }
    let mut changed = got.body.clone();
    changed["shouldMonitor"] = json!("SPECIFICALBUM");
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/importlist/{id}"),
        Some(changed),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    assert_eq!(saved.body["shouldMonitor"], "specificAlbum");
    let bulk = send(
        &app,
        "PUT",
        "/api/v1/importlist/bulk",
        Some(json!({"ids": [id], "enableAutomaticAdd": false})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::ACCEPTED, "{}", bulk.body);
    assert_eq!(bulk.body[0]["enableAutomaticAdd"], false);
    let tag = send(&app, "POST", "/api/v1/tag", Some(json!({"label": "lists"})))
        .await
        .body["id"]
        .clone();
    let tagged = send(
        &app,
        "PUT",
        "/api/v1/importlist/bulk",
        Some(json!({"ids": [id], "tags": [tag], "applyTags": "add"})),
    )
    .await;
    assert_eq!(tagged.body[0]["tags"], json!([tag]));
    let detail = send(&app, "GET", &format!("/api/v1/tag/detail/{tag}"), None).await;
    assert_eq!(detail.body["importListIds"], json!([id]));
    let all = send(&app, "GET", "/api/v1/importlist", None).await;
    spec.check("get", "/api/v1/importlist", all.status, &all.body);
    assert_eq!(all.body.as_array().unwrap().len(), 1);
    let shows = send(&app, "GET", "/api/v5/importlist", None).await;
    assert_eq!(shows.body, json!([]), "the shows' lists are their own");
    let gone = send(&app, "DELETE", &format!("/api/v1/importlist/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::OK);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_exclusions_are_lidarrs(pool: PgPool) {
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

    // The API's rules.
    let bad = send(
        &app,
        "POST",
        "/api/v1/importlistexclusion",
        Some(json!({"foreignId": "not-a-guid", "artistName": ""})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        messages(&bad.body),
        [
            "String is not a valid Guid",
            "'Artist Name' must not be empty."
        ]
    );
    let other = "99999999-8888-7777-6666-555555555555";
    let made = send(
        &app,
        "POST",
        "/api/v1/importlistexclusion",
        Some(json!({"foreignId": other, "artistName": "Someone"})),
    )
    .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let id = made.body["id"].as_i64().unwrap();
    assert_eq!(
        made.location.as_deref(),
        Some(format!("/api/v1/importlistexclusion/{id}").as_str())
    );
    let again = send(
        &app,
        "POST",
        "/api/v1/importlistexclusion",
        Some(json!({"foreignId": other, "artistName": "Someone"})),
    )
    .await;
    assert_eq!(
        messages(&again.body),
        ["This exclusion has already been added."]
    );
    let renamed = send(
        &app,
        "PUT",
        &format!("/api/v1/importlistexclusion/{id}"),
        Some(json!({"id": id, "foreignId": other, "artistName": "Someone Else"})),
    )
    .await;
    assert_eq!(renamed.status, StatusCode::ACCEPTED, "{}", renamed.body);
    let one = send(
        &app,
        "GET",
        &format!("/api/v1/importlistexclusion/{id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/importlistexclusion/{id}",
        one.status,
        &one.body,
    );
    assert_eq!(
        one.body,
        json!({"id": id, "foreignId": other, "artistName": "Someone Else"})
    );
    let gone = send(
        &app,
        "DELETE",
        &format!("/api/v1/importlistexclusion/{id}"),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::OK);

    // An album deleted with an exclusion stays away on refreshes.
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
    let refresh = || {
        registry
            .get("RefreshArtist")
            .unwrap()
            .start(command("RefreshArtist", json!({"artistIds": [artist]})))
    };
    refresh().await.unwrap();
    let titles = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|album| album["title"].as_str().unwrap().to_owned())
            .collect()
    };
    let albums = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist}"),
        None,
    )
    .await;
    let before = titles(&albums.body);
    assert!(before.contains(&"Second".to_owned()), "{before:?}");
    let second = albums
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|album| album["title"] == "Second")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/album/{second}?addImportListExclusion=true"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    refresh().await.unwrap();
    let after = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist}"),
        None,
    )
    .await;
    assert!(
        !titles(&after.body).contains(&"Second".to_owned()),
        "excluded"
    );
    assert_eq!(titles(&after.body).len(), before.len() - 1);

    // An artist deleted with one.
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v1/artist/{artist}?addImportListExclusion=true"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK);
    let all = send(&app, "GET", "/api/v1/importlistexclusion", None).await;
    spec.check("get", "/api/v1/importlistexclusion", all.status, &all.body);
    let pairs: Vec<(String, String)> = all
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|exclusion| {
            (
                exclusion["foreignId"].as_str().unwrap().to_owned(),
                exclusion["artistName"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        [
            ("a3".to_owned(), "Made Up Band - Second".to_owned()),
            (ARTIST.to_owned(), "Made Up Band".to_owned()),
        ]
    );
}

/// One count.
async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Refuses the album and artist delete notices until [`allow`].
async fn refuse_delete_notices(pool: &PgPool) {
    for statement in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN IF NEW.event IN ('AlbumDelete', 'ArtistDelete') THEN \
         RAISE EXCEPTION 'refused for the test'; END IF; RETURN NEW; END $$",
        "CREATE TRIGGER refuse BEFORE INSERT ON notification_events \
         FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(statement).execute(pool).await.unwrap();
    }
}

async fn allow(pool: &PgPool) {
    for statement in [
        "DROP TRIGGER refuse ON notification_events",
        "DROP FUNCTION refuse()",
    ] {
        sqlx::query(statement).execute(pool).await.unwrap();
    }
}

/// Audit X9: a delete with `addImportListExclusion` writes the
/// exclusion, the delete and its notice in one transaction. With the
/// notice refused, the delete fails and leaves no exclusion (and the
/// album or artist in place); once it can be queued, the same delete
/// records exactly one exclusion and one notice.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failed_delete_leaves_no_exclusion(pool: PgPool) {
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
    music_hook(&app).await;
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
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let artist = added.body["id"].as_i64().unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let second: i32 = sqlx::query_scalar("SELECT id FROM albums WHERE foreign_album_id = 'a3'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let exclusions = "SELECT count(*) FROM music_import_list_exclusions";

    // The album: its notice refused, nothing of the delete stays.
    refuse_delete_notices(&pool).await;
    let album_path = format!("/api/v1/album/{second}?addImportListExclusion=true");
    let failed = send(&app, "DELETE", &album_path, None).await;
    assert!(
        failed.status.is_server_error(),
        "the album's delete fails: {} {}",
        failed.status,
        failed.body
    );
    assert_eq!(
        count(&pool, exclusions).await,
        0,
        "no exclusion without the delete"
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM albums WHERE foreign_album_id = 'a3'"
        )
        .await,
        1,
        "the album stays"
    );
    allow(&pool).await;
    let deleted = send(&app, "DELETE", &album_path, None).await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.body);
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM music_import_list_exclusions WHERE foreign_id = 'a3'"
        )
        .await,
        1,
        "one exclusion of the album"
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM notification_events WHERE event = 'AlbumDelete'"
        )
        .await,
        1,
        "one AlbumDelete notice"
    );

    // The artist: the same.
    refuse_delete_notices(&pool).await;
    let artist_path = format!("/api/v1/artist/{artist}?addImportListExclusion=true");
    let failed = send(&app, "DELETE", &artist_path, None).await;
    assert!(
        failed.status.is_server_error(),
        "the artist's delete fails: {} {}",
        failed.status,
        failed.body
    );
    assert_eq!(
        count(&pool, exclusions).await,
        1,
        "only the album's exclusion, none for the artist"
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM artists").await,
        1,
        "the artist stays"
    );
    allow(&pool).await;
    let removed = send(&app, "DELETE", &artist_path, None).await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.body);
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM music_import_list_exclusions WHERE foreign_id = $1"
        )
        .bind(ARTIST)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1,
        "one exclusion of the artist"
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM notification_events WHERE event = 'ArtistDelete'"
        )
        .await,
        1,
        "one ArtistDelete notice"
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM artists").await,
        0,
        "the artist is gone"
    );
}

//! Albums: added, listed, edited, monitored and searched, and the album studio.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{self, Body};
use axum::http::{Request, StatusCode, header};
use denkeeper_db::Secret;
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

use crate::{SPEC, app_with_folders, delivered, music_hook, serve_artist, tagged_flac};

/// A WAV of three seconds' tone without tags: 16-bit mono, its pitch by
/// `track`.
fn untagged_wav(path: &std::path::Path, track: u32) {
    let rate = 44_100u32;
    let frames = rate * 3;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + frames * 2).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(rate.to_le_bytes());
    bytes.extend((rate * 2).to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend(16u16.to_le_bytes());
    bytes.extend(b"data");
    bytes.extend((frames * 2).to_le_bytes());
    for frame in 0..frames {
        let time = f64::from(frame) / f64::from(rate);
        let pitch = 220.0 * f64::from(track) * (1.0 + (time * 2.0).floor() / 8.0);
        let value = (8000.0 * (std::f64::consts::TAU * pitch * time).sin()) as i16;
        bytes.extend(value.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

/// A fake AcoustID answering every lookup with `answer`; the bodies it
/// was sent.
async fn fake_acoustid(
    answer: Value,
) -> (
    denkeeper_metadata::acoustid::AcoustIdClient,
    Arc<std::sync::Mutex<Vec<String>>>,
) {
    let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&bodies);
    let app = Router::new().route(
        "/v2/lookup",
        axum::routing::post(move |body: String| {
            let answer = answer.clone();
            let seen = Arc::clone(&seen);
            async move {
                seen.lock().unwrap().push(body);
                axum::Json(answer)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let client = denkeeper_metadata::acoustid::AcoustIdClient::with_base_url(
        format!("http://127.0.0.1:{port}/v2"),
        "test-key",
        std::time::Duration::ZERO,
    )
    .unwrap();
    (client, bodies)
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn albums_are_added_as_lidarrs(pool: PgPool) {
    let server_folders = TestFolders::new();
    const OTHER: &str = "77777777-2222-3333-4444-555555555555";
    let spec: &Spec = &SPEC;
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let credited = |group: &str, title: &str, artist: &str| {
        json!({"id": group, "title": title, "primary-type": "Single",
               "first-release-date": "2003",
               "artist-credit": [{"artist": {"id": artist, "name": "Someone"}}]})
    };
    fake.serve(
        "/release-group/a2?inc=artist-credits",
        credited("a2", "A Single", ARTIST),
    );
    fake.serve(
        "/release-group/f1?inc=artist-credits",
        credited("f1", "Guest Single", OTHER),
    );
    fake.serve(
        &format!("/artist/{OTHER}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": OTHER, "name": "Other Band", "sort-name": "Band, Other"}),
    );
    for (group, release) in [("a2", "b2"), ("f1", "e1")] {
        fake.serve(
            &format!("/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group={group}"),
            json!({"release-count": 1, "releases": [{"id": release, "title": "Release",
                   "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                       {"id": format!("{release}-t1"), "number": "1", "title": "One",
                        "position": 1, "length": 1000,
                        "recording": {"id": format!("{release}-r1")}}]}]}]}),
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
    let artist_body = |foreign: &str| {
        json!({"foreignArtistId": foreign, "rootFolderPath": root, "qualityProfileId": quality,
               "metadataProfileId": metadata, "monitored": true,
               "addOptions": {"monitor": "all", "searchForMissingAlbums": false}})
    };
    let mut added = artist_body(ARTIST);
    added["artistName"] = json!("Made Up Band");
    let artist = send(&app, "POST", "/api/v1/artist", Some(added)).await.body["id"]
        .as_i64()
        .unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    sqlx::query("DELETE FROM commands")
        .execute(&pool)
        .await
        .unwrap();

    // Lidarr's validators: the album's id, the artist's fields.
    let invalid = send(&app, "POST", "/api/v1/album", Some(json!({}))).await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let properties: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(properties, ["ForeignAlbumId", "Artist"]);
    let mut bad_artist = artist_body(ARTIST);
    bad_artist["qualityProfileId"] = json!(0);
    bad_artist["rootFolderPath"] = json!("/nowhere");
    let invalid = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "a2", "artist": bad_artist})),
    )
    .await;
    let properties: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(
        properties,
        ["Artist.QualityProfileId", "Artist.RootFolderPath"]
    );

    // The single the metadata profile leaves out, added by hand to the
    // library's artist: stored with its release, refreshed by itself.
    send(
        &app,
        "POST",
        "/api/v1/importlistexclusion",
        Some(json!({"foreignId": "a2", "artistName": "Made Up Band - A Single"})),
    )
    .await;
    let single = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "a2", "monitored": true,
                    "addOptions": {"searchForNewAlbum": true}, "artist": artist_body(ARTIST)})),
    )
    .await;
    assert_eq!(single.status, StatusCode::CREATED, "{}", single.body);
    spec.check("post", "/api/v1/album", single.status, &single.body);
    assert_eq!(single.body["title"], "A Single");
    assert_eq!(single.body["artistId"], artist);
    assert_eq!(single.body["monitored"], true);
    assert_eq!(single.body["releases"].as_array().unwrap().len(), 1);
    let single_id = single.body["id"].as_i64().unwrap();
    let exclusions = send(&app, "GET", "/api/v1/importlistexclusion", None).await;
    assert_eq!(exclusions.body, json!([]), "the album's exclusion is gone");
    let (add_type, search): (String, bool) =
        sqlx::query_as("SELECT add_type, search_on_add FROM albums WHERE id = $1")
            .bind(i32::try_from(single_id).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((add_type.as_str(), search), ("manual", true));
    let queued: Vec<(String, Value)> = sqlx::query_as("SELECT name, body FROM commands")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        queued,
        [(
            "RefreshAlbum".to_owned(),
            json!({"albumId": single_id, "isNewAlbum": true})
        )],
        "the artist was refreshed just now"
    );
    let again = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "a2", "artist": artist_body(ARTIST)})),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.body[0]["errorCode"], "AlbumExistsValidator");
    // The artist's refresh keeps it and searches it, as asked.
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command("RefreshArtist", json!({"artistIds": [artist]})))
        .await
        .unwrap();
    let kept = send(&app, "GET", &format!("/api/v1/album/{single_id}"), None).await;
    assert_eq!(kept.status, StatusCode::OK);
    let searched: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'AlbumSearch'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(searched, [json!({"albumIds": [single_id]})]);

    // Another artist's album: the artist is added with it and refreshed.
    sqlx::query("DELETE FROM commands")
        .execute(&pool)
        .await
        .unwrap();
    let guest = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "f1", "monitored": true, "artist": artist_body(OTHER)})),
    )
    .await;
    assert_eq!(guest.status, StatusCode::CREATED, "{}", guest.body);
    let other: i64 = sqlx::query_scalar(
        "SELECT a.id::bigint FROM artists a JOIN artist_metadata m ON m.id = a.artist_metadata_id
         WHERE m.foreign_artist_id = $1",
    )
    .bind(OTHER)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(guest.body["artistId"], other);
    assert_eq!(guest.body["artist"]["artistName"], "Other Band");
    let queued: Vec<(String, Value)> = sqlx::query_as("SELECT name, body FROM commands")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        queued,
        [(
            "RefreshArtist".to_owned(),
            json!({"artistIds": [other], "isNewArtist": true})
        )]
    );

    let unknown = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "zz", "artist": artist_body(ARTIST)})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        unknown.body[0]["errorMessage"],
        "An album with this ID was not found"
    );
}

/// Audit A7: an album's add is one transaction. With its refresh
/// refused, the add fails and leaves nothing: no album, and the
/// exclusion it would have removed still there.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failed_album_add_leaves_nothing(pool: PgPool) {
    let server_folders = TestFolders::new();
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    fake.serve(
        "/release-group/a2?inc=artist-credits",
        json!({"id": "a2", "title": "A Single", "primary-type": "Single",
               "first-release-date": "2003",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    fake.serve(
        "/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group=a2",
        json!({"release-count": 1, "releases": [{"id": "b2", "title": "Release",
               "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                   {"id": "b2-t1", "number": "1", "title": "One", "position": 1, "length": 1000,
                    "recording": {"id": "b2-r1"}}]}]}]}),
    );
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
    let artist_body = json!({"foreignArtistId": ARTIST, "artistName": "Made Up Band",
        "rootFolderPath": root, "qualityProfileId": quality, "metadataProfileId": metadata,
        "monitored": true, "addOptions": {"monitor": "all", "searchForMissingAlbums": false}});
    let artist = send(&app, "POST", "/api/v1/artist", Some(artist_body.clone()))
        .await
        .body["id"]
        .as_i64()
        .unwrap();
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();
    sqlx::query("DELETE FROM commands")
        .execute(&pool)
        .await
        .unwrap();
    // Stored directly: the API takes only MusicBrainz ids (Lidarr's
    // GuidValidator), which the fake's ids aren't.
    sqlx::query(
        "INSERT INTO music_import_list_exclusions (foreign_id, name)
         VALUES ('a2', 'Made Up Band - A Single')",
    )
    .execute(&pool)
    .await
    .unwrap();
    // The add's last write, its refresh, refused.
    for statement in [
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'refused for the test'; END $$",
        "CREATE TRIGGER refuse BEFORE INSERT ON commands \
         FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }

    let failed = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "a2", "monitored": true,
                    "addOptions": {"searchForNewAlbum": true}, "artist": artist_body.clone()})),
    )
    .await;
    assert!(
        failed.status.is_server_error(),
        "the add fails: {} {}",
        failed.status,
        failed.body
    );
    let albums: i64 =
        sqlx::query_scalar("SELECT count(*) FROM albums WHERE foreign_album_id = 'a2'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(albums, 0, "no half-added album");
    let exclusions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM music_import_list_exclusions WHERE foreign_id = 'a2'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(exclusions, 1, "the album's exclusion stays");

    // Once the refresh can be queued, the same add goes through.
    sqlx::query("DROP TRIGGER refuse ON commands")
        .execute(&pool)
        .await
        .unwrap();
    let added = send(
        &app,
        "POST",
        "/api/v1/album",
        Some(json!({"foreignAlbumId": "a2", "monitored": true,
                    "addOptions": {"searchForNewAlbum": true}, "artist": artist_body})),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn albums_are_listed_edited_monitored_and_searched(pool: PgPool) {
    let server_folders = TestFolders::new();
    let spec: &Spec = &SPEC;
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake);
    let other = "99999999-8888-7777-6666-555555555555";
    fake.serve(
        "/release-group?limit=25&query=second",
        json!({"release-groups": [
            {"id": "a3", "title": "Second", "primary-type": "Album", "score": 100,
             "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]},
            {"id": "c9", "title": "Second", "primary-type": "EP", "score": 80,
             "first-release-date": "2010-02-03",
             "artist-credit": [{"artist": {"id": other, "name": "Other Band"}}]}
        ]}),
    );
    fake.serve(
        "/release-group?limit=25&query=made up band",
        json!({"release-groups": [
            {"id": "c9", "title": "Made Up Band Covers", "primary-type": "Album", "score": 90,
             "artist-credit": [{"artist": {"id": other, "name": "Other Band"}}]}
        ]}),
    );
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    // Images: the album's cover from the "archive", the artist's from
    // "fanart.tv"; covers kept in the test's own folders.
    let images = fake.root_url();
    fake.serve_bytes("/caa/release-group/a3/front-500?", b"album jpeg");
    fake.serve(
        &format!("/fanart/music/{ARTIST}?api_key=fanart-test"),
        json!({"artistthumb": [{"url": format!("{images}/img/thumb.jpg")}],
               "hdmusiclogo": [{"url": format!("{images}/img/logo.png")}]}),
    );
    fake.serve_bytes("/img/thumb.jpg?", b"thumb jpeg");
    fake.serve_bytes("/img/logo.png?", b"logo png");
    let covers = Arc::new(
        denkeeper_metadata::cover_art::CoverArtClient::with_bases(
            format!("{images}/caa"),
            format!("{images}/fanart"),
            Some(Secret::new("fanart-test".to_owned())),
        )
        .unwrap(),
    );
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        Some(client.clone()),
        Some(covers),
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
    registry
        .get("RefreshArtist")
        .unwrap()
        .start(command(
            "RefreshArtist",
            json!({"artistIds": [artist], "isNewArtist": true}),
        ))
        .await
        .unwrap();

    let albums = send(
        &app,
        "GET",
        &format!("/api/v1/album?artistId={artist}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/album", albums.status, &albums.body);
    let titles: Vec<&str> = albums
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|album| album["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["First", "Second"]);
    let first = &albums.body[0];
    assert_eq!(first["releaseDate"], "2001-01-01T00:00:00Z");
    assert_eq!(first["releases"][0]["format"], "CD");
    // MusicBrainz's code, shown by name as Lidarr's.
    assert_eq!(first["releases"][0]["country"], json!(["United Kingdom"]));
    assert_eq!(first["mediumCount"], 1);
    assert_eq!(first["duration"], 2000);
    assert_eq!(first["statistics"]["totalTrackCount"], 2);
    assert!(
        first.get("artist").is_none(),
        "the album list leaves its artist out: {}",
        first
    );
    let first_id = first["id"].as_i64().unwrap();
    let second_id = albums.body[1]["id"].as_i64().unwrap();

    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    spec.check("get", "/api/v1/artist/{id}", got.status, &got.body);
    assert_eq!(got.body["lastAlbum"]["title"], "Second");
    assert!(got.body.get("nextAlbum").is_none(), "nothing announced");

    let poster = &got.body["images"][0];
    assert_eq!(poster["coverType"], "poster");
    assert_eq!(poster["remoteUrl"], format!("{images}/img/thumb.jpg"));
    assert_eq!(poster["extension"], ".jpg");
    let local = poster["url"].as_str().unwrap();
    assert!(
        local.starts_with(&format!(
            "/MediaCover/Artists/{artist}/poster.jpg?lastWrite="
        )),
        "{local}"
    );
    assert_eq!(got.body["images"][1]["coverType"], "clearlogo");
    assert_eq!(got.body["images"][1]["extension"], ".png");
    let cover = &albums.body[1]["images"][0];
    assert_eq!(cover["coverType"], "cover");
    assert_eq!(
        cover["remoteUrl"],
        "https://coverartarchive.org/release-group/a3/front"
    );
    assert!(
        cover["url"].as_str().unwrap().starts_with(&format!(
            "/MediaCover/Albums/{second_id}/cover.jpg?lastWrite="
        )),
        "the cover is served from the local cover cache: {}",
        cover
    );
    assert_eq!(first["images"], json!([]), "no front cover in the archive");
    let image = |uri: String| {
        app.clone().oneshot(
            Request::get(uri)
                .header("X-Api-Key", KEY)
                .body(Body::empty())
                .unwrap(),
        )
    };
    let served = image(format!(
        "/api/v1/mediacover/album/{second_id}/cover-250.jpg"
    ))
    .await
    .unwrap();
    assert_eq!(served.status(), StatusCode::OK);
    assert_eq!(served.headers()[header::CONTENT_TYPE], "image/jpeg");
    let bytes = body::to_bytes(served.into_body(), 1024).await.unwrap();
    assert_eq!(&bytes[..], b"album jpeg", "the full size stands in for 250");
    let logo = image(format!("/api/v1/mediacover/artist/{artist}/clearlogo.png"))
        .await
        .unwrap();
    assert_eq!(logo.headers()[header::CONTENT_TYPE], "image/png");
    let missing = image(format!("/api/v1/mediacover/album/{first_id}/cover.jpg"))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    // Tracks: the album's monitored release's, a release's, by id.
    let none = send(&app, "GET", "/api/v1/track", None).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let tracks = send(
        &app,
        "GET",
        &format!("/api/v1/track?albumId={first_id}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/track", tracks.status, &tracks.body);
    let titles: Vec<&str> = tracks
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|track| track["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["One", "Two"]);
    assert_eq!(tracks.body[0]["artistId"], artist);
    assert_eq!(tracks.body[0]["foreignTrackId"], "b1-t1");
    let all = send(
        &app,
        "GET",
        &format!("/api/v1/track?artistId={artist}"),
        None,
    )
    .await;
    assert_eq!(all.body.as_array().unwrap().len(), 4);
    let release = albums.body[0]["releases"][0]["id"].clone();
    let by_release = send(
        &app,
        "GET",
        &format!("/api/v1/track?albumReleaseId={release}"),
        None,
    )
    .await;
    assert_eq!(by_release.body.as_array().unwrap().len(), 2);
    let id = tracks.body[1]["id"].clone();
    let one = send(&app, "GET", &format!("/api/v1/track/{id}"), None).await;
    spec.check("get", "/api/v1/track/{id}", one.status, &one.body);
    assert_eq!(one.body["title"], "Two");
    let by_ids = send(&app, "GET", &format!("/api/v1/track?trackIds={id}"), None).await;
    assert_eq!(by_ids.body.as_array().unwrap().len(), 1);

    let album = send(&app, "GET", &format!("/api/v1/album/{first_id}"), None).await;
    spec.check("get", "/api/v1/album/{id}", album.status, &album.body);
    assert_eq!(album.body["artist"]["id"], artist);

    let monitored = send(
        &app,
        "PUT",
        "/api/v1/album/monitor",
        Some(json!({"albumIds": [second_id, 9999], "monitored": false})),
    )
    .await;
    assert_eq!(monitored.status, StatusCode::ACCEPTED);
    // The spec gives this no body; Lidarr's controller answers the albums.
    assert_eq!(monitored.body.as_array().unwrap().len(), 1);
    assert_eq!(monitored.body[0]["monitored"], false);
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    assert_eq!(
        got.body["lastAlbum"]["title"], "First",
        "only monitored albums count"
    );

    let mut edit = album.body.clone();
    edit["anyReleaseOk"] = json!(false);
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/album/{first_id}"),
        Some(edit),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check("put", "/api/v1/album/{id}", edited.status, &edited.body);
    assert_eq!(edited.body["anyReleaseOk"], false);

    let one = send(&app, "GET", "/api/v1/album?foreignAlbumId=a1", None).await;
    assert_eq!(one.body.as_array().unwrap().len(), 1);
    let all = send(
        &app,
        "GET",
        "/api/v1/album?foreignAlbumId=a1&includeAllArtistAlbums=true",
        None,
    )
    .await;
    assert_eq!(all.body.as_array().unwrap().len(), 2);

    let found = send(&app, "GET", "/api/v1/album/lookup?term=Second", None).await;
    spec.check("get", "/api/v1/album/lookup", found.status, &found.body);
    assert_eq!(found.body[0]["id"], second_id, "the library's album");
    assert_eq!(found.body[0]["artist"]["id"], artist);
    assert_eq!(found.body[1]["id"], 0);
    assert_eq!(found.body[1]["albumType"], "EP");
    assert_eq!(found.body[1]["releaseDate"], "2010-02-03T00:00:00Z");
    assert_eq!(found.body[1]["artist"]["artistName"], "Other Band");
    assert_eq!(found.body[1]["artist"]["folder"], "Other Band");

    let searched = send(&app, "GET", "/api/v1/search?term=Made%20Up%20Band", None).await;
    spec.check("get", "/api/v1/search", searched.status, &searched.body);
    assert_eq!(searched.body[0]["id"], 1);
    assert_eq!(searched.body[0]["foreignId"], ARTIST);
    assert_eq!(
        searched.body[0]["artist"]["id"], artist,
        "by score, the library's artist"
    );
    assert_eq!(searched.body[1]["id"], 2);
    assert_eq!(searched.body[1]["album"]["title"], "Made Up Band Covers");

    // Identification (19h4b): files tagged as First's tracks, as the
    // release their tags name, with no fitting artist, and under
    // overrides.
    use denkeeper_matching::music_distance::{FileTrackInfo, LocalTrack};
    use denkeeper_server::music_import::identification::{
        IdentificationConfig, IdentificationOverrides, identify,
    };
    let tagged = |artist: &str, album: &str, release: Option<&str>| -> Vec<LocalTrack> {
        ["One", "Two"]
            .iter()
            .zip(1..)
            .map(|(title, number)| LocalTrack {
                path: format!("/incoming/{album}/{number:02} {title}.flac"),
                info: FileTrackInfo {
                    clean_title: Some((*title).to_owned()),
                    artist_title: Some(artist.to_owned()),
                    album_title: Some(album.to_owned()),
                    track_numbers: vec![number],
                    disc_number: 1,
                    disc_count: 1,
                    year: 2001,
                    release_mb_id: release.map(str::to_owned),
                    duration: 1.0,
                    ..FileTrackInfo::default()
                },
                ..LocalTrack::default()
            })
            .collect()
    };
    let none = IdentificationOverrides::default();
    let config = IdentificationConfig::default();
    let found = identify(
        &pool,
        tagged("Made Up Band", "First", None),
        none,
        config,
        2026,
    )
    .await
    .unwrap();
    assert_eq!(found.len(), 1);
    let release = found[0].release.as_ref().unwrap();
    assert_eq!(release.release.foreign_release_id, "b1");
    assert_eq!(i64::from(release.album_id), first_id);
    assert!(
        found[0].distance.normalized_distance() < 0.15,
        "{:?}",
        found[0].distance
    );
    let mapped: Vec<i32> = found[0]
        .files
        .iter()
        .map(|file| file.mapped.as_ref().unwrap().0)
        .collect();
    assert_eq!(mapped, release.track_ids, "One to One, Two to Two");

    // Fingerprints (19k3): files without tags are found by the
    // recordings AcoustID gives for them, when fingerprinting is allowed.
    use denkeeper_server::music_import::identification::identify_with;
    let (acoustid, bodies) = fake_acoustid(json!({"status": "ok", "fingerprints": [
        {"index": 0, "results": [{"id": "x", "score": 0.9, "recordings": [{"id": "b1-r1"}]}]},
        {"index": 1, "results": [{"id": "y", "score": 0.8, "recordings": [{"id": "b1-r2"}]}]}
    ]}))
    .await;
    let untagged_folder = tempfile::tempdir().unwrap();
    let untagged: Vec<LocalTrack> = (1..=2)
        .map(|track| {
            let path = untagged_folder.path().join(format!("{track}.wav"));
            untagged_wav(&path, track);
            LocalTrack {
                path: path.to_string_lossy().into_owned(),
                ..LocalTrack::default()
            }
        })
        .collect();
    let by_tags = identify(&pool, untagged.clone(), none, config, 2026)
        .await
        .unwrap();
    assert!(by_tags[0].release.is_none(), "no tags, no candidate");
    assert!(
        bodies.lock().unwrap().is_empty(),
        "with fingerprinting off, AcoustID is never asked"
    );
    let by_prints = identify_with(&pool, untagged, none, config, 2026, Some(&acoustid))
        .await
        .unwrap();
    let printed = by_prints[0].release.as_ref().unwrap();
    assert_eq!(printed.release.foreign_release_id, "b1");
    let mapped: Vec<i32> = by_prints[0]
        .files
        .iter()
        .map(|file| file.mapped.as_ref().unwrap().0)
        .collect();
    assert_eq!(mapped, printed.track_ids, "each file to its recording");
    let sent = bodies.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "one lookup for both files: {sent:?}");
    assert!(
        sent[0].starts_with(
            "client=test-key&format=json&meta=recordingids&batch=1&duration.0=3&fingerprint.0=AQAA"
        ),
        "{}",
        sent[0]
    );
    let by_tag = identify(
        &pool,
        tagged("Made Up Band", "First", Some("b3")),
        none,
        config,
        2026,
    )
    .await
    .unwrap();
    assert_eq!(
        by_tag[0]
            .release
            .as_ref()
            .unwrap()
            .release
            .foreign_release_id,
        "b3",
        "the release the tags name"
    );
    let nobody = identify(&pool, tagged("Nobody", "Nothing", None), none, config, 2026)
        .await
        .unwrap();
    assert!(
        nobody[0].release.is_none(),
        "tags naming no known artist find no release"
    );
    let second_album = IdentificationOverrides {
        album_id: Some(i32::try_from(second_id).unwrap()),
        ..IdentificationOverrides::default()
    };
    let chosen = identify(
        &pool,
        tagged("Made Up Band", "First", None),
        second_album,
        config,
        2026,
    )
    .await
    .unwrap();
    assert_eq!(
        chosen[0]
            .release
            .as_ref()
            .unwrap()
            .release
            .foreign_release_id,
        "b3",
        "the album chosen"
    );
    let artist_only = IdentificationOverrides {
        artist_id: Some(i32::try_from(artist).unwrap()),
        ..IdentificationOverrides::default()
    };
    let unknown_album = identify(
        &pool,
        tagged("Made Up Band", "Nothing", None),
        artist_only,
        config,
        2026,
    )
    .await
    .unwrap();
    assert!(
        unknown_album[0].release.is_none(),
        "an album title the artist doesn't have finds no release"
    );
    assert_eq!(
        unknown_album[0].overrides, artist_only,
        "the overrides as given"
    );

    // Import decisions (19h5b): a download of First's two tracks is
    // approved, one track alone misses the other, a file that is gone
    // can't be read, and files in the library may miss tracks.
    use denkeeper_profiles::upgradable::ProperDownloadTypes;
    use denkeeper_server::music_import::music_import_decision::{
        DownloadSource, MusicImportRequest, MusicImportSettings, music_import_decisions,
    };
    let download = tempfile::tempdir().unwrap();
    let paths: Vec<std::path::PathBuf> = ["One", "Two"]
        .iter()
        .zip(1..)
        .map(|(title, number)| {
            let path = download.path().join(format!("0{number} - {title}.flac"));
            tagged_flac(&path, "Made Up Band", "First", title, number);
            path
        })
        .collect();
    let request = MusicImportRequest {
        download: Some(DownloadSource {
            title: "Made Up Band - First (2001) [FLAC]-GRP".to_owned(),
            download_id: "hash".to_owned(),
        }),
        new_download: true,
        scene_source: true,
        ..MusicImportRequest::default()
    };
    let settings = MusicImportSettings {
        propers: ProperDownloadTypes::PreferAndUpgrade,
        minimum_free_space: None,
        working_folders: Vec::new(),
        fingerprinting: None,
    };
    let decisions = music_import_decisions(&pool, paths.clone(), &request, &settings, 2026)
        .await
        .unwrap();
    let first_tracks = release.track_ids.clone();
    type Summary<'a> = (Option<i64>, Vec<i32>, Vec<String>, &'a str);
    let summary: Vec<Summary<'_>> = decisions
        .iter()
        .map(|decision| {
            (
                decision.album_id.map(i64::from),
                decision.track_ids.clone(),
                decision.rejections.clone(),
                decision.file.quality.quality.name,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (Some(first_id), vec![first_tracks[0]], Vec::new(), "FLAC"),
            (Some(first_id), vec![first_tracks[1]], Vec::new(), "FLAC"),
        ]
    );
    assert_eq!(decisions[0].file.release_group.as_deref(), Some("GRP"));
    assert_eq!(
        decisions[0].file.scene_name.as_deref(),
        Some("Made Up Band - First (2001) [FLAC]-GRP")
    );
    let gone = download.path().join("03 - Gone.flac");
    let alone = music_import_decisions(
        &pool,
        vec![paths[0].clone(), gone],
        &MusicImportRequest {
            new_download: true,
            ..MusicImportRequest::default()
        },
        &settings,
        2026,
    )
    .await
    .unwrap();
    assert_eq!(alone[0].rejections, ["Unexpected error processing file"]);
    assert!(
        alone[1]
            .rejections
            .contains(&"Has missing tracks".to_owned()),
        "{:?}",
        alone[1].rejections
    );
    let rescan = music_import_decisions(
        &pool,
        vec![paths[0].clone()],
        &MusicImportRequest::default(),
        &settings,
        2026,
    )
    .await
    .unwrap();
    assert_eq!(
        rescan[0].rejections,
        Vec::<String>::new(),
        "files in the library may miss tracks"
    );

    // Track files (19h3): First's two tracks, each in a file under the
    // artist's folder, and an unmapped file.
    let artist_path = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None)
        .await
        .body["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let folder = std::path::Path::new(&artist_path).join("First (2001)");
    std::fs::create_dir_all(&folder).unwrap();
    let track_ids: Vec<i32> = sqlx::query_scalar(
        "SELECT t.id FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
         WHERE r.album_id = $1 AND r.monitored ORDER BY t.absolute_track_number",
    )
    .bind(i32::try_from(first_id).unwrap())
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut file_ids = Vec::new();
    for (index, track) in track_ids.iter().enumerate() {
        let path = folder.join(format!("0{} - Song.flac", index + 1));
        std::fs::write(&path, vec![0u8; 1000]).unwrap();
        let id: i32 = sqlx::query_scalar(
            r#"INSERT INTO track_files (album_id, path, size, modified, quality_id,
                                        release_group, media_info)
               VALUES ($1, $2, 1000, now(), 6, 'GRP',
                       '{"audioFormat": "Flac Audio", "audioBitrate": 900,
                         "audioChannels": 2, "audioBits": 16, "audioSampleRate": 44100}')
               RETURNING id"#,
        )
        .bind(i32::try_from(first_id).unwrap())
        .bind(path.to_str().unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE tracks SET track_file_id = $1 WHERE id = $2")
            .bind(id)
            .bind(track)
            .execute(&pool)
            .await
            .unwrap();
        file_ids.push(id);
    }
    let elsewhere = tempfile::tempdir().unwrap();
    let unmapped_path = elsewhere.path().join("Stray.mp3");
    std::fs::write(&unmapped_path, b"not audio").unwrap();
    let unmapped: i32 = sqlx::query_scalar(
        "INSERT INTO track_files (path, size, modified, quality_id)
         VALUES ($1, 9, now(), 4) RETURNING id",
    )
    .bind(unmapped_path.to_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();

    // With the library's files of First counting, one new file is
    // identified with the two already there.
    let with_existing = identify(
        &pool,
        tagged("Made Up Band", "First", None)[..1].to_vec(),
        none,
        IdentificationConfig {
            include_existing: true,
            ..IdentificationConfig::default()
        },
        2026,
    )
    .await
    .unwrap();
    let existing: Vec<bool> = with_existing[0]
        .files
        .iter()
        .map(|file| file.existing)
        .collect();
    assert_eq!(existing, [false, true, true]);

    let none = send(&app, "GET", "/api/v1/trackfile", None).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    let unknown = send(&app, "GET", "/api/v1/trackfile?artistId=9999", None).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let files = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?artistId={artist}"),
        None,
    )
    .await;
    spec.check("get", "/api/v1/trackfile", files.status, &files.body);
    assert_eq!(files.body.as_array().unwrap().len(), 2);
    let file = &files.body[0];
    assert_eq!(file["artistId"], artist);
    assert_eq!(file["albumId"], first_id);
    assert_eq!(file["quality"]["quality"]["name"], "FLAC");
    assert_eq!(file["qualityWeight"], 23, "FLAC's weight and version 1");
    assert_eq!(file["releaseGroup"], "GRP");
    assert_eq!(file["customFormats"], json!([]));
    assert_eq!(file["mediaInfo"]["audioCodec"], "FLAC");
    assert_eq!(file["mediaInfo"]["audioBitRate"], "900 kbps");
    assert_eq!(file["mediaInfo"]["audioBits"], "16bit");
    assert_eq!(file["mediaInfo"]["audioSampleRate"], "44.1kHz");
    let by_albums = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile?albumId={second_id}&albumId={first_id}"),
        None,
    )
    .await;
    assert_eq!(by_albums.body.as_array().unwrap().len(), 2);
    let stray = send(&app, "GET", "/api/v1/trackfile?unmapped=true", None).await;
    assert_eq!(stray.body.as_array().unwrap().len(), 1);
    assert_eq!(stray.body[0]["artistId"], 0);
    assert_eq!(stray.body[0]["albumId"], 0);
    assert!(
        stray.body[0].get("customFormats").is_none(),
        "an unmapped file has no custom formats: {}",
        stray.body
    );
    let one = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile/{}", file_ids[0]),
        None,
    )
    .await;
    spec.check("get", "/api/v1/trackfile/{id}", one.status, &one.body);
    assert_eq!(
        one.body["audioTags"]["quality"]["quality"]["name"], "FLAC",
        "not audio: the quality from the name"
    );
    assert_eq!(one.body["audioTags"]["trackNumbers"], json!([]));

    let tracks = send(
        &app,
        "GET",
        &format!("/api/v1/track?albumId={first_id}"),
        None,
    )
    .await;
    assert_eq!(tracks.body[0]["hasFile"], true);
    assert_eq!(tracks.body[0]["trackFileId"], file_ids[0]);
    let album = send(&app, "GET", &format!("/api/v1/album/{first_id}"), None).await;
    assert_eq!(album.body["statistics"]["trackFileCount"], 2);
    assert_eq!(album.body["statistics"]["sizeOnDisk"], 2000);
    assert_eq!(album.body["statistics"]["percentOfTracks"], 100.0);
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None).await;
    assert_eq!(got.body["statistics"]["trackFileCount"], 2);
    assert_eq!(got.body["statistics"]["sizeOnDisk"], 2000);

    let mut edit = file.clone();
    edit["quality"] = json!({"quality": {"id": 4}, "revision": {"version": 2}});
    edit["releaseGroup"] = json!("NEW");
    edit["sceneName"] = json!("Made.Up.Band-First-2001-NEW");
    let edited = send(
        &app,
        "PUT",
        &format!("/api/v1/trackfile/{}", file_ids[0]),
        Some(edit),
    )
    .await;
    assert_eq!(edited.status, StatusCode::ACCEPTED, "{}", edited.body);
    spec.check("put", "/api/v1/trackfile/{id}", edited.status, &edited.body);
    assert_eq!(edited.body["quality"]["quality"]["name"], "MP3-320");
    assert_eq!(edited.body["quality"]["revision"]["version"], 2);
    assert_eq!(edited.body["releaseGroup"], "NEW");
    assert!(
        edited.body.get("sceneName").is_none(),
        "Lidarr never takes a scene name"
    );
    let editor = send(
        &app,
        "PUT",
        "/api/v1/trackfile/editor",
        Some(json!({"trackFileIds": file_ids, "quality": {"quality": {"id": 6}}})),
    )
    .await;
    assert_eq!(editor.status, StatusCode::ACCEPTED);
    assert_eq!(editor.body.as_array().unwrap().len(), 2);
    assert_eq!(editor.body[0]["quality"]["quality"]["name"], "FLAC");
    assert_eq!(editor.body[0]["releaseGroup"], "NEW", "kept");

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/trackfile/{}", file_ids[0]),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert!(
        !folder.join("01 - Song.flac").exists(),
        "deleting the track file removes it from disk"
    );
    let history: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM music_history
         WHERE event_type = 'trackFileDeleted' AND track_id = $1 AND data->>'reason' = 'Manual'",
    )
    .bind(track_ids[0])
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(history, 1);
    let gone = send(
        &app,
        "GET",
        &format!("/api/v1/trackfile/{}", file_ids[0]),
        None,
    )
    .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let tracks = send(
        &app,
        "GET",
        &format!("/api/v1/track?albumId={first_id}"),
        None,
    )
    .await;
    assert_eq!(tracks.body[0]["hasFile"], false);
    let bulk = send(
        &app,
        "DELETE",
        "/api/v1/trackfile/bulk",
        Some(json!({"trackFileIds": [unmapped]})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK);
    assert_eq!(bulk.body, json!({}));
    assert!(
        !unmapped_path.exists(),
        "the bulk delete removes the unmapped file from disk"
    );

    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v1/album/{first_id}?deleteFiles=true"),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert!(
        !folder.join("02 - Song.flac").exists(),
        "the album's files go with it"
    );
    let again = send(&app, "DELETE", &format!("/api/v1/album/{first_id}"), None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    let left = send(&app, "GET", "/api/v1/album", None).await;
    assert_eq!(left.body.as_array().unwrap().len(), 1);

    // The music's Webhook heard the album deletes.
    let bodies = delivered(&pool, &hook).await;
    let deleted = bodies
        .iter()
        .find(|body| body["eventType"] == "AlbumDelete")
        .unwrap_or_else(|| panic!("{bodies:?}"));
    assert!(deleted["album"]["title"].is_string(), "{deleted}");
    assert!(deleted["artist"]["mbId"].is_string(), "{deleted}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn album_studio_monitors_artists_and_albums(pool: PgPool) {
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
    // "First" has a file, "Second" is missing.
    sqlx::query(
        "INSERT INTO track_files (album_id, path, size, modified, quality_id)
         SELECT (SELECT id FROM albums WHERE title = 'First'), '/music/one.flac', 4, now(),
                min(quality) FROM music_quality_definitions",
    )
    .execute(&pool)
    .await
    .unwrap();
    let monitored = || {
        let app = app.clone();
        async move {
            let albums = send(
                &app,
                "GET",
                &format!("/api/v1/album?artistId={artist}"),
                None,
            )
            .await;
            albums
                .body
                .as_array()
                .unwrap()
                .iter()
                .map(|album| {
                    (
                        album["title"].as_str().unwrap().to_owned(),
                        album["monitored"] == true,
                    )
                })
                .collect::<Vec<_>>()
        }
    };
    let studio = |body: Value| {
        let app = app.clone();
        async move {
            let reply = send(&app, "POST", "/api/v1/albumstudio", Some(body)).await;
            assert_eq!(reply.status, StatusCode::ACCEPTED, "{}", reply.body);
            assert_eq!(reply.body, json!({}));
        }
    };
    let owned = |pairs: [(&str, bool); 2]| pairs.map(|(title, on)| (title.to_owned(), on)).to_vec();

    studio(
        json!({"artist": [{"id": artist, "monitored": true}, {"id": 9999}],
                  "monitoringOptions": {"monitor": "existing"}, "monitorNewItems": "new"}),
    )
    .await;
    assert_eq!(
        monitored().await,
        owned([("First", true), ("Second", false)])
    );
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None)
        .await
        .body;
    assert_eq!(got["monitorNewItems"], "new");
    assert_eq!(got["monitored"], true);
    // The enum by number, as Lidarr's converter reads it; an unknown
    // value is a 400.
    studio(json!({"artist": [{"id": artist}], "monitorNewItems": 1})).await;
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None)
        .await
        .body;
    assert_eq!(got["monitorNewItems"], "none", "1 is None");
    let unknown = send(
        &app,
        "POST",
        "/api/v1/albumstudio",
        Some(json!({"artist": [{"id": artist}], "monitorNewItems": "sometimes"})),
    )
    .await;
    assert_eq!(
        unknown.status,
        StatusCode::BAD_REQUEST,
        "an unknown monitorNewItems: {}",
        unknown.body
    );

    studio(json!({"artist": [{"id": artist}], "monitoringOptions": {"monitor": "missing"}})).await;
    assert_eq!(
        monitored().await,
        owned([("First", false), ("Second", true)])
    );

    // `none` unmonitors the artist too; no options change the artist only.
    studio(json!({"artist": [{"id": artist, "monitored": true}],
                  "monitoringOptions": {"monitor": "none"}}))
    .await;
    assert_eq!(
        monitored().await,
        owned([("First", false), ("Second", false)])
    );
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None)
        .await
        .body;
    assert_eq!(got["monitored"], false);
    studio(json!({"artist": [{"id": artist, "monitored": true}]})).await;
    let got = send(&app, "GET", &format!("/api/v1/artist/{artist}"), None)
        .await
        .body;
    assert_eq!(got["monitored"], true);
    assert_eq!(
        monitored().await,
        owned([("First", false), ("Second", false)])
    );
}

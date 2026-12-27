//! The music API (`/api/v1`, Lidarr's; D177) against a real PostgreSQL
//! 19, every response checked against Lidarr's vendored OpenAPI spec
//! (`crates/denkeeper-api/openapi/lidarr-v1.json`).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test api_v1
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use denkeeper_db::commands::Registry;
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_fakes::webhook::FakeReceiver;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_server::folders::Folders;
use denkeeper_test_support::app::{KEY, MATCHED_ROUTE, TestApp, TestFolders, api_router_alone};
use denkeeper_test_support::fixtures::{self, ARTIST, FlacTags, command};
use denkeeper_test_support::http::send;
use denkeeper_test_support::spec::{Spec, Statuses};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

mod albums;
mod approved_import;
mod artists;
mod downloads_import;
mod import_lists;
mod profiles;
mod providers;
mod releases;
mod rescan;
mod settings;
mod system;

/// The routes this build serves under `/api/v1`; each must exist in
/// Lidarr's spec, and each of the spec's operations the API router
/// serves must be here (`every_operation_served_is_listed`).
const ROUTES: &[(&str, &str)] = &[
    ("get", "/api/v1/system/status"),
    ("get", "/api/v1/artist"),
    ("post", "/api/v1/artist"),
    ("get", "/api/v1/artist/lookup"),
    ("get", "/api/v1/artist/{id}"),
    ("put", "/api/v1/artist/{id}"),
    ("delete", "/api/v1/artist/{id}"),
    ("get", "/api/v1/album"),
    ("post", "/api/v1/album"),
    ("get", "/api/v1/album/lookup"),
    ("put", "/api/v1/album/monitor"),
    ("get", "/api/v1/album/{id}"),
    ("put", "/api/v1/album/{id}"),
    ("delete", "/api/v1/album/{id}"),
    ("get", "/api/v1/search"),
    ("get", "/api/v1/release"),
    ("post", "/api/v1/release"),
    ("post", "/api/v1/release/push"),
    ("get", "/api/v1/manualimport"),
    ("post", "/api/v1/manualimport"),
    ("get", "/api/v1/rename"),
    ("get", "/api/v1/retag"),
    ("get", "/api/v1/wanted/missing"),
    ("get", "/api/v1/wanted/missing/{id}"),
    ("get", "/api/v1/wanted/cutoff"),
    ("get", "/api/v1/wanted/cutoff/{id}"),
    ("get", "/api/v1/queue"),
    ("delete", "/api/v1/queue/{id}"),
    ("delete", "/api/v1/queue/bulk"),
    ("post", "/api/v1/queue/grab/{id}"),
    ("post", "/api/v1/queue/grab/bulk"),
    ("post", "/api/v1/history/failed/{id}"),
    ("get", "/api/v1/queue/status"),
    ("get", "/api/v1/queue/details"),
    ("get", "/api/v1/history"),
    ("get", "/api/v1/history/since"),
    ("get", "/api/v1/history/artist"),
    ("get", "/api/v1/blocklist"),
    ("delete", "/api/v1/blocklist/{id}"),
    ("delete", "/api/v1/blocklist/bulk"),
    ("get", "/api/v1/track"),
    ("get", "/api/v1/track/{id}"),
    ("get", "/api/v1/config/host"),
    ("get", "/api/v1/config/host/{id}"),
    ("put", "/api/v1/config/host/{id}"),
    ("get", "/api/v1/config/mediamanagement"),
    ("get", "/api/v1/config/mediamanagement/{id}"),
    ("put", "/api/v1/config/mediamanagement/{id}"),
    ("get", "/api/v1/config/metadataprovider"),
    ("get", "/api/v1/config/metadataprovider/{id}"),
    ("put", "/api/v1/config/metadataprovider/{id}"),
    ("get", "/api/v1/config/ui"),
    ("get", "/api/v1/config/ui/{id}"),
    ("put", "/api/v1/config/ui/{id}"),
    ("get", "/api/v1/calendar"),
    ("get", "/api/v1/calendar/{id}"),
    ("get", "/feed/v1/calendar/lidarr.ics"),
    ("put", "/api/v1/artist/editor"),
    ("delete", "/api/v1/artist/editor"),
    ("post", "/api/v1/albumstudio"),
    ("get", "/api/v1/log"),
    ("get", "/api/v1/log/file"),
    ("get", "/api/v1/log/file/{filename}"),
    ("get", "/api/v1/system/backup"),
    ("delete", "/api/v1/system/backup/{id}"),
    ("post", "/api/v1/system/backup/restore/{id}"),
    ("post", "/api/v1/system/backup/restore/upload"),
    ("post", "/api/v1/system/restart"),
    ("post", "/api/v1/system/shutdown"),
    ("get", "/api/v1/system/task"),
    ("get", "/api/v1/system/task/{id}"),
    ("get", "/api/v1/diskspace"),
    ("get", "/api/v1/filesystem"),
    ("get", "/api/v1/filesystem/type"),
    ("get", "/api/v1/filesystem/mediafiles"),
    ("get", "/api/v1/customfilter"),
    ("post", "/api/v1/customfilter"),
    ("get", "/api/v1/customfilter/{id}"),
    ("put", "/api/v1/customfilter/{id}"),
    ("delete", "/api/v1/customfilter/{id}"),
    ("get", "/api/v1/language"),
    ("get", "/api/v1/language/{id}"),
    ("get", "/api/v1/parse"),
    ("get", "/api/v1/health"),
    ("get", "/api/v1/autotagging"),
    ("post", "/api/v1/autotagging"),
    ("get", "/api/v1/autotagging/schema"),
    ("get", "/api/v1/autotagging/{id}"),
    ("put", "/api/v1/autotagging/{id}"),
    ("delete", "/api/v1/autotagging/{id}"),
    ("get", "/api/v1/importlist"),
    ("post", "/api/v1/importlist"),
    ("get", "/api/v1/importlist/{id}"),
    ("put", "/api/v1/importlist/{id}"),
    ("delete", "/api/v1/importlist/{id}"),
    ("put", "/api/v1/importlist/bulk"),
    ("delete", "/api/v1/importlist/bulk"),
    ("get", "/api/v1/importlist/schema"),
    ("post", "/api/v1/importlist/test"),
    ("post", "/api/v1/importlist/testall"),
    ("post", "/api/v1/importlist/action/{name}"),
    ("get", "/api/v1/importlistexclusion"),
    ("post", "/api/v1/importlistexclusion"),
    ("get", "/api/v1/importlistexclusion/{id}"),
    ("put", "/api/v1/importlistexclusion/{id}"),
    ("delete", "/api/v1/importlistexclusion/{id}"),
    ("get", "/api/v1/config/naming"),
    ("get", "/api/v1/config/naming/{id}"),
    ("put", "/api/v1/config/naming/{id}"),
    ("get", "/api/v1/config/naming/examples"),
    ("get", "/api/v1/trackfile"),
    ("get", "/api/v1/trackfile/{id}"),
    ("put", "/api/v1/trackfile/{id}"),
    ("delete", "/api/v1/trackfile/{id}"),
    ("put", "/api/v1/trackfile/editor"),
    ("delete", "/api/v1/trackfile/bulk"),
    ("get", "/api/v1/mediacover/artist/{artistId}/{filename}"),
    ("get", "/api/v1/mediacover/album/{albumId}/{filename}"),
    ("get", "/api/v1/command"),
    ("post", "/api/v1/command"),
    ("get", "/api/v1/command/{id}"),
    ("delete", "/api/v1/command/{id}"),
    ("get", "/api/v1/tag"),
    ("post", "/api/v1/tag"),
    ("get", "/api/v1/tag/detail"),
    ("get", "/api/v1/tag/detail/{id}"),
    ("get", "/api/v1/tag/{id}"),
    ("put", "/api/v1/tag/{id}"),
    ("delete", "/api/v1/tag/{id}"),
    ("get", "/api/v1/rootfolder"),
    ("post", "/api/v1/rootfolder"),
    ("get", "/api/v1/rootfolder/{id}"),
    ("put", "/api/v1/rootfolder/{id}"),
    ("delete", "/api/v1/rootfolder/{id}"),
    ("get", "/api/v1/qualitydefinition"),
    ("get", "/api/v1/qualitydefinition/{id}"),
    ("get", "/api/v1/qualityprofile"),
    ("get", "/api/v1/qualityprofile/{id}"),
    ("get", "/api/v1/metadataprofile"),
    ("get", "/api/v1/metadataprofile/{id}"),
    ("put", "/api/v1/qualitydefinition/{id}"),
    ("put", "/api/v1/qualitydefinition/update"),
    ("post", "/api/v1/qualityprofile"),
    ("put", "/api/v1/qualityprofile/{id}"),
    ("delete", "/api/v1/qualityprofile/{id}"),
    ("get", "/api/v1/qualityprofile/schema"),
    ("post", "/api/v1/metadataprofile"),
    ("put", "/api/v1/metadataprofile/{id}"),
    ("delete", "/api/v1/metadataprofile/{id}"),
    ("get", "/api/v1/metadataprofile/schema"),
    ("get", "/api/v1/customformat"),
    ("post", "/api/v1/customformat"),
    ("get", "/api/v1/customformat/{id}"),
    ("put", "/api/v1/customformat/{id}"),
    ("delete", "/api/v1/customformat/{id}"),
    ("get", "/api/v1/customformat/schema"),
    ("put", "/api/v1/customformat/bulk"),
    ("delete", "/api/v1/customformat/bulk"),
    ("get", "/api/v1/delayprofile"),
    ("post", "/api/v1/delayprofile"),
    ("get", "/api/v1/delayprofile/{id}"),
    ("put", "/api/v1/delayprofile/{id}"),
    ("delete", "/api/v1/delayprofile/{id}"),
    ("put", "/api/v1/delayprofile/reorder/{id}"),
    ("get", "/api/v1/releaseprofile"),
    ("post", "/api/v1/releaseprofile"),
    ("get", "/api/v1/releaseprofile/{id}"),
    ("put", "/api/v1/releaseprofile/{id}"),
    ("delete", "/api/v1/releaseprofile/{id}"),
    ("get", "/api/v1/indexer"),
    ("post", "/api/v1/indexer"),
    ("get", "/api/v1/indexer/{id}"),
    ("put", "/api/v1/indexer/{id}"),
    ("delete", "/api/v1/indexer/{id}"),
    ("put", "/api/v1/indexer/bulk"),
    ("delete", "/api/v1/indexer/bulk"),
    ("get", "/api/v1/indexer/schema"),
    ("post", "/api/v1/indexer/test"),
    ("post", "/api/v1/indexer/testall"),
    ("post", "/api/v1/indexer/action/{name}"),
    ("get", "/api/v1/indexerflag"),
    ("get", "/api/v1/config/indexer"),
    ("get", "/api/v1/config/indexer/{id}"),
    ("put", "/api/v1/config/indexer/{id}"),
    ("get", "/api/v1/downloadclient"),
    ("post", "/api/v1/downloadclient"),
    ("get", "/api/v1/downloadclient/{id}"),
    ("put", "/api/v1/downloadclient/{id}"),
    ("delete", "/api/v1/downloadclient/{id}"),
    ("put", "/api/v1/downloadclient/bulk"),
    ("delete", "/api/v1/downloadclient/bulk"),
    ("get", "/api/v1/downloadclient/schema"),
    ("post", "/api/v1/downloadclient/test"),
    ("post", "/api/v1/downloadclient/testall"),
    ("post", "/api/v1/downloadclient/action/{name}"),
    ("get", "/api/v1/config/downloadclient"),
    ("get", "/api/v1/config/downloadclient/{id}"),
    ("put", "/api/v1/config/downloadclient/{id}"),
    ("get", "/api/v1/remotepathmapping"),
    ("post", "/api/v1/remotepathmapping"),
    ("get", "/api/v1/remotepathmapping/{id}"),
    ("put", "/api/v1/remotepathmapping/{id}"),
    ("delete", "/api/v1/remotepathmapping/{id}"),
    ("get", "/api/v1/notification"),
    ("post", "/api/v1/notification"),
    ("get", "/api/v1/notification/{id}"),
    ("put", "/api/v1/notification/{id}"),
    ("delete", "/api/v1/notification/{id}"),
    ("get", "/api/v1/notification/schema"),
    ("post", "/api/v1/notification/test"),
    ("post", "/api/v1/notification/testall"),
    ("post", "/api/v1/notification/action/{name}"),
    ("get", "/api/v1/metadata"),
    ("post", "/api/v1/metadata"),
    ("get", "/api/v1/metadata/{id}"),
    ("put", "/api/v1/metadata/{id}"),
    ("delete", "/api/v1/metadata/{id}"),
    ("get", "/api/v1/metadata/schema"),
    ("post", "/api/v1/metadata/test"),
    ("post", "/api/v1/metadata/testall"),
    ("post", "/api/v1/metadata/action/{name}"),
];

/// The spec's operations that `ROUTES` leaves out but a route of the
/// API router answers, each with that route; checked by
/// `every_operation_served_is_listed`.
const UNLISTED_BUT_ROUTED: &[(&str, &str, &str)] = &[
    // One route answers `/api` for the three APIs; api_v5's ROUTES lists it.
    ("get", "/api", "/api"),
    // Upstream's update logs aren't kept here: `update` is taken as the
    // name of a log file.
    (
        "get",
        "/api/v1/log/file/update",
        "/api/v1/log/file/{filename}",
    ),
];

/// Lidarr's spec, prepared once per test binary (D208); it lists only
/// 200 where Lidarr's controllers answer 201 or 202.
pub(crate) static SPEC: LazyLock<Spec> = LazyLock::new(|| {
    Spec::new(
        denkeeper_api::OPENAPI_LIDARR_V1,
        Statuses::CreatedAndAcceptedAs200,
        |_| {},
    )
});

pub(crate) fn app(pool: PgPool) -> Router {
    app_with(pool, None)
}

pub(crate) fn app_with(pool: PgPool, musicbrainz: Option<Arc<MusicBrainzClient>>) -> Router {
    app_of(TestApp::new(pool.clone()), pool, musicbrainz)
}

/// [`app_with`] keeping covers in `folders`, the test's, which it also
/// gives the commands it runs itself: they write what the routes serve.
pub(crate) fn app_with_folders(
    pool: PgPool,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
    folders: &Folders,
) -> Router {
    app_of(
        TestApp::new(pool.clone()).with_folders(folders.clone()),
        pool,
        musicbrainz,
    )
}

/// `app`'s router with the music commands, on `app`'s folders.
fn app_of(app: TestApp, pool: PgPool, musicbrainz: Option<Arc<MusicBrainzClient>>) -> Router {
    let folders = app.folders();
    let mut registry = Registry::new();
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        musicbrainz.clone(),
        None,
        folders.clone(),
    );
    denkeeper_server::commands::register_import_list_sync(
        &mut registry,
        pool,
        None,
        musicbrainz.clone(),
        folders,
    );
    app.with_registry(registry)
        .with_stub_commands(&["MoveArtist"])
        .with_musicbrainz(musicbrainz)
        .router()
}

pub(crate) fn names(body: &Value) -> Vec<&str> {
    body.as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect()
}

#[test]
fn every_route_served_exists_in_the_spec() {
    let spec: &Spec = &SPEC;
    for (method, path) in ROUTES {
        assert!(
            spec.has_operation(method, path),
            "{method} {path} is not in Lidarr's v1 spec"
        );
    }
}

/// The other half of `every_route_served_exists_in_the_spec`: every
/// operation of Lidarr's spec that `ROUTES` leaves out reaches no route
/// of the API router, unless [`UNLISTED_BUT_ROUTED`] names the route it
/// reaches. One request per operation, with the API key and `1` for each
/// path parameter. `/ping`, the login pages and the UI's files are served
/// outside the API router, so they pass as unrouted here.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn every_operation_served_is_listed(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let app = api_router_alone(pool);
    let mut wrong = Vec::new();
    for (path, item) in spec.document()["paths"].as_object().unwrap() {
        let path = path.as_str();
        for method in item.as_object().unwrap().keys() {
            let method = method.as_str();
            let listed = ROUTES.iter().any(|&(listed_method, listed_path)| {
                listed_method == method && listed_path == path
            });
            if listed || !matches!(method, "get" | "put" | "post" | "delete" | "patch" | "head") {
                continue;
            }
            let uri = path
                .split('/')
                .map(|segment| {
                    if segment.starts_with('{') {
                        "1"
                    } else {
                        segment
                    }
                })
                .collect::<Vec<&str>>()
                .join("/");
            let request = Request::builder()
                .method(method.to_uppercase().as_str())
                .uri(&uri)
                .header("X-Api-Key", KEY)
                .body(Body::empty())
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            let status = response.status();
            let matched = response
                .headers()
                .get(MATCHED_ROUTE)
                .map(|route| route.to_str().unwrap().to_owned());
            let expected = UNLISTED_BUT_ROUTED
                .iter()
                .find(|&&(known_method, known_path, _)| {
                    known_method == method && known_path == path
                })
                .map(|&(_, _, route)| route);
            if let Some(route) = expected {
                if status == StatusCode::IM_A_TEAPOT || matched.as_deref() != Some(route) {
                    wrong.push(format!(
                        "{method} {path} no longer reaches {route} ({uri}: {status}, route {matched:?}): update UNLISTED_BUT_ROUTED"
                    ));
                }
            } else if status != StatusCode::IM_A_TEAPOT {
                wrong.push(format!(
                    "{method} {path} is served ({uri}: {status}, route {matched:?}) but not in ROUTES"
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "ROUTES and the API router disagree:\n{}",
        wrong.join("\n")
    );
}

pub(crate) fn messages(body: &Value) -> Vec<&str> {
    body.as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["errorMessage"].as_str().unwrap())
        .collect()
}

pub(crate) fn serve_artist(fake: &FakeMusicBrainz) {
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band", "sort-name": "Band, Made Up",
               "disambiguation": "UK", "type": "Group", "life-span": {"ended": false},
               "genres": [{"name": "rock", "count": 2}], "rating": {"value": 4.0, "votes-count": 3},
               "relations": [{"type": "official homepage", "url": {"resource": "https://band.invalid/"}}]}),
    );
    fake.serve(
        "/artist?limit=25&query=made up band",
        json!({"artists": [{"id": ARTIST, "name": "Made Up Band", "score": 100}]}),
    );
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 3, "release-groups": [
            {"id": "a1", "title": "First", "primary-type": "Album", "first-release-date": "2001"},
            {"id": "a2", "title": "A Single", "primary-type": "Single", "first-release-date": "2003"},
            {"id": "a3", "title": "Second", "primary-type": "Album", "first-release-date": "2005-06"}
        ]}),
    );
    for (group, release) in [("a1", "b1"), ("a3", "b3")] {
        fake.serve(
            &format!("/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group={group}"),
            json!({"release-count": 1, "releases": [{"id": release, "title": "Release",
                   "status": "Official", "country": "GB", "cover-art-archive": {"front": release == "b3"},
                   "media": [{"position": 1, "format": "CD", "tracks": [
                       {"id": format!("{release}-t1"), "number": "1", "title": "One", "position": 1,
                        "length": 1000, "recording": {"id": format!("{release}-r1")}},
                       {"id": format!("{release}-t2"), "number": "2", "title": "Two", "position": 2,
                        "length": 1000, "recording": {"id": format!("{release}-r2")}}
                   ]}]}]}),
        );
    }
}

/// A music Webhook hearing every Lidarr event, posting to a fake
/// receiver; its save test is the receiver's first request.
pub(crate) async fn music_hook(app: &Router) -> FakeReceiver {
    let receiver = FakeReceiver::start().await;
    let events = [
        "onGrab",
        "onReleaseImport",
        "onUpgrade",
        "onRename",
        "onArtistAdd",
        "onArtistDelete",
        "onAlbumDelete",
        "onDownloadFailure",
        "onImportFailure",
        "onTrackRetag",
    ];
    let mut body = json!({
        "name": "Hook",
        "implementation": "Webhook",
        "configContract": "WebhookSettings",
        "tags": [],
        "fields": [
            {"name": "url", "value": receiver.url("/hook")},
            {"name": "method", "value": 1}
        ]
    });
    for event in events {
        body[event] = json!(true);
    }
    let created = send(app, "POST", "/api/v1/notification", Some(body)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    receiver
}

/// The payloads the music hook got, past its save test, after the
/// outbox is delivered.
pub(crate) async fn delivered(pool: &PgPool, receiver: &FakeReceiver) -> Vec<Value> {
    denkeeper_server::notifications::delivery::deliver_due(pool)
        .await
        .unwrap();
    receiver
        .received()
        .into_iter()
        .skip(1)
        .map(|received| received.body)
        .collect()
}

/// A FLAC file of one second with Vorbis comments: `artist` as the
/// album artist too, disc 1, recorded in 2001.
pub(crate) fn tagged_flac(
    path: &std::path::Path,
    artist: &str,
    album: &str,
    title: &str,
    track: u32,
) {
    fixtures::tagged_flac(
        path,
        Duration::from_secs(1),
        &FlacTags {
            title: Some(title),
            artist: Some(artist),
            album_artist: Some(artist),
            album: Some(album),
            track: Some(track),
            disc: Some(1),
            date: Some("2001"),
            release_id: None,
        },
    );
}

/// An artist's library added for the rescan tests: the fake MusicBrainz
/// artist under a new root folder, refreshed. The root's folder, the
/// artist's id and its folder.
pub(crate) async fn rescan_library(
    pool: &PgPool,
    server_folders: &TestFolders,
) -> (tempfile::TempDir, i64, std::path::PathBuf) {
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
    let app = app_with_folders(pool.clone(), Some(client), server_folders);
    let music = tempfile::tempdir().unwrap();
    let root = music.path().to_str().unwrap().to_owned();
    let metadata = send(&app, "GET", "/api/v1/metadataprofile", None)
        .await
        .body[0]["id"]
        .clone();
    let quality = send(&app, "GET", "/api/v1/qualityprofile", None).await.body[0]["id"].clone();
    let created = send(
        &app,
        "POST",
        "/api/v1/rootfolder",
        Some(
            json!({"name": "Music", "path": root, "defaultMetadataProfileId": metadata,
                    "defaultQualityProfileId": quality}),
        ),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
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
    (music, artist, artist_path)
}

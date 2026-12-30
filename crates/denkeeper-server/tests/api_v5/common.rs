//! Helpers several of this binary's modules share: the app builders, the
//! request helper, the library fixtures and the indexer and client feeds.

use std::sync::Arc;

use axum::Router;
use axum::body::{self, Body};
use axum::http::{Request, StatusCode, header};
use denkeeper_db::library::{
    self, Coverage, ExternalProvider, MetadataProvider, NewEpisodeFile, NewSeries, SeriesType,
};
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_fakes::webhook::FakeReceiver;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_server::folders::Folders;
use denkeeper_server::lifecycle::Lifecycle;
use denkeeper_test_support::app::{KEY, TestApp};
use denkeeper_test_support::fixtures::{SHOW, tmdb_client};
use denkeeper_test_support::http::{Caller, Reply};
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

use crate::LIMITED;

pub(crate) fn app(pool: PgPool) -> Router {
    app_with_tmdb(pool, None)
}

pub(crate) fn app_with_tmdb(pool: PgPool, tmdb: Option<Arc<TmdbClient>>) -> Router {
    app_with(pool, tmdb, Lifecycle::default())
}

/// The commands the tests queue here, with handlers that do nothing.
const STUB_COMMANDS: &[&str] = &[
    "RssSync",
    "RefreshSeries",
    // A new Episode Numbering's scan (D243).
    "RescanSeries",
    "ImportListSync",
    "MoveSeries",
    "ManualImport",
    "EpisodeSearch",
];

pub(crate) fn app_with(
    pool: PgPool,
    tmdb: Option<Arc<TmdbClient>>,
    lifecycle: Lifecycle,
) -> Router {
    test_app(pool, tmdb, lifecycle).router()
}

/// The app [`app_with`] serves, for a test that adds to it (its folders).
fn test_app(pool: PgPool, tmdb: Option<Arc<TmdbClient>>, lifecycle: Lifecycle) -> TestApp {
    TestApp::new(pool)
        .with_limited_key(LIMITED)
        .with_stub_commands(STUB_COMMANDS)
        .with_tmdb(tmdb)
        .with_lifecycle(lifecycle)
}

/// The app with TMDB and `folders`, where a test's commands also keep
/// covers.
pub(crate) fn app_with_folders(
    pool: PgPool,
    tmdb: Option<Arc<TmdbClient>>,
    folders: &Folders,
) -> Router {
    test_app(pool, tmdb, Lifecycle::default())
        .with_folders(folders.clone())
        .router()
}

/// Requests here come as Prowlarr's do, with its `User-Agent`: commands
/// record it (`clientUserAgent`), and the tests check that.
const PROWLARR: Caller = Caller {
    api_key: KEY,
    user_agent: Some("Prowlarr/2.0 (tests)"),
};

pub(crate) async fn send(app: &Router, method: &str, uri: &str, body: Option<Value>) -> Reply {
    PROWLARR.send(app, method, uri, body).await
}

fn tmdb_episode(id: i64, season: i32, number: i32) -> Value {
    json!({"id": id, "season_number": season, "episode_number": number,
           "name": format!("Episode {id}"), "air_date": format!("2003-0{}-1{number}", season.max(1)),
           "runtime": 22, "episode_type": "standard"})
}

/// The show on the fake TMDB: a special, 3 + 2 episodes, a DVD order that
/// swaps the first two, and an absolute order.
pub(crate) fn serve_show(fake: &FakeTmdb) {
    fake.serve(
        &format!("/tv/{SHOW}"),
        json!({
            "id": SHOW, "name": "Possible Agents", "original_name": "Possible Agents",
            "status": "Ended", "first_air_date": "2002-06-07", "last_air_date": "2007-09-07",
            "episode_run_time": [22], "genres": [{"id": 16, "name": "Animation"}],
            "networks": [{"id": 1, "name": "Imaginary Channel"}], "origin_country": ["US"],
            "original_language": "en", "poster_path": "/poster.jpg", "vote_average": 7.5, "vote_count": 100,
            "seasons": [{"season_number": 0}, {"season_number": 1}, {"season_number": 2}],
            "external_ids": {"tvdb_id": 70001, "imdb_id": "tt0000001"},
            "episode_groups": {"results": [
                {"id": "grp-dvd", "name": "DVD Order", "type": 3, "episode_count": 5, "group_count": 2},
                {"id": "grp-abs", "name": "Absolute", "type": 2, "episode_count": 5, "group_count": 1}]}
        }),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/0"),
        json!({"season_number": 0, "episodes": [tmdb_episode(1000, 0, 1)]}),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [
            tmdb_episode(1101, 1, 1), tmdb_episode(1102, 1, 2), tmdb_episode(1103, 1, 3)]}),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/2"),
        json!({"season_number": 2, "episodes": [tmdb_episode(1201, 2, 1), tmdb_episode(1202, 2, 2)]}),
    );
    fake.serve(
        "/tv/episode_group/grp-dvd",
        json!({"id": "grp-dvd", "name": "DVD Order", "type": 3, "groups": [
            {"id": "v1", "name": "Volume 1", "order": 1, "episodes": [
                {"id": 1102, "order": 0}, {"id": 1101, "order": 1}, {"id": 1103, "order": 2}]},
            {"id": "v2", "name": "Volume 2", "order": 2, "episodes": [
                {"id": 1201, "order": 0}, {"id": 1202, "order": 1}]}]}),
    );
    fake.serve(
        "/tv/episode_group/grp-abs",
        json!({"id": "grp-abs", "name": "Absolute", "type": 2, "groups": [
            {"id": "a1", "name": "Episodes", "order": 1, "episodes": [
                {"id": 1101, "order": 0}, {"id": 1102, "order": 1}, {"id": 1103, "order": 2},
                {"id": 1201, "order": 3}, {"id": 1202, "order": 4}]}]}),
    );
}

pub(crate) struct Library {
    pub(crate) fake: FakeTmdb,
    pub(crate) series: i32,
    /// The episode TMDB calls 1101 (S01E01 in the aired order).
    pub(crate) first: i32,
    pub(crate) file: i32,
}

/// Adds the show, refreshes it from the fake TMDB, and gives S01E01 a file.
pub(crate) async fn library_with_show(pool: &PgPool) -> Library {
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(
        &mut connection,
        &NewSeries {
            title: "Possible Agents".to_owned(),
            sort_title: "possible agents".to_owned(),
            clean_title: "possibleagents".to_owned(),
            title_slug: "possible-agents".to_owned(),
            path: "/tv/Possible Agents".to_owned(),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: SeriesType::Standard,
            quality_profile_id: 1,
            monitored: true,
            season_folder: true,
        },
    )
    .await
    .unwrap();
    library::set_series_external_id(
        &mut connection,
        series,
        ExternalProvider::Tmdb,
        &SHOW.to_string(),
    )
    .await
    .unwrap();
    denkeeper_metadata::refresh_series(pool, &tmdb_client(&fake), series)
        .await
        .unwrap();
    // A refresh leaves new specials unmonitored, as upstream (D182); the
    // tests here read the show with its special monitored.
    library::set_season_monitored(&mut connection, series, 0, true)
        .await
        .unwrap();
    let first = library::episodes_by_external_id(&mut connection, series, "tmdb")
        .await
        .unwrap()["1101"];
    let file = library::insert_episode_file(
        &mut connection,
        &NewEpisodeFile {
            series_id: series,
            relative_path: "Season 1/s01e01.mkv".to_owned(),
            size: 1000,
            scene_name: None,
            release_group: Some("GRP".to_owned()),
            quality: json!({}),
        },
        &[Coverage {
            episode_id: first,
            part: 0,
        }],
    )
    .await
    .unwrap();
    Library {
        fake,
        series,
        first,
        file,
    }
}

/// `body` is a non-empty `ValidationFailure` array; returns the first failure.
pub(crate) fn first_validation_failure<'a>(spec: &Spec, body: &'a Value) -> &'a Value {
    let schema = json!({"type": "array", "minItems": 1,
                        "items": {"$ref": "#/components/schemas/ValidationFailure"}});
    // The components' patches (`Command`, exclusions) aren't reachable
    // from `ValidationFailure`.
    let validator = spec.validator(
        "a ValidationFailure array, not empty",
        schema.as_object().unwrap(),
    );
    assert!(
        validator.is_valid(body),
        "not a ValidationFailure array: {body}"
    );
    &body[0]
}

/// A root folder on a temporary disk, through the API.
pub(crate) async fn root_folder(app: &Router) -> (tempfile::TempDir, String) {
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    let added = send(
        app,
        "POST",
        "/api/v5/rootfolder",
        Some(json!({"path": root})),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    (disk, root)
}

/// `(seasonNumber, monitored)` of every listed episode, in order.
pub(crate) async fn episode_flags(app: &Router, series: i32) -> Vec<(i64, i64, bool)> {
    let episodes = send(
        app,
        "GET",
        &format!("/api/v5/episode?seriesId={series}"),
        None,
    )
    .await;
    episodes
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|episode| {
            (
                episode["seasonNumber"].as_i64().unwrap(),
                episode["episodeNumber"].as_i64().unwrap(),
                episode["monitored"].as_bool().unwrap(),
            )
        })
        .collect()
}

/// A Transmission client resource for the fake, as the UI sends it.
pub(crate) fn transmission_client(port: u16, password: &str) -> Value {
    json!({
        "name": "Transmission",
        "implementation": "Transmission",
        "configContract": "TransmissionSettings",
        "enable": true,
        "priority": 1,
        "removeCompletedDownloads": true,
        "removeFailedDownloads": true,
        "tags": [],
        "fields": [
            {"name": "host", "value": "127.0.0.1"},
            {"name": "port", "value": port},
            {"name": "urlBase", "value": "/transmission/"},
            {"name": "username", "value": "admin"},
            {"name": "password", "value": password},
            {"name": "tvCategory", "value": "tv-sonarr"}
        ]
    })
}

pub(crate) fn field<'a>(resource: &'a Value, name: &str) -> &'a Value {
    &resource["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == name)
        .unwrap()["value"]
}

pub(crate) fn torrent(hash: &str, name: &str, label: &str, left: i64) -> Value {
    json!({
        "hashString": hash,
        "name": name,
        "downloadDir": "/downloads",
        "totalSize": 1000,
        "leftUntilDone": left,
        "isFinished": left == 0,
        "status": if left == 0 { 6 } else { 4 },
        "labels": [label],
        "eta": if left == 0 { -1 } else { 600 },
    })
}

/// A Torznab indexer resource for the fake, as the UI sends it.
pub(crate) fn torznab_indexer(base_url: &str) -> Value {
    json!({
        "name": "Jackett tracker",
        "implementation": "Torznab",
        "configContract": "TorznabSettings",
        "enableRss": true,
        "enableAutomaticSearch": true,
        "enableInteractiveSearch": true,
        "priority": 25,
        "tags": [],
        "fields": [
            {"name": "baseUrl", "value": base_url},
            {"name": "apiPath", "value": "/api"},
            {"name": "apiKey", "value": "jackett-key"},
            {"name": "categories", "value": [5000, 5040]}
        ]
    })
}

/// A 1 GiB release: within every default size for a 22-minute episode.
pub(crate) fn torznab_item(guid: &str, title: &str, seeders: i32) -> String {
    torznab_sized(guid, title, seeders, 1 << 30)
}

pub(crate) fn torznab_sized(guid: &str, title: &str, seeders: i32, size: i64) -> String {
    format!(
        r#"<item><title>{title}</title><guid>{guid}</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/{guid}.torrent" length="{size}" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="{seeders}"/><torznab:attr name="peers" value="{}"/></item>"#,
        seeders + 2
    )
}

pub(crate) fn torznab_feed(items: &[String]) -> String {
    format!(
        r#"<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel>{}</channel></rss>"#,
        items.join("")
    )
}

/// The id of the episode numbered `(season, episode)` in the display ordering.
pub(crate) async fn episode_id(app: &Router, series: i32, season: i64, number: i64) -> i64 {
    let reply = send(
        app,
        "GET",
        &format!("/api/v5/episode?seriesId={series}"),
        None,
    )
    .await;
    reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["seasonNumber"] == season && e["episodeNumber"] == number)
        .unwrap()["id"]
        .as_i64()
        .unwrap()
}

/// A magnet release (no torrent file to fetch); `n` makes the hash.
pub(crate) fn magnet_item(guid: &str, title: &str, n: u8) -> String {
    let hash = format!("{:040x}", u128::from(n));
    format!(
        r#"<item><title>{title}</title><guid>{guid}</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="magnet:?xt=urn:btih:{hash}&amp;dn=x" length="{}" type="application/x-bittorrent;x-scheme-handler/magnet"/>
<torznab:attr name="magneturl" value="magnet:?xt=urn:btih:{hash}&amp;dn=x"/><torznab:attr name="seeders" value="9"/></item>"#,
        1u64 << 30
    )
}

/// The show monitored throughout, a Transmission and a Jackett indexer.
pub(crate) async fn automatic_setup(
    pool: &PgPool,
) -> (Library, Router, FakeTransmission, FakeIndexer) {
    let show = library_with_show(pool).await;
    sqlx::query("UPDATE episodes SET monitored = true WHERE series_id = $1")
        .bind(show.series)
        .execute(pool)
        .await
        .unwrap();
    let app = app(pool.clone());
    let transmission = FakeTransmission::start().await;
    let fake = FakeIndexer::start().await;
    let client = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(transmission_client(transmission.port, "")),
    )
    .await;
    assert_eq!(client.status, StatusCode::CREATED, "{}", client.body);
    let indexer = send(
        &app,
        "POST",
        "/api/v5/indexer?skipTesting=true",
        Some(torznab_indexer(&fake.base_url())),
    )
    .await;
    assert_eq!(indexer.status, StatusCode::CREATED, "{}", indexer.body);
    (show, app, transmission, fake)
}

/// A custom format matching release groups by `pattern`.
pub(crate) fn group_format(name: &str, pattern: &str) -> Value {
    json!({
        "name": name,
        "includeCustomFormatWhenRenaming": false,
        "specifications": [{
            "name": "Group",
            "implementation": "ReleaseGroupSpecification",
            "negate": false,
            "required": false,
            "fields": [{"name": "value", "value": pattern}]
        }]
    })
}

/// A library folder and a download folder for import tests, the series
/// pointed at the first.
pub(crate) struct ImportFolders {
    pub(crate) _root: tempfile::TempDir,
    pub(crate) series: std::path::PathBuf,
    pub(crate) downloads: std::path::PathBuf,
}

pub(crate) async fn import_folders(pool: &PgPool, series: i32) -> ImportFolders {
    let root = tempfile::tempdir().unwrap();
    let series_path = root.path().join("tv/Possible Agents");
    let downloads = root.path().join("downloads");
    std::fs::create_dir_all(root.path().join("tv")).unwrap();
    std::fs::create_dir_all(&downloads).unwrap();
    sqlx::query("UPDATE series SET path = $2, season_folder = true WHERE id = $1")
        .bind(series)
        .bind(series_path.to_string_lossy().into_owned())
        .execute(pool)
        .await
        .unwrap();
    // The fake library's E01 file isn't on disk; start from no files.
    sqlx::query("DELETE FROM episode_files WHERE series_id = $1")
        .bind(series)
        .execute(pool)
        .await
        .unwrap();
    ImportFolders {
        _root: root,
        series: series_path,
        downloads,
    }
}

/// A finished torrent in `folder` (seeding).
pub(crate) fn finished_torrent(hash: &str, name: &str, folder: &std::path::Path) -> Value {
    let mut torrent = torrent(hash, name, "tv-sonarr", 0);
    torrent["downloadDir"] = json!(folder.to_string_lossy());
    torrent
}

pub(crate) fn write_file(path: &std::path::Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![7u8; bytes]).unwrap();
}

pub(crate) async fn episode_has_file(app: &Router, series: i32, season: i64, number: i64) -> bool {
    let reply = send(
        app,
        "GET",
        &format!("/api/v5/episode?seriesId={series}"),
        None,
    )
    .await;
    reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|episode| episode["seasonNumber"] == season && episode["episodeNumber"] == number)
        .map(|episode| episode["hasFile"] == true)
        .unwrap()
}

/// A Webhook connection on every event; the receiver keeps it alive for
/// the save's test message.
pub(crate) async fn hear_everything(app: &Router) -> FakeReceiver {
    let receiver = FakeReceiver::start().await;
    let mut webhook = json!({
        "name": "Everything",
        "implementation": "Webhook",
        "configContract": "WebhookSettings",
        "includeHealthWarnings": true,
        "tags": [],
        "fields": [
            {"name": "url", "value": receiver.url("/hook")},
            {"name": "method", "value": 1}
        ]
    });
    for event in [
        "onGrab",
        "onDownload",
        "onUpgrade",
        "onImportComplete",
        "onRename",
        "onSeriesAdd",
        "onSeriesDelete",
        "onEpisodeFileDelete",
        "onEpisodeFileDeleteForUpgrade",
        "onHealthIssue",
        "onHealthRestored",
        "onApplicationUpdate",
        "onManualInteractionRequired",
    ] {
        webhook[event] = json!(true);
    }
    let created = send(app, "POST", "/api/v5/connection", Some(webhook)).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    receiver
}

/// The queued notices, oldest first: (event, notice).
pub(crate) async fn queued_notices(pool: &PgPool) -> Vec<(String, Value)> {
    sqlx::query_as("SELECT event, notice FROM notification_events ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// A UI page with external sign-in (no session needed) and a same-origin
/// header: the activity pages over the downloads these tests make.
pub(crate) async fn ui_page(
    app: &Router,
    method: &str,
    uri: &str,
    form: Option<&str>,
) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "sonarr.test")
        .header(header::ORIGIN, "http://sonarr.test");
    let body = match form {
        Some(form) => {
            request = request.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            Body::from(form.to_owned())
        }
        None => Body::empty(),
    };
    // Through the Unix socket, as nginx sends it: the tests sign in with
    // the External method, which only a trusted proxy's requests get.
    let mut request = request.body(body).unwrap();
    request.extensions_mut().insert(axum::extract::ConnectInfo(
        denkeeper_server::client_info::Peer::Unix,
    ));
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), 1 << 22).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

pub(crate) fn delay_profile(tags: &[i32], torrent_delay: i32) -> Value {
    json!({
        "enableUsenet": true,
        "enableTorrent": true,
        "preferredProtocol": "torrent",
        "usenetDelay": 0,
        "torrentDelay": torrent_delay,
        "bypassIfHighestQuality": false,
        "bypassIfAboveCustomFormatScore": false,
        "minimumCustomFormatScore": 0,
        "tags": tags
    })
}

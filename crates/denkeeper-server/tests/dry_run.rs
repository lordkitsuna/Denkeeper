//! Dry run mode (D178) against a real PostgreSQL 19: what would change a
//! disk is kept on System > Dry Run instead of done. Its own test binary:
//! the mode is on for the whole process, as it is for a server.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test dry_run

#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{self, Body};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use denkeeper_db::Secret;
use denkeeper_db::library::{
    self, Coverage, ExternalProvider, MetadataProvider, NewEpisodeFile, NewSeries, SeriesType,
};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_profiles::Library;
use denkeeper_server::client_info::Peer;
use denkeeper_server::dry_run::Enforcement;
use denkeeper_test_support::app::{KEY, TestApp};
use serde_json::{Value, json};
use tower::ServiceExt;

/// A fictional show; nothing here is real TMDB data.
const SHOW: i64 = 900_002;

fn dry_run() {
    denkeeper_server::dry_run::start(Enforcement::Unavailable("tests".to_owned()));
}

fn app(pool: &PgPool) -> Router {
    TestApp::new(pool.clone()).router()
}

struct Reply {
    status: StatusCode,
    body: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

async fn send(app: &Router, method: &str, uri: &str, body: Option<Value>) -> Reply {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("X-Api-Key", KEY)
        .header(header::HOST, "denkeeper.test");
    let body = match body {
        Some(json) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        }
        None => Body::empty(),
    };
    // Through the Unix socket, as nginx sends it: the page test signs in
    // with the External method, which only a trusted proxy's requests get.
    let mut request = request.body(body).unwrap();
    request.extensions_mut().insert(ConnectInfo(Peer::Unix));
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    Reply {
        status,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

/// `(action, subject, source, target)` of every planned action, oldest
/// first.
async fn planned(pool: &PgPool) -> Vec<(String, String, String, String)> {
    sqlx::query_as("SELECT action, subject, source, target FROM planned_actions ORDER BY id")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// The show, refreshed from the fake TMDB into `folder`, with
/// `Season 1/s01e01.mkv` on disk and recorded. Its id and the file's.
async fn show_in(pool: &PgPool, folder: &Path) -> (i32, i32) {
    let fake = FakeTmdb::start().await;
    fake.serve(
        &format!("/tv/{SHOW}"),
        json!({
            "id": SHOW, "name": "Possible Agents", "original_name": "Possible Agents",
            "status": "Ended", "first_air_date": "2002-06-07", "last_air_date": "2002-07-07",
            "episode_run_time": [22], "genres": [], "networks": [], "origin_country": ["US"],
            "original_language": "en", "vote_average": 7.5, "vote_count": 100,
            "seasons": [{"season_number": 1}],
            "external_ids": {"tvdb_id": 70002},
            "episode_groups": {"results": []}
        }),
    );
    let episode = |id: i64, number: i32| {
        json!({"id": id, "season_number": 1, "episode_number": number,
               "name": format!("Episode {id}"), "air_date": format!("2002-06-1{number}"),
               "runtime": 22, "episode_type": "standard"})
    };
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [episode(1101, 1), episode(1102, 2)]}),
    );
    let tmdb = Arc::new(
        TmdbClient::with_base_url(
            Secret::new("test-key".to_owned()),
            fake.base_url.clone(),
            Duration::ZERO,
        )
        .unwrap(),
    );
    let series_folder = folder.join("Possible Agents");
    std::fs::create_dir_all(series_folder.join("Season 1")).unwrap();
    std::fs::write(series_folder.join("Season 1/s01e01.mkv"), b"video").unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(
        &mut connection,
        &NewSeries {
            title: "Possible Agents".to_owned(),
            sort_title: "possible agents".to_owned(),
            clean_title: "possibleagents".to_owned(),
            title_slug: "possible-agents".to_owned(),
            path: series_folder.to_string_lossy().into_owned(),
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
    denkeeper_metadata::refresh_series(pool, &tmdb, series)
        .await
        .unwrap();
    sqlx::query("UPDATE episodes SET monitored = true WHERE series_id = $1")
        .bind(series)
        .execute(pool)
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
            size: 5,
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
    (series, file)
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_grab_is_planned_and_never_sent(pool: PgPool) {
    dry_run();
    let disk = tempfile::tempdir().unwrap();
    show_in(&pool, disk.path()).await;
    let app = app(&pool);
    let transmission = FakeTransmission::start().await;
    let client = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(json!({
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
                {"name": "port", "value": transmission.port},
                {"name": "urlBase", "value": "/transmission/"},
                {"name": "tvCategory", "value": "tv-sonarr"}
            ]
        })),
    )
    .await;
    assert_eq!(client.status, StatusCode::CREATED, "{}", client.body);

    let title = "Possible.Agents.S01E02.1080p.WEB-DL-GRP";
    let pushed = send(
        &app,
        "POST",
        "/api/v5/release/push",
        Some(json!({
            "title": title,
            "magnetUrl": format!("magnet:?xt=urn:btih:{:040x}&dn=x", 7),
            "protocol": "torrent",
            "publishDate": "2026-12-15T09:00:00Z",
            "seeders": 20,
            "leechers": 3,
            "indexer": "Jackett tracker",
        })),
    )
    .await;
    assert_eq!(pushed.status, StatusCode::OK, "{}", pushed.body);
    assert_eq!(
        pushed.json()["decision"]["approved"],
        true,
        "{}",
        pushed.body
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "nothing reaches the client"
    );
    assert_eq!(
        planned(&pool).await,
        [(
            "Grab".to_owned(),
            title.to_owned(),
            "Jackett tracker".to_owned(),
            "Transmission".to_owned()
        )]
    );
    let grabs: i64 = sqlx::query_scalar("SELECT count(*) FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(grabs, 0, "no download is tracked");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn renames_and_deletions_are_planned_and_the_files_stay(pool: PgPool) {
    dry_run();
    let disk = tempfile::tempdir().unwrap();
    let (series, file) = show_in(&pool, disk.path()).await;
    let folder = disk.path().join("Possible Agents");
    let original = folder.join("Season 1/s01e01.mkv");
    let app = app(&pool);
    let mut naming = send(&app, "GET", "/api/v5/settings/naming", None)
        .await
        .json();
    naming["renameEpisodes"] = json!(true);
    let saved = send(&app, "PUT", "/api/v5/settings/naming/1", Some(naming)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let renamed = denkeeper_server::import::rename::rename_series_files(&pool, series, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(renamed.renamed, 0, "nothing was renamed");
    assert!(original.is_file(), "the file stays");
    let rows = planned(&pool).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let (action, subject, source, target) = &rows[0];
    assert_eq!(
        (action.as_str(), subject.as_str(), source.as_str()),
        ("Rename", "Possible Agents", original.to_str().unwrap())
    );
    assert!(target.contains("S01E01"), "where it would go: {target}");
    // Found again, it counts instead of repeating.
    denkeeper_server::import::rename::rename_series_files(&pool, series, None)
        .await
        .unwrap();
    let times: i32 = sqlx::query_scalar("SELECT times FROM planned_actions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(times, 2);

    let deleted = send(&app, "DELETE", &format!("/api/v5/episodefile/{file}"), None).await;
    assert!(deleted.status.is_success(), "{}", deleted.body);
    assert!(original.is_file(), "the file stays");
    let files = library::series_files(&pool, series).await.unwrap();
    assert_eq!(files.len(), 1, "and so does its record");

    // A deleted series' folder (no series uses it any more).
    let old = disk.path().join("Old Show");
    std::fs::create_dir(&old).unwrap();
    denkeeper_server::import::series_folder::delete_series_folder(
        &pool,
        Library::Series,
        old.to_string_lossy().into_owned(),
    )
    .await;
    assert!(old.is_dir(), "the folder stays");
    let actions: Vec<String> = planned(&pool)
        .await
        .into_iter()
        .map(|(action, ..)| action)
        .collect();
    assert_eq!(actions, ["Rename", "Delete file", "Delete folder"]);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_lowest_layers_refuse_writes(pool: PgPool) {
    dry_run();
    let disk = tempfile::tempdir().unwrap();
    let source = disk.path().join("download.mkv");
    std::fs::write(&source, b"video").unwrap();
    let placed = denkeeper_server::import::transfer::place(
        &source,
        &disk.path().join("library.mkv"),
        denkeeper_server::import::transfer::Mode::Move,
    );
    assert_eq!(
        placed.unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(source.is_file(), "not moved");
    assert!(
        denkeeper_server::import::recycle_bin::recycle_file("", &source, "").is_err(),
        "not deleted"
    );
    assert!(
        source.is_file(),
        "the refused recycle leaves the file in place"
    );
    // Writable by its permissions, without a probe file.
    assert!(
        denkeeper_server::disk::folder_writable(disk.path().to_str().unwrap()),
        "a folder writable by its permissions counts as writable in dry run mode"
    );
    assert_eq!(std::fs::read_dir(disk.path()).unwrap().count(), 1);
    assert!(planned(&pool).await.is_empty(), "nothing above planned it");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn every_page_says_so_and_the_page_lists_the_plans(pool: PgPool) {
    use denkeeper_db::planned_action::{NewPlannedAction, record_planned_action};

    dry_run();
    denkeeper_db::host_settings::set_dry_run(&pool, true)
        .await
        .unwrap();
    denkeeper_db::auth::set_auth_settings(
        &pool,
        &denkeeper_db::auth::AuthSettings {
            method: "external".to_owned(),
            required: "enabled".to_owned(),
        },
    )
    .await
    .unwrap();
    record_planned_action(
        &pool,
        &NewPlannedAction {
            library: Some(Library::Movies),
            action: "Import",
            subject: "A Made Up Film",
            source: "/downloads/film.mkv",
            target: "/movies/A Made Up Film (2001)/film.mkv",
        },
    )
    .await
    .unwrap();
    let app = app(&pool);
    let series = send(&app, "GET", "/series", None).await;
    assert!(
        series.body.contains("<strong>Dry run mode:</strong>")
            && series
                .body
                .contains("The kernel isn&#39;t refusing writes (tests)"),
        "{}",
        series.body
    );
    // D182: the page's restore of a listed backup is refused too, as
    // the API's.
    let mut request = Request::builder()
        .method("POST")
        .uri("/system/backup/1/restore")
        .header(header::HOST, "denkeeper.test")
        .header(header::ORIGIN, "http://denkeeper.test")
        .body(Body::empty())
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(Peer::Unix));
    let restore = app.clone().oneshot(request).await.unwrap();
    assert_eq!(restore.status(), StatusCode::BAD_REQUEST);
    let restore = body::to_bytes(restore.into_body(), 1 << 20).await.unwrap();
    let restore = String::from_utf8(restore.to_vec()).unwrap();
    assert!(
        restore.contains("Dry run: not done; see System &#62; Dry Run"),
        "{restore}"
    );
    let page = send(&app, "GET", "/system/dryrun", None).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains("Dry run mode is on")
            && page.body.contains("A Made Up Film")
            && page.body.contains("/movies/A Made Up Film (2001)/film.mkv")
            && !page.body.contains("next restart"),
        "{}",
        page.body
    );
}

/// D181: a restore staged before dry run mode was turned on waits.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_staged_restore_waits_for_dry_run_to_end(pool: PgPool) {
    use denkeeper_server::backup_restore::restore_waits;
    denkeeper_db::host_settings::api_key(&pool).await.unwrap();
    assert!(
        !restore_waits(&pool).await,
        "a staged restore runs while dry run mode is off"
    );
    denkeeper_db::host_settings::set_dry_run(&pool, true)
        .await
        .unwrap();
    assert!(
        restore_waits(&pool).await,
        "a staged restore waits while dry run mode is on"
    );
    sqlx::query("ALTER TABLE host_settings DROP COLUMN dry_run")
        .execute(&pool)
        .await
        .unwrap();
    assert!(!restore_waits(&pool).await, "an older schema: off");
}

/// D192: removing a series version plans its files' deletes and keeps
/// the version with its records; removed alone, its files would read as
/// the main version's at the next scan.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_versions_removal_is_planned_and_it_stays(pool: PgPool) {
    dry_run();
    // Makes the settings row the sign-in settings are stored in.
    denkeeper_db::host_settings::set_dry_run(&pool, true)
        .await
        .unwrap();
    denkeeper_db::auth::set_auth_settings(
        &pool,
        &denkeeper_db::auth::AuthSettings {
            method: "external".to_owned(),
            required: "enabled".to_owned(),
        },
    )
    .await
    .unwrap();
    let disk = tempfile::tempdir().unwrap();
    let (series, _) = show_in(&pool, disk.path()).await;
    let versioned = disk
        .path()
        .join("Possible Agents/Season 1/s01e01 - 2160p.mkv");
    std::fs::write(&versioned, b"video").unwrap();
    let version = library::add_series_version(&pool, series, "2160p", 1, true)
        .await
        .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    let first = library::episodes_by_external_id(&mut connection, series, "tmdb")
        .await
        .unwrap()["1101"];
    library::replace_episode_version_files(
        &mut connection,
        version,
        &[],
        &library::ImportedFile {
            series_id: series,
            relative_path: "Season 1/s01e01 - 2160p.mkv".to_owned(),
            size: 5,
            scene_name: None,
            release_group: None,
            original_file_path: None,
            release_type: "singleEpisode".to_owned(),
            indexer_flags: 0,
            indexer: None,
            quality: json!({}),
            languages: json!([]),
            coverage: vec![Coverage {
                episode_id: first,
                part: 0,
            }],
            media_info: None,
        },
    )
    .await
    .unwrap();
    drop(connection);
    let mut request = Request::builder()
        .method("POST")
        .uri(format!("/series/possible-agents/versions/{version}/delete"))
        .header(header::HOST, "denkeeper.test")
        .header(header::ORIGIN, "http://denkeeper.test")
        .body(Body::empty())
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(Peer::Unix));
    let removed = app(&pool).oneshot(request).await.unwrap();
    assert_eq!(removed.status(), StatusCode::CONFLICT);
    assert!(versioned.is_file(), "the file stays");
    assert_eq!(
        library::series_versions(&pool, Some(&[series]))
            .await
            .unwrap()
            .len(),
        1,
        "and the version"
    );
    assert_eq!(
        library::episode_version_files(&pool, series, Some(version))
            .await
            .unwrap()
            .len(),
        1,
        "with its file's record"
    );
    let actions: Vec<String> = planned(&pool)
        .await
        .into_iter()
        .map(|(action, ..)| action)
        .collect();
    assert_eq!(actions, ["Delete file"]);
}

/// A download waiting for removal whose later removal is due is planned,
/// not removed: the client keeps it and it still waits.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_later_removal_of_a_waiting_download_is_planned(pool: PgPool) {
    dry_run();
    let disk = tempfile::tempdir().unwrap();
    show_in(&pool, disk.path()).await;
    let app = app(&pool);
    let folders = denkeeper_test_support::app::TestFolders::new();
    let transmission = FakeTransmission::start().await;
    let client = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(json!({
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
                {"name": "port", "value": transmission.port},
                {"name": "urlBase", "value": "/transmission/"},
                {"name": "tvCategory", "value": "tv-sonarr"}
            ]
        })),
    )
    .await;
    assert_eq!(client.status, StatusCode::CREATED, "{}", client.body);
    let title = "Possible.Agents.S01E01.720p.HDTV.x264-GRP";
    let torrent = |left: i64| {
        json!({
            "hashString": format!("{:040x}", 9),
            "name": title,
            "downloadDir": "/downloads",
            "totalSize": 1000,
            "leftUntilDone": left,
            "isFinished": left == 0,
            "status": if left == 0 { 6 } else { 4 },
            "labels": ["tv-sonarr"],
            "eta": if left == 0 { -1 } else { 600 },
        })
    };
    transmission.with(|state| state.torrents = vec![torrent(500)]);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &folders)
        .await
        .unwrap();
    // As an import that found no upgrade leaves it, its removal chosen for
    // a day that has passed.
    sqlx::query(
        "UPDATE tracked_downloads SET state = 'awaitingRemoval', remove_when = 'date',
                remove_after = now() - interval '1 day'",
    )
    .execute(&pool)
    .await
    .unwrap();
    transmission.with(|state| state.torrents = vec![torrent(0)]);
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &folders)
        .await
        .unwrap();
    assert!(
        transmission.calls("torrent-remove").is_empty(),
        "nothing reaches the client"
    );
    assert_eq!(
        planned(&pool).await,
        [(
            "Remove download".to_owned(),
            title.to_owned(),
            String::new(),
            String::new()
        )]
    );
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "awaitingRemoval", "it still waits");
}

/// F9: a manual import of a file already in the series folder is planned
/// as the others are: it fails as not done, and the row of the file it
/// would replace stays with that file.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_manual_import_in_place_is_planned_and_the_rows_stay(pool: PgPool) {
    dry_run();
    let disk = tempfile::tempdir().unwrap();
    let (series, file) = show_in(&pool, disk.path()).await;
    let folders = denkeeper_test_support::app::TestFolders::new();
    let mut connection = pool.acquire().await.unwrap();
    let first = library::episodes_by_external_id(&mut connection, series, "tmdb")
        .await
        .unwrap()["1101"];
    drop(connection);
    let mine = disk.path().join("Possible Agents/Season 1/mine.mkv");
    std::fs::write(&mine, b"video").unwrap();
    let imported = denkeeper_server::import::manual_import::run_manual_import(
        &pool,
        &folders,
        &denkeeper_test_support::fixtures::command(
            "ManualImport",
            json!({"files": [{
                "path": mine.to_str().unwrap(),
                "seriesId": series,
                "episodeIds": [first],
                "quality": {"quality": {"id": 6}, "revision": {"version": 1, "real": 0}},
            }]}),
        ),
    )
    .await;
    assert!(imported.is_err(), "the only file isn't imported");
    let files: Vec<(i32, String)> = library::series_files(&pool, series)
        .await
        .unwrap()
        .into_iter()
        .map(|stored| (stored.id, stored.relative_path))
        .collect();
    assert_eq!(
        files,
        [(file, "Season 1/s01e01.mkv".to_owned())],
        "the replaced file's row stays"
    );
    let mine = mine.to_string_lossy().into_owned();
    assert_eq!(
        planned(&pool).await,
        [(
            "Import".to_owned(),
            "Possible Agents".to_owned(),
            mine.clone(),
            mine
        )],
        "planned, in place"
    );
}

/// A fictional movie; nothing here is real TMDB data.
const MOVIE: i64 = 910_002;

/// The app with a fake TMDB serving [`MOVIE`], and the movie added under
/// a root folder in `folder`: the app, the client, the movie's id and
/// its folder (made here: the test isn't sandboxed).
async fn movie_in(
    pool: &PgPool,
    folder: &Path,
) -> (Router, FakeTmdb, Arc<TmdbClient>, i64, std::path::PathBuf) {
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(
        &format!("/movie/{MOVIE}"),
        json!({
            "id": MOVIE, "imdb_id": "tt9100020", "title": "Possible Caper",
            "original_title": "Possible Caper", "original_language": "en",
            "overview": "A made-up film.", "release_date": "2021-03-05",
            "runtime": 100, "popularity": 1.5, "vote_average": 6.0, "vote_count": 10,
            "genres": [], "alternative_titles": {"titles": []},
            "release_dates": {"results": []}
        }),
    );
    let client = denkeeper_test_support::fixtures::tmdb_client(&tmdb);
    let app = TestApp::new(pool.clone())
        .with_stub_commands(&["RefreshMovie", "ImportListSync"])
        .with_tmdb(Some(client.clone()))
        .router();
    let root = folder.display().to_string();
    let rooted = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": root})),
    )
    .await;
    assert!(rooted.status.is_success(), "{}", rooted.body);
    let profiles = send(&app, "GET", "/api/v3/qualityprofile", None).await;
    let profile = profiles.json()[0]["id"].as_i64().unwrap();
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(json!({"tmdbId": MOVIE, "qualityProfileId": profile,
                    "rootFolderPath": root, "monitored": true,
                    "addOptions": {"searchForMovie": false}})),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie = added.json();
    let path = std::path::PathBuf::from(movie["path"].as_str().unwrap());
    std::fs::create_dir_all(&path).unwrap();
    (app, tmdb, client, movie["id"].as_i64().unwrap(), path)
}

/// F9: a movie's manual import of a file already in its folder is
/// planned; no file row is written.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_manual_import_in_place_is_planned(pool: PgPool) {
    dry_run();
    let disk = tempfile::tempdir().unwrap();
    let (_app, _tmdb, _client, movie, folder) = movie_in(&pool, disk.path()).await;
    let folders = denkeeper_test_support::app::TestFolders::new();
    let video = folder.join("Possible.Caper.2021.1080p.BluRay.x264-GRP.mkv");
    std::fs::write(&video, vec![1_u8; 4096]).unwrap();
    let imported = denkeeper_server::import::movie_manual_import::run_movie_manual_import(
        &pool,
        &folders,
        &denkeeper_test_support::fixtures::command(
            "ManualImport",
            json!({"files": [{"path": video.to_str().unwrap(), "movieId": movie,
                              "quality": {"quality": {"id": 7}}}]}),
        ),
    )
    .await;
    assert!(imported.is_err(), "the only file isn't imported");
    let movie = i32::try_from(movie).unwrap();
    assert!(
        denkeeper_db::movies::movie_files(&pool, Some(&[movie]), None)
            .await
            .unwrap()
            .is_empty(),
        "no file row is written"
    );
    let video = video.to_string_lossy().into_owned();
    let imports: Vec<(String, String, String, String)> = planned(&pool)
        .await
        .into_iter()
        .filter(|(action, ..)| action == "Import")
        .collect();
    assert_eq!(
        imports,
        [(
            "Import".to_owned(),
            "Possible Caper".to_owned(),
            video.clone(),
            video
        )],
        "planned, in place"
    );
}

/// F9: a track file whose artist folder is gone keeps its row in dry run
/// mode, as every deleted file does there.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_track_file_of_a_gone_artist_folder_keeps_its_row(pool: PgPool) {
    dry_run();
    let disk = tempfile::tempdir().unwrap();
    // The root holds a folder (Lidarr's guard), not the artist's.
    std::fs::create_dir(disk.path().join("Another Band")).unwrap();
    let artist_path = disk.path().join("Made Up Band");
    let track = artist_path.join("First/01 - One.flac");
    let metadata: i32 = sqlx::query_scalar(
        "INSERT INTO artist_metadata (foreign_artist_id, name, sort_name)
         VALUES ('11111111-2222-3333-4444-000000000001', 'Made Up Band', 'Band, Made Up')
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO artists (artist_metadata_id, clean_name, sort_name, path,
                              quality_profile_id, metadata_profile_id)
         VALUES ($1, 'madeupband', 'band, made up', $2,
                 (SELECT min(id) FROM music_quality_profiles),
                 (SELECT min(id) FROM music_metadata_profiles))",
    )
    .bind(metadata)
    .bind(artist_path.to_str().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let album: i32 = sqlx::query_scalar(
        "INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title, album_type)
         VALUES ($1, 'aaaaaaaa-2222-3333-4444-000000000001', 'First', 'first', 'Album')
         RETURNING id",
    )
    .bind(metadata)
    .fetch_one(&pool)
    .await
    .unwrap();
    let file: i32 = sqlx::query_scalar(
        "INSERT INTO track_files (album_id, path, size, modified, quality_id)
         VALUES ($1, $2, 1000, now(), 6) RETURNING id",
    )
    .bind(album)
    .bind(track.to_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    let selection = denkeeper_db::music::TrackFileSelection::Ids(vec![file]);
    let rows = denkeeper_db::music::track_files(&pool, &selection)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1, "the file's row, before");
    denkeeper_server::music_import::track_file_deletion::delete_track_files(&pool, &rows)
        .await
        .unwrap();
    assert_eq!(
        denkeeper_db::music::track_files(&pool, &selection)
            .await
            .unwrap()
            .len(),
        1,
        "the row stays"
    );
    let actions: Vec<(String, String, String)> = planned(&pool)
        .await
        .into_iter()
        .map(|(action, subject, source, _)| (action, subject, source))
        .collect();
    assert_eq!(
        actions,
        [(
            "Delete file".to_owned(),
            "Made Up Band".to_owned(),
            track.to_string_lossy().into_owned()
        )],
        "the deletion is planned"
    );
}

/// X6: the movie lists' clean library plans removing a movie on no list;
/// the movie stays.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_movie_lists_clean_is_planned_and_the_movie_stays(pool: PgPool) {
    dry_run();
    let disk = tempfile::tempdir().unwrap();
    let (app, _tmdb, client, movie, folder) = movie_in(&pool, disk.path()).await;
    // A list that names no movie.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let router = Router::new().route(
            "/movies",
            axum::routing::get(|| async { axum::Json(json!([])) }),
        );
        axum::serve(listener, router).await.unwrap();
    });
    let profiles = send(&app, "GET", "/api/v3/qualityprofile", None).await;
    let profile = profiles.json()[0]["id"].as_i64().unwrap();
    let created = send(
        &app,
        "POST",
        "/api/v3/importlist?forceSave=true",
        Some(json!({
            "name": "Empty", "implementation": "StevenLuImport",
            "configContract": "StevenLuSettings",
            "enabled": true, "enableAuto": true, "monitor": "none",
            "rootFolderPath": disk.path().display().to_string(),
            "qualityProfileId": profile,
            "searchOnAdd": false, "minimumAvailability": "released",
            "fields": [{"name": "link", "value": format!("http://127.0.0.1:{port}/movies")}]
        })),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let level = send(
        &app,
        "PUT",
        "/api/v3/config/importlist/1",
        Some(json!({"listSyncLevel": "removeAndDelete"})),
    )
    .await;
    assert!(level.status.is_success(), "{}", level.body);

    let folders = denkeeper_test_support::app::TestFolders::new();
    denkeeper_server::movie_import_lists::sync_movie_lists(&pool, &folders, &client, None)
        .await
        .unwrap();
    let library = send(&app, "GET", "/api/v3/movie", None).await;
    let kept: Vec<i64> = library
        .json()
        .as_array()
        .unwrap()
        .iter()
        .map(|movie| movie["id"].as_i64().unwrap())
        .collect();
    assert_eq!(kept, [movie], "the movie stays in the library");
    assert!(folder.is_dir(), "and its folder");
    let removals: Vec<(String, String, String, String)> = planned(&pool)
        .await
        .into_iter()
        .filter(|(action, ..)| action == "Remove from library")
        .collect();
    assert_eq!(
        removals,
        [(
            "Remove from library".to_owned(),
            "Possible Caper".to_owned(),
            folder.to_string_lossy().into_owned(),
            String::new()
        )],
        "the removal is planned"
    );
}

/// D5: a download imported before dry run mode, not yet marked imported
/// in its client, is planned and stays due: once the mode is off the
/// client still gets the mark.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_due_mark_imported_is_planned_and_stays_due(pool: PgPool) {
    dry_run();
    let disk = tempfile::tempdir().unwrap();
    show_in(&pool, disk.path()).await;
    let app = app(&pool);
    let folders = denkeeper_test_support::app::TestFolders::new();
    let transmission = FakeTransmission::start().await;
    let client = send(
        &app,
        "POST",
        "/api/v5/downloadclient?skipTesting=true",
        Some(json!({
            "name": "Transmission",
            "implementation": "Transmission",
            "configContract": "TransmissionSettings",
            "enable": true,
            "priority": 1,
            "removeCompletedDownloads": false,
            "removeFailedDownloads": true,
            "tags": [],
            "fields": [
                {"name": "host", "value": "127.0.0.1"},
                {"name": "port", "value": transmission.port},
                {"name": "urlBase", "value": "/transmission/"},
                {"name": "tvCategory", "value": "tv-sonarr"}
            ]
        })),
    )
    .await;
    assert_eq!(client.status, StatusCode::CREATED, "{}", client.body);
    let title = "Possible.Agents.S01E02.720p.HDTV.x264-GRP";
    transmission.with(|state| {
        state.torrents = vec![json!({
            "hashString": format!("{:040x}", 11),
            "name": title,
            "downloadDir": "/downloads",
            "totalSize": 1000,
            "leftUntilDone": 0,
            "isFinished": true,
            "status": 6,
            "labels": ["tv-sonarr"],
            "eta": -1,
        })];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &folders)
        .await
        .unwrap();
    // As an import before the mode left it.
    sqlx::query("UPDATE tracked_downloads SET state = 'imported', client_marked_imported = false")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &folders)
        .await
        .unwrap();
    let marked: bool = sqlx::query_scalar("SELECT client_marked_imported FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!marked, "the mark is still due");
    let marks: Vec<(String, String)> = planned(&pool)
        .await
        .into_iter()
        .filter(|(action, ..)| action == "Mark imported in client")
        .map(|(action, subject, ..)| (action, subject))
        .collect();
    assert_eq!(
        marks,
        [("Mark imported in client".to_owned(), title.to_owned())],
        "the mark is planned"
    );
}

/// Use Reflinks' conversion (D216) plans each hardlinked library file and
/// changes none.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_reflink_conversion_is_planned_and_the_links_stay(pool: PgPool) {
    use std::os::unix::fs::MetadataExt;

    dry_run();
    let disk = tempfile::tempdir().unwrap();
    show_in(&pool, disk.path()).await;
    let library = disk.path().join("Possible Agents/Season 1/s01e01.mkv");
    let download = disk.path().join("s01e01.mkv");
    std::fs::hard_link(&library, &download).unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"useReflinks": true}),
    )
    .await
    .unwrap();
    let message =
        denkeeper_server::import::reflink_conversion::convert_hardlinks_to_reflinks(&pool)
            .await
            .unwrap()
            .unwrap();
    assert!(
        message.contains(denkeeper_server::dry_run::NOT_DONE),
        "{message}"
    );
    let path = library.to_string_lossy().into_owned();
    assert_eq!(
        planned(&pool).await,
        [(
            "Reflink file".to_owned(),
            "Hardlinked library file".to_owned(),
            path,
            String::new()
        )],
        "planned"
    );
    assert_eq!(
        std::fs::metadata(&library).unwrap().ino(),
        std::fs::metadata(&download).unwrap().ino(),
        "still one file"
    );
}

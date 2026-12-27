//! Movie feeds and searches, and what follows a search: grabs, the
//! movie history and blocklist, pushed releases, the movie queue, and
//! held releases. The search's parts start from [`searched_movie`].

use axum::Router;
use axum::http::StatusCode;
use denkeeper_db::movies::MovieHistoryEvent;
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{MOVIE, tmdb_client};
use denkeeper_test_support::http::{Reply, send};
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;
use tempfile::TempDir;

use crate::{SPEC, app, app_with_folders, command, movie_details};

const MOVIE_CAPS: &str = r#"<caps><limits max="100" default="100"/><searching>
<search available="yes" supportedParams="q"/>
<movie-search available="yes" supportedParams="q,imdbid,tmdbid"/>
</searching><categories><category id="2000" name="Movies"/></categories></caps>"#;

const MOVIE_FEED: &str = r#"<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>
<item><title>Possible.Heist.2021.720p.WEB-DL.DD5.1.H.264-GRP</title><guid>web</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/web.nzb" length="4294967296" type="application/x-nzb"/>
<newznab:attr name="size" value="4294967296"/><newznab:attr name="tmdbid" value="910001"/></item>
<item><title>Possible.Heist.2021.1080p.BluRay.x264-GRP</title><guid>bluray</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/bluray.nzb" length="10737418240" type="application/x-nzb"/>
<newznab:attr name="size" value="10737418240"/><newznab:attr name="tmdbid" value="910001"/>
<newznab:attr name="language" value="English, French"/></item>
<item><title>Another.Film.2019.1080p.BluRay.x264-GRP</title><guid>other</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/other.nzb" length="10737418240" type="application/x-nzb"/></item>
<item><title>random-garbage</title><guid>garbage</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/garbage.nzb" length="1000" type="application/x-nzb"/></item>
</channel></rss>"#;

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_look_at_the_movie_feeds_fetches_one_page(pool: PgPool) {
    let app = app(pool.clone(), None);
    let fake = FakeIndexer::start().await;
    fake.with(|state| {
        // Pages of two: the four-item feed is a full page, so a sync with
        // an old mark would page on.
        state.caps = MOVIE_CAPS.replace(r#"max="100" default="100""#, r#"max="2" default="2""#);
        state.feed = MOVIE_FEED.to_owned();
    });
    let settings = json!({"baseUrl": fake.base_url(), "apiPath": "/api", "apiKey": "movie-key",
                          "categories": [2000]});
    let indexer = denkeeper_db::indexers::insert_indexer(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::indexers::IndexerDefinition {
            name: "Usenet films".to_owned(),
            implementation: "Newznab".to_owned(),
            config_contract: "NewznabSettings".to_owned(),
            settings: settings.as_object().unwrap().clone(),
            enable_rss: true,
            enable_automatic_search: true,
            enable_interactive_search: true,
            protocol: "usenet".to_owned(),
            priority: 25,
            season_search_maximum_single_episode_age: 0,
            download_client_id: None,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let old = denkeeper_db::indexers::RssSyncRelease {
        // Whole seconds: PostgreSQL keeps microseconds.
        publish_date: chrono::DateTime::from_timestamp(1_451_606_400, 0).unwrap(),
        guid: "long-ago".to_owned(),
    };
    denkeeper_db::indexers::record_rss_release(&pool, indexer, &old)
        .await
        .unwrap();

    let feeds = send(&app, "GET", "/api/v3/release", None).await;
    assert_eq!(feeds.status, StatusCode::OK, "{}", feeds.body);
    let pages = fake
        .requests()
        .into_iter()
        .filter(|query| !query.contains("t=caps"))
        .count();
    assert_eq!(
        pages, 1,
        "a look at the feeds pages back to the mark (D192)"
    );
    let kept = denkeeper_db::indexers::last_rss_release(&pool, indexer)
        .await
        .unwrap();
    assert_eq!(kept, Some(old), "a look at the feeds moves no mark");
}

/// What the parts of the movie search start from: a monitored movie in
/// a root folder, the films' Newznab indexer on the fake (its caps
/// [`MOVIE_CAPS`], its feed [`MOVIE_FEED`]), the free space check off
/// for imports, and the movie's interactive search, made once.
struct SearchedMovie {
    app: Router,
    server_folders: TestFolders,
    movie_id: i64,
    /// The fake indexer, whose requests the parts read.
    fake: FakeIndexer,
    /// The fake's download URL base, as the feed's links have it.
    downloads: String,
    /// The answer to the movie's `GET /api/v3/release`: the releases
    /// the grabs take, the best first.
    found: Reply,
    /// TMDB's fake and the root folder, kept for the test's length.
    kept: (FakeTmdb, TempDir),
}

/// Sets up a [`SearchedMovie`], asserting each setup step's answer.
async fn searched_movie(pool: &PgPool) -> SearchedMovie {
    let server_folders = TestFolders::new();
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app_with_folders(pool.clone(), Some(tmdb_client(&tmdb)), &server_folders);
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let movie_id = added.body["id"].as_i64().unwrap();

    let fake = FakeIndexer::start().await;
    let downloads = format!("{}/download", fake.base_url());
    fake.with(|state| {
        state.caps = MOVIE_CAPS.to_owned();
        state.feed = MOVIE_FEED.replace("http://example.invalid", &downloads);
        state.files.push((
            "bluray.nzb".to_owned(),
            br#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file subject="a"/></nzb>"#
                .to_vec(),
        ));
    });
    let settings = json!({"baseUrl": fake.base_url(), "apiPath": "/api", "apiKey": "movie-key",
                          "categories": [2000]});
    denkeeper_db::indexers::insert_indexer(
        pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::indexers::IndexerDefinition {
            name: "Usenet films".to_owned(),
            implementation: "Newznab".to_owned(),
            config_contract: "NewznabSettings".to_owned(),
            settings: settings.as_object().unwrap().clone(),
            enable_rss: true,
            enable_automatic_search: true,
            enable_interactive_search: true,
            protocol: "usenet".to_owned(),
            priority: 25,
            season_search_maximum_single_episode_age: 0,
            download_client_id: None,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();

    // Radarr's `FreeSpaceSpecification` reads the importing switch: with
    // it on, a minimum no disk has rejects nothing.
    let mut media = send(&app, "GET", "/api/v3/config/mediamanagement", None)
        .await
        .body;
    media["skipFreeSpaceCheckWhenImporting"] = json!(true);
    media["minimumFreeSpaceWhenImporting"] = json!(2_000_000_000);
    let saved = send(&app, "PUT", "/api/v3/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let found = send(
        &app,
        "GET",
        &format!("/api/v3/release?movieId={movie_id}"),
        None,
    )
    .await;
    SearchedMovie {
        app,
        server_folders,
        movie_id,
        fake,
        downloads,
        found,
        kept: (tmdb, movies),
    }
}

/// What [`grab_the_bluray`] leaves: the blackhole's folders, and the
/// grab's request and answer.
struct Grab {
    /// Where the movies' usenet blackhole puts the NZBs it takes.
    nzb_folder: TempDir,
    /// The blackhole's watch folder, which the client's poll reads.
    watch_folder: TempDir,
    posted: Value,
    grabbed: Reply,
}

/// Adds the movies' usenet blackhole and grabs `best`, the searched
/// BluRay release, by its guid: the grab the parts after the first
/// grab start from.
async fn grab_the_bluray(pool: &PgPool, app: &Router, best: &Value) -> Grab {
    // Grabbing: the movies' usenet blackhole takes the NZB.
    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    denkeeper_db::downloads::insert_download_client(
        pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let posted = json!({"guid": "bluray", "indexerId": best["indexerId"], "title": best["title"]});
    let grabbed = send(app, "POST", "/api/v3/release", Some(posted.clone())).await;
    Grab {
        nzb_folder,
        watch_folder,
        posted,
        grabbed,
    }
}

/// A release of `title` pushed as an indexer pushes it, its NZB the
/// fake's BluRay one under `downloads`.
fn pushed_release(downloads: &str, title: &str) -> Value {
    json!({"title": title, "downloadUrl": format!("{downloads}/bluray.nzb"),
           "protocol": "usenet", "publishDate": chrono::Utc::now().to_rfc3339(),
           "indexer": "Usenet films", "size": 10_737_418_240_i64})
}

/// The movie's interactive search: Radarr's id search, the releases
/// judged and ordered, the best one Radarr's shape.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_is_searched_as_radarr_searches(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let SearchedMovie {
        app,
        server_folders: _server_folders,
        movie_id,
        fake,
        downloads: _downloads,
        found,
        kept: _kept,
    } = searched_movie(&pool).await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    spec.check("get", "/api/v3/release", found.status, &found.body);
    // Radarr's id search, both ids at once; the title tier isn't needed.
    let searches: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|query| !query.contains("t=caps"))
        .collect();
    assert!(
        searches[0].starts_with("t=movie&cat=2000&extended=1&apikey=movie-key&offset=0&limit=100")
            && searches[0].ends_with("&tmdbid=910001&imdbid=9100010"),
        "{searches:?}"
    );
    assert!(
        searches.iter().all(|query| !query.contains("q=")),
        "the id search never falls back to a title query: {:?}",
        searches
    );

    let releases = found.body.as_array().unwrap();
    let titles: Vec<&str> = releases
        .iter()
        .map(|r| r["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Possible.Heist.2021.1080p.BluRay.x264-GRP",
            "Possible.Heist.2021.720p.WEB-DL.DD5.1.H.264-GRP",
            "Another.Film.2019.1080p.BluRay.x264-GRP",
            "random-garbage",
        ],
        "the searched movie's best first, then the others in order"
    );
    let best = &releases[0];
    assert_eq!(best["approved"], true, "{best}");
    assert_eq!(best["mappedMovieId"], movie_id);
    assert_eq!(best["movieRequested"], true);
    assert_eq!(best["downloadAllowed"], true);
    assert_eq!(best["quality"]["quality"]["name"], "Bluray-1080p");
    assert_eq!(best["tmdbId"], 910_001);
    assert_eq!(best["releaseGroup"], "GRP");
    assert_eq!(best["movieTitles"], json!(["Possible Heist"]));
    assert_eq!(
        best["languages"],
        json!([{"id": 1, "name": "English"}, {"id": 2, "name": "French"}]),
        "the indexer's languages, as Radarr's"
    );
    assert_eq!(best["releaseWeight"], 0);
    assert_eq!(best["indexer"], "Usenet films");
    assert_eq!(best["protocol"], "usenet");
    assert_eq!(releases[1]["rejected"], true);
    assert_eq!(
        releases[1]["rejections"],
        json!(["WEBDL-720p is not wanted in profile"])
    );
    assert_eq!(
        releases[2]["rejections"],
        json!(["Unknown Movie. Unable to match to correct movie using release title."])
    );
    assert_eq!(releases[2]["mappedMovieId"], Value::Null);
    assert_eq!(releases[2]["downloadAllowed"], false);
    assert_eq!(
        releases[3]["rejections"],
        json!(["Unable to parse release"])
    );
    assert_eq!(releases[3]["quality"]["quality"]["name"], "Unknown");

    let shown = send(&app, "GET", &format!("/api/v3/movie/{movie_id}"), None).await;
    assert!(shown.body["lastSearchTime"].is_string(), "{}", shown.body);
}

/// A searched release grabbed by its guid into the movies' usenet
/// blackhole, with its history; unknown, expired and invalid grabs
/// refused.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_searched_movie_release_is_grabbed(pool: PgPool) {
    let SearchedMovie {
        app,
        server_folders: _server_folders,
        movie_id,
        fake: _fake,
        downloads: _downloads,
        found,
        kept: _kept,
    } = searched_movie(&pool).await;
    let Grab {
        nzb_folder,
        watch_folder: _watch_folder,
        posted,
        grabbed,
    } = grab_the_bluray(&pool, &app, &found.body[0]).await;
    let best = &found.body[0];
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(grabbed.body, posted, "the request, echoed");
    assert!(
        nzb_folder
            .path()
            .join("Possible.Heist.2021.1080p.BluRay.x264-GRP.nzb")
            .exists(),
        "the grab writes the release's NZB to the blackhole folder"
    );
    let (event, quality, title, data): (String, i32, String, Value) = sqlx::query_as(
        "SELECT event_type::text, quality_id, source_title, data FROM movie_history WHERE movie_id = $1",
    )
    .bind(i32::try_from(movie_id).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (event.as_str(), quality, title.as_str()),
        ("grabbed", 7, "Possible.Heist.2021.1080p.BluRay.x264-GRP")
    );
    assert_eq!(data["downloadClient"], "UsenetBlackhole");
    assert_eq!(data["downloadClientName"], "Film drop");
    assert_eq!(data["movieMatchType"], "Id", "the indexer's TMDB id");
    assert_eq!(data["releaseSource"], "InteractiveSearch");
    assert_eq!(data["tmdbId"], "910001");
    assert_eq!(data["protocol"], "1");
    assert_eq!(data["indexerFlags"], "0");
    let tracked: i64 = sqlx::query_scalar("SELECT count(*) FROM tracked_downloads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(tracked, 0, "a blackhole gives no download to track");

    let unknown_movie = send(
        &app,
        "POST",
        "/api/v3/release",
        Some(json!({"guid": "other", "indexerId": best["indexerId"]})),
    )
    .await;
    assert_eq!(unknown_movie.status, StatusCode::NOT_FOUND);
    assert_eq!(
        unknown_movie.body["message"],
        "Unable to find matching movie, will need to be manually provided"
    );
    let expired = send(
        &app,
        "POST",
        "/api/v3/release",
        Some(json!({"guid": "nothing", "indexerId": 1})),
    )
    .await;
    assert_eq!(expired.status, StatusCode::NOT_FOUND);
    let invalid = send(&app, "POST", "/api/v3/release", Some(json!({"guid": ""}))).await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
}

/// D186 and D192: a movie version's downloads and history are its own.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_version_is_judged_on_its_own(pool: PgPool) {
    let SearchedMovie {
        app,
        server_folders: _server_folders,
        movie_id,
        fake: _fake,
        downloads: _downloads,
        found,
        kept: _kept,
    } = searched_movie(&pool).await;
    let _grab = grab_the_bluray(&pool, &app, &found.body[0]).await;
    // D186: an extra version is judged on its own: its profile, its
    // downloads and its history, which the main judge leaves out.
    use denkeeper_server::movie_search::movie_release_search::{load_movie, load_movie_version};
    let id = i32::try_from(movie_id).unwrap();
    let profile: i32 =
        sqlx::query_scalar("SELECT id FROM movie_quality_profiles ORDER BY id DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    let version = denkeeper_db::movies::add_movie_version(&pool, id, "2160p", profile, true)
        .await
        .unwrap();
    let client: i32 =
        sqlx::query_scalar("SELECT id FROM download_clients WHERE library = 'movies' LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    for (download, linked) in [("main-dl", None), ("version-dl", Some(version))] {
        let tracked = denkeeper_db::downloads::record_movie_grab(
            &mut connection,
            &denkeeper_db::downloads::MovieGrab {
                download_client_id: client,
                download_id: download.to_owned(),
                protocol: denkeeper_profiles::DownloadProtocol::Usenet,
                title: "Possible.Heist.2021.2160p.BluRay.x265-UHD".to_owned(),
                indexer: "Usenet films".to_owned(),
                movie_id: id,
            },
        )
        .await
        .unwrap();
        denkeeper_db::movies::link_download_version(&mut connection, tracked, linked)
            .await
            .unwrap();
    }
    let grab_row: i32 = sqlx::query_scalar(
        "INSERT INTO movie_history (movie_id, event_type, quality_id, source_title, data)
         VALUES ($1, 'grabbed', 19, 'Possible.Heist.2021.2160p.BluRay.x265-UHD', '{}')
         RETURNING id",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    denkeeper_db::movies::link_history_version(&pool, grab_row, version)
        .await
        .unwrap();
    drop(connection);
    let main = load_movie(&pool, id).await.unwrap().unwrap();
    let extra = load_movie_version(&pool, id, version)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(main.judge.queued.len(), 1, "the main download only");
    assert_eq!(extra.judge.queued.len(), 1, "the version's download only");
    assert!(
        main.history.iter().all(|row| row.id != grab_row),
        "not the main's"
    );
    assert_eq!(
        extra.history.iter().map(|row| row.id).collect::<Vec<_>>(),
        [grab_row]
    );
    assert_eq!(extra.judge.profile.id, profile);
    assert_eq!(extra.version.as_ref().unwrap().name, "2160p");
    assert!(
        load_movie_version(&pool, id, version + 1)
            .await
            .unwrap()
            .is_none(),
        "a version id the movie doesn't have loads nothing"
    );
    assert_eq!(
        denkeeper_db::movies::version_downloads_in_queue(&pool, version)
            .await
            .unwrap(),
        1
    );
    // D192: the version's grabs and the main's don't take each
    // other's downloads: the movie's tracked downloads say whose each
    // is, and a grab recording one checks it.
    let tracked = denkeeper_db::movies::movie_tracked_downloads(&pool, id)
        .await
        .unwrap();
    assert_eq!(
        tracked
            .iter()
            .map(|row| (row.download_id.as_str(), row.version_id))
            .collect::<Vec<_>>(),
        [("main-dl", None), ("version-dl", Some(version))]
    );
    let mut connection = pool.acquire().await.unwrap();
    assert_eq!(
        denkeeper_db::movies::tracked_download_owner(&mut connection, id, client, "version-dl")
            .await
            .unwrap(),
        Some(denkeeper_db::movies::DownloadOwner::Version(version))
    );
    assert_eq!(
        denkeeper_db::movies::tracked_download_owner(&mut connection, id, client, "main-dl")
            .await
            .unwrap(),
        Some(denkeeper_db::movies::DownloadOwner::Main)
    );
    assert_eq!(
        denkeeper_db::movies::tracked_download_owner(&mut connection, id, client, "none")
            .await
            .unwrap(),
        None
    );
    drop(connection);
    // The queue keeps the version: refused, counted under the
    // version's lock (D192), until its download is done.
    assert_eq!(
        denkeeper_db::movies::delete_movie_version(&pool, id, version)
            .await
            .unwrap(),
        denkeeper_db::movies::MovieVersionDeletion::InQueue
    );
    sqlx::query("UPDATE tracked_downloads SET state = 'imported' WHERE download_id = 'version-dl'")
        .execute(&pool)
        .await
        .unwrap();
    // Removing the version takes its history along, so nothing of it
    // reads as the main's afterwards; its downloads stay, unlinked.
    assert_eq!(
        denkeeper_db::movies::delete_movie_version(&pool, id, version)
            .await
            .unwrap(),
        denkeeper_db::movies::MovieVersionDeletion::Deleted
    );
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT download_id FROM tracked_downloads WHERE download_id LIKE '%-dl'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(left, ["main-dl", "version-dl"]);
    let links: i64 = sqlx::query_scalar("SELECT count(*) FROM tracked_download_versions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(links, 0, "unlinked");
    let history: i64 = sqlx::query_scalar("SELECT count(*) FROM movie_history WHERE id = $1")
        .bind(grab_row)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(history, 0);
    sqlx::query("DELETE FROM tracked_downloads WHERE download_id IN ('main-dl', 'version-dl')")
        .execute(&pool)
        .await
        .unwrap();
}

/// The grab in the movie history, Radarr's shape and filters.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_grab_is_in_radarrs_history(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let SearchedMovie {
        app,
        server_folders: _server_folders,
        movie_id,
        fake: _fake,
        downloads: _downloads,
        found,
        kept: _kept,
    } = searched_movie(&pool).await;
    let _grab = grab_the_bluray(&pool, &app, &found.body[0]).await;
    // The grab in the history, Radarr's shape.
    let history = send(&app, "GET", "/api/v3/history?includeMovie=true", None).await;
    assert_eq!(history.status, StatusCode::OK, "{}", history.body);
    spec.check("get", "/api/v3/history", history.status, &history.body);
    assert_eq!(history.body["totalRecords"], 1);
    assert_eq!(history.body["sortKey"], "date");
    let grab = &history.body["records"][0];
    assert_eq!(grab["eventType"], "grabbed");
    assert_eq!(grab["movieId"], movie_id);
    assert_eq!(grab["quality"]["quality"]["id"], 7);
    assert_eq!(grab["languages"][0]["name"], "English");
    assert_eq!(grab["movie"]["id"], movie_id);
    assert_eq!(grab["data"]["indexer"], "Usenet films");
    assert!(grab.get("downloadId").is_none(), "a blackhole gives none");
    let filtered = send(&app, "GET", "/api/v3/history?eventType=4", None).await;
    assert_eq!(filtered.body["totalRecords"], 0, "no failures");
    let by_quality = send(&app, "GET", "/api/v3/history?quality=7&languages=1", None).await;
    assert_eq!(by_quality.body["totalRecords"], 1);
    let of_movie = send(
        &app,
        "GET",
        &format!("/api/v3/history/movie?movieId={movie_id}&eventType=grabbed"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/history/movie",
        of_movie.status,
        &of_movie.body,
    );
    assert_eq!(of_movie.body.as_array().unwrap().len(), 1);
    assert!(
        of_movie.body[0].get("movie").is_none(),
        "the movie's own history leaves the movie out: {}",
        of_movie.body
    );
    let since = send(
        &app,
        "GET",
        "/api/v3/history/since?date=2000-01-01T00:00:00Z&eventType=1",
        None,
    )
    .await;
    spec.check("get", "/api/v3/history/since", since.status, &since.body);
    assert_eq!(since.body.as_array().unwrap().len(), 1);
    let unknown_event = send(
        &app,
        "GET",
        "/api/v3/history/movie?movieId=1&eventType=nope",
        None,
    )
    .await;
    assert_eq!(unknown_event.status, StatusCode::BAD_REQUEST);
}

/// A blocklisted release rejected, listed and removed, and the
/// movies' blocklist cleared by `ClearBlocklist`.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_blocklist_rejects_lists_and_clears(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let SearchedMovie {
        app,
        server_folders,
        movie_id,
        fake: _fake,
        downloads: _downloads,
        found,
        kept: _kept,
    } = searched_movie(&pool).await;
    let _grab = grab_the_bluray(&pool, &app, &found.body[0]).await;
    // A blocklisted release: rejected, listed, then removed.
    let mut transaction = pool.begin().await.unwrap();
    let blocked = denkeeper_db::movies::NewMovieBlocklist {
        movie_id: i32::try_from(movie_id).unwrap(),
        source_title: "Possible.Heist.2021.720p.WEB-DL.DD5.1.H.264-GRP".to_owned(),
        quality_id: 3,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        languages: vec![1],
        published_date: Some(
            chrono::DateTime::parse_from_rfc3339("2026-03-14T21:10:42Z")
                .unwrap()
                .into(),
        ),
        size: Some(4_294_967_296),
        protocol: "usenet".to_owned(),
        indexer: Some("Usenet films".to_owned()),
        indexer_flags: 0,
        message: Some("Manually marked as failed".to_owned()),
        torrent_info_hash: None,
    };
    let blocked_id = blocked.insert(&mut transaction).await.unwrap();
    transaction.commit().await.unwrap();
    let again = send(
        &app,
        "GET",
        &format!("/api/v3/release?movieId={movie_id}"),
        None,
    )
    .await;
    let by_guid = |guid: &str| {
        again
            .body
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["guid"] == guid)
            .unwrap()
            .clone()
    };
    let web = by_guid("web");
    assert!(
        web["rejections"]
            .as_array()
            .unwrap()
            .contains(&json!("Release is blocklisted")),
        "{web}"
    );
    assert!(
        web.get("history").is_none(),
        "a release never grabbed has no history: {}",
        web
    );
    let bluray = by_guid("bluray");
    assert!(bluray["history"]["grabbed"].is_string(), "{bluray}");
    assert!(
        bluray["history"].get("failed").is_none(),
        "a grabbed release with no failure has no failed time: {}",
        bluray
    );
    let blocklist = send(
        &app,
        "GET",
        "/api/v3/blocklist?sortKey=movieMetadata.sortTitle",
        None,
    )
    .await;
    assert_eq!(blocklist.status, StatusCode::OK, "{}", blocklist.body);
    spec.check(
        "get",
        "/api/v3/blocklist",
        blocklist.status,
        &blocklist.body,
    );
    assert_eq!(blocklist.body["sortKey"], "movieMetadata.sortTitle");
    let row = &blocklist.body["records"][0];
    assert_eq!(row["protocol"], "usenet");
    assert_eq!(row["quality"]["quality"]["id"], 3);
    assert_eq!(row["movie"]["id"], movie_id);
    let torrents = send(&app, "GET", "/api/v3/blocklist?protocols=torrent", None).await;
    assert_eq!(torrents.body["totalRecords"], 0);
    let of_movie = send(
        &app,
        "GET",
        &format!("/api/v3/blocklist/movie?movieId={movie_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/blocklist/movie",
        of_movie.status,
        &of_movie.body,
    );
    assert_eq!(of_movie.body.as_array().unwrap().len(), 1);
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v3/blocklist/{blocked_id}"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK);
    let bulk = send(
        &app,
        "DELETE",
        "/api/v3/blocklist/bulk",
        Some(json!({"ids": [blocked_id]})),
    )
    .await;
    assert_eq!(
        (bulk.status, bulk.body.clone()),
        (StatusCode::OK, json!({}))
    );
    let empty = send(&app, "GET", "/api/v3/blocklist", None).await;
    assert_eq!(empty.body["totalRecords"], 0);

    // `ClearBlocklist` empties the movies' when sent to /api/v3/command
    // (its `library` argument), and only the shows' without one.
    let mut transaction = pool.begin().await.unwrap();
    blocked.insert(&mut transaction).await.unwrap();
    transaction.commit().await.unwrap();
    let registry =
        denkeeper_server::commands::registry(pool.clone(), None, None, server_folders.cloned());
    let clear = registry.get("ClearBlocklist").unwrap();
    let shows = clear
        .start(command("ClearBlocklist", json!({})))
        .await
        .unwrap();
    assert_eq!(
        shows.as_deref(),
        Some("0 blocklist item(s) removed"),
        "the shows' blocklist alone"
    );
    let cleared = clear
        .start(command("ClearBlocklist", json!({"library": "movies"})))
        .await
        .unwrap();
    assert_eq!(
        cleared.as_deref(),
        Some("1 blocklist item(s) removed"),
        "the movie's row is counted"
    );
    let cleared = send(&app, "GET", "/api/v3/blocklist", None).await;
    assert_eq!(
        cleared.body["totalRecords"], 0,
        "the movie blocklist is empty: {}",
        cleared.body
    );
}

/// Pushed releases judged as RSS: held by the delay, grabbed once
/// free, refused while their indexer backs off.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn pushed_movie_releases_are_judged_as_rss(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let SearchedMovie {
        app,
        server_folders: _server_folders,
        movie_id,
        fake: _fake,
        downloads,
        found,
        kept: _kept,
    } = searched_movie(&pool).await;
    let Grab {
        nzb_folder,
        watch_folder: _watch_folder,
        posted: _posted,
        grabbed: _grabbed,
    } = grab_the_bluray(&pool, &app, &found.body[0]).await;
    let best = &found.body[0];
    // Pushed releases: judged as RSS, held by the delay, grabbed once free.
    sqlx::query("DELETE FROM movie_history")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE movie_delay_profiles SET usenet_delay = 60")
        .execute(&pool)
        .await
        .unwrap();
    let pushed = |title: &str| pushed_release(&downloads, title);
    let invalid = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(json!({"protocol": "usenet"})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let held = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.BluRay.x264-PUSH")),
    )
    .await;
    assert_eq!(held.status, StatusCode::OK, "{}", held.body);
    spec.check("post", "/api/v3/release/push", held.status, &held.body);
    assert_eq!(
        held.body[0]["rejections"],
        json!(["Waiting for better quality release"])
    );
    assert_eq!(held.body[0]["temporarilyRejected"], true);
    assert_eq!(
        held.body[0]["indexerId"], best["indexerId"],
        "resolved by name"
    );
    let pending: Vec<(String, Option<i32>)> =
        sqlx::query_as("SELECT reason, indexer_id FROM movie_pending_releases")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0, "delay");
    // The held release is in the movie queue until its delay is over.
    let queue = send(&app, "GET", "/api/v3/queue?includeMovie=true", None).await;
    assert_eq!(queue.status, StatusCode::OK, "{}", queue.body);
    spec.check("get", "/api/v3/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    let held_item = &queue.body["records"][0];
    assert_eq!(held_item["status"], "delay");
    assert_eq!(held_item["trackedDownloadState"], "downloading");
    assert_eq!(held_item["movieId"], movie_id);
    assert_eq!(held_item["movie"]["id"], movie_id);
    assert_eq!(held_item["quality"]["quality"]["name"], "Bluray-1080p");
    assert_eq!(held_item["indexer"], "Usenet films");
    assert!(
        held_item.get("downloadId").is_none(),
        "a delayed release has no download id yet: {}",
        held_item
    );
    assert!(
        held_item["estimatedCompletionTime"].is_string(),
        "a delayed release shows when it will be grabbed: {}",
        held_item
    );
    let counts = send(&app, "GET", "/api/v3/queue/status", None).await;
    spec.check("get", "/api/v3/queue/status", counts.status, &counts.body);
    assert_eq!(
        (
            counts.body["totalCount"].clone(),
            counts.body["count"].clone()
        ),
        (json!(1), json!(1))
    );
    let details = send(
        &app,
        "GET",
        &format!("/api/v3/queue/details?movieId={movie_id}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v3/queue/details",
        details.status,
        &details.body,
    );
    assert_eq!(details.body.as_array().unwrap().len(), 1);
    assert!(
        details.body[0].get("movie").is_none(),
        "the queue details leave the movie out unless asked: {}",
        details.body
    );
    sqlx::query("UPDATE movie_delay_profiles SET usenet_delay = 0")
        .execute(&pool)
        .await
        .unwrap();
    let waiting = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-PUSH")),
    )
    .await;
    assert_eq!(
        waiting.body[0]["rejections"],
        json!([
            "Release containing at least one matching movie is already pending, delaying pushed release"
        ]),
        "{}",
        waiting.body
    );
    sqlx::query("DELETE FROM movie_pending_releases")
        .execute(&pool)
        .await
        .unwrap();
    let grabbed = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.BluRay.x264-PUSH")),
    )
    .await;
    assert_eq!(grabbed.body[0]["approved"], true, "{}", grabbed.body);
    assert!(
        nzb_folder
            .path()
            .join("Possible.Heist.2021.1080p.BluRay.x264-PUSH.nzb")
            .exists(),
        "a pushed, approved release is grabbed to the blackhole folder"
    );
    let source: String = sqlx::query_scalar(
        "SELECT data->>'releaseSource' FROM movie_history ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(source, "ReleasePush");
    let unknown = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Some.Unknown.Film.1999.1080p.BluRay.x264-GRP")),
    )
    .await;
    assert_eq!(
        unknown.body[0]["rejections"],
        json!(["Unknown Movie. Unable to match to existing movie in Library using release title."])
    );
    let unparsed = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("garbage")),
    )
    .await;
    assert_eq!(unparsed.status, StatusCode::BAD_REQUEST);
    // Radarr's BlockedIndexerSpecification: a push from the indexer while
    // it backs off waits.
    sqlx::query(
        "INSERT INTO indexer_status (indexer_id, escalation_level, disabled_till)
         VALUES ($1, 1, '2099-01-01T12:00:00Z')
         ON CONFLICT (indexer_id) DO UPDATE SET escalation_level = 1,
                                                disabled_till = EXCLUDED.disabled_till",
    )
    .bind(i32::try_from(best["indexerId"].as_i64().unwrap()).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let blocked = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-PUSH")),
    )
    .await;
    assert_eq!(blocked.status, StatusCode::OK, "{}", blocked.body);
    let message = "Indexer Usenet films is blocked till 1/1/2099 12:00:00 PM due to failures, \
                   cannot grab release.";
    assert!(
        blocked.body[0]["rejections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|rejection| rejection == message),
        "{}",
        blocked.body
    );
    sqlx::query("DELETE FROM indexer_status")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM movie_pending_releases")
        .execute(&pool)
        .await
        .unwrap();
}

/// The movie queue after a grab: the client's poll, removals, held
/// releases grabbed and failed, then the searches and RSS sync.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_movie_queue_is_cleared_and_the_movie_searches_run(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let SearchedMovie {
        app,
        server_folders,
        movie_id,
        fake,
        downloads,
        found,
        kept: _kept,
    } = searched_movie(&pool).await;
    let Grab {
        nzb_folder,
        watch_folder,
        posted: _posted,
        grabbed: _grabbed,
    } = grab_the_bluray(&pool, &app, &found.body[0]).await;
    let pushed = |title: &str| pushed_release(&downloads, title);
    // The movie client's poll: a download in the watch folder is matched to
    // the movie by its title and shown in the movie queue, not the shows'.
    let folder = watch_folder
        .path()
        .join("Possible.Heist.2021.1080p.BluRay.x264-OTHER");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("movie.mkv"), b"film").unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let tracked: (Option<i32>, String) = sqlx::query_as(
        "SELECT movie_id, state FROM tracked_downloads WHERE title LIKE 'Possible.Heist%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        tracked,
        (
            Some(i32::try_from(movie_id).unwrap()),
            "downloading".to_owned()
        )
    );
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    spec.check("get", "/api/v3/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    let item = &queue.body["records"][0];
    assert_eq!(item["movieId"], movie_id);
    assert_eq!(item["status"], "downloading");
    assert_eq!(item["trackedDownloadStatus"], "ok");
    assert_eq!(item["statusMessages"], json!([]));
    assert_eq!(item["downloadClient"], "Film drop");
    assert_eq!(item["quality"]["quality"]["name"], "Bluray-1080p");
    assert!(
        item["downloadId"].is_string(),
        "the queue item carries the client's download id: {}",
        item
    );
    let shows = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(
        shows.body["totalRecords"], 0,
        "the shows' queue has its own"
    );
    // Radarr's QueueSpecification: the queued download meets the cutoff.
    sqlx::query("DELETE FROM movie_history")
        .execute(&pool)
        .await
        .unwrap();
    let queued = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.WEB-DL.DD5.1.H.264-PUSH")),
    )
    .await;
    assert_eq!(
        queued.body[0]["rejections"],
        json!(["Quality for release in queue already meets cutoff: Bluray-1080p v1"]),
        "{}",
        queued.body
    );

    // Removing from the movie queue. A download Denkeeper grabbed is failed
    // when blocklisted, here without a search for a replacement.
    let movie = i32::try_from(movie_id).unwrap();
    let (tracked_id, download_id): (i32, String) = sqlx::query_as(
        "SELECT id, download_id FROM tracked_downloads WHERE title LIKE 'Possible.Heist%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::movies::NewMovieHistory {
        movie_id: movie,
        event_type: MovieHistoryEvent::Grabbed,
        quality_id: 7,
        revision_version: 1,
        revision_real: 0,
        revision_is_repack: false,
        source_title: "Possible.Heist.2021.1080p.BluRay.x264-OTHER".to_owned(),
        download_id: Some(download_id.clone()),
        languages: vec![1],
        data: json!({"indexer": "Usenet films", "protocol": "1", "size": "4",
                     "publishedDate": "2026-12-01T00:00:00Z", "releaseSource": "Rss"}),
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    let failed = send(
        &app,
        "DELETE",
        &format!(
            "/api/v3/queue/{tracked_id}?removeFromClient=false&blocklist=true&skipRedownload=true"
        ),
        None,
    )
    .await;
    assert_eq!(failed.status, StatusCode::OK, "{}", failed.body);
    spec.check("delete", "/api/v3/queue/{id}", failed.status, &failed.body);
    let state: String = sqlx::query_scalar("SELECT state FROM tracked_downloads WHERE id = $1")
        .bind(tracked_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "failed");
    let blocked: (String, Option<String>) = sqlx::query_as(
        "SELECT source_title, message FROM movie_blocklist ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        blocked,
        (
            "Possible.Heist.2021.1080p.BluRay.x264-OTHER".to_owned(),
            Some("Manually marked as failed".to_owned())
        )
    );
    let searches = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM commands WHERE name = 'MoviesSearch'")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert_eq!(searches().await, 0, "skipRedownload");
    let gone = send(&app, "DELETE", &format!("/api/v3/queue/{tracked_id}"), None).await;
    assert_eq!(
        gone.status,
        StatusCode::NOT_FOUND,
        "failed, out of the queue"
    );

    // Neither removed nor blocklisted: ignored, with a history row.
    let second = watch_folder
        .path()
        .join("Possible.Heist.2021.720p.BluRay.x264-OTHER");
    std::fs::create_dir(&second).unwrap();
    std::fs::write(second.join("movie.mkv"), b"film").unwrap();
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    let second_id = queue.body["records"][0]["id"].as_i64().unwrap();
    let ignored = send(
        &app,
        "DELETE",
        &format!("/api/v3/queue/{second_id}?removeFromClient=false"),
        None,
    )
    .await;
    assert_eq!(ignored.status, StatusCode::OK, "{}", ignored.body);
    let ignored_event: (String, Value) =
        sqlx::query_as("SELECT event_type::text, data FROM movie_history ORDER BY id DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(ignored_event.0, "downloadIgnored");
    assert_eq!(ignored_event.1["message"], "Manually ignored");
    assert_eq!(ignored_event.1["downloadClientName"], "Film drop");
    let empty = send(&app, "GET", "/api/v3/queue", None).await;
    assert_eq!(empty.body["totalRecords"], 0, "{}", empty.body);

    // A held release grabbed from the queue.
    sqlx::query("UPDATE movie_delay_profiles SET usenet_delay = 60")
        .execute(&pool)
        .await
        .unwrap();
    let held = send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.BluRay.x264-HELD")),
    )
    .await;
    assert_eq!(held.body[0]["temporarilyRejected"], true, "{}", held.body);
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    let pending_id = queue.body["records"][0]["id"].as_i64().unwrap();
    let missing = send(&app, "POST", "/api/v3/queue/grab/12345", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let taken = send(
        &app,
        "POST",
        &format!("/api/v3/queue/grab/{pending_id}"),
        None,
    )
    .await;
    assert_eq!(taken.status, StatusCode::OK, "{}", taken.body);
    spec.check("post", "/api/v3/queue/grab/{id}", taken.status, &taken.body);
    assert!(
        nzb_folder
            .path()
            .join("Possible.Heist.2021.1080p.BluRay.x264-HELD.nzb")
            .exists(),
        "grabbing the pending release writes its NZB to the blackhole folder"
    );
    let held_left: i64 = sqlx::query_scalar("SELECT count(*) FROM movie_pending_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(held_left, 0);

    // That grab marked failed from the history: blocklisted, and the movie
    // searched again (the download client settings' default).
    let grab_id: i32 = sqlx::query_scalar(
        "SELECT id FROM movie_history WHERE event_type = 'grabbed' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let marked = send(
        &app,
        "POST",
        &format!("/api/v3/history/failed/{grab_id}"),
        None,
    )
    .await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);
    spec.check(
        "post",
        "/api/v3/history/failed/{id}",
        marked.status,
        &marked.body,
    );
    assert_eq!(marked.body, json!({}));
    assert_eq!(searches().await, 1);
    let blocked_title: String =
        sqlx::query_scalar("SELECT source_title FROM movie_blocklist ORDER BY id DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(blocked_title, "Possible.Heist.2021.1080p.BluRay.x264-HELD");
    let unknown_row = send(&app, "POST", "/api/v3/history/failed/99999", None).await;
    assert_eq!(unknown_row.status, StatusCode::NOT_FOUND);

    // A held release removed with a blocklist.
    send(
        &app,
        "POST",
        "/api/v3/release/push",
        Some(pushed("Possible.Heist.2021.1080p.BluRay.x264-AGAIN")),
    )
    .await;
    let queue = send(&app, "GET", "/api/v3/queue", None).await;
    let again_id = queue.body["records"][0]["id"].as_i64().unwrap();
    let not_found = send(
        &app,
        "DELETE",
        "/api/v3/queue/bulk",
        Some(json!({"ids": [again_id, 12345]})),
    )
    .await;
    assert_eq!(not_found.status, StatusCode::NOT_FOUND, "nothing removed");
    let removed = send(
        &app,
        "DELETE",
        "/api/v3/queue/bulk?blocklist=true",
        Some(json!({"ids": [again_id]})),
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.body);
    spec.check(
        "delete",
        "/api/v3/queue/bulk",
        removed.status,
        &removed.body,
    );
    let pending_message: Option<String> =
        sqlx::query_scalar("SELECT message FROM movie_blocklist ORDER BY id DESC LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        pending_message.as_deref(),
        Some("Pending release manually blocklisted")
    );
    let bulk_grab = send(
        &app,
        "POST",
        "/api/v3/queue/grab/bulk",
        Some(json!({"ids": [12345]})),
    )
    .await;
    assert_eq!(bulk_grab.status, StatusCode::NOT_FOUND);

    // MoviesSearch: a user's search of the movie, judged and processed.
    let message = denkeeper_server::movie_search::movie_search_commands::movies_search(
        &pool,
        &command("MoviesSearch", json!({"movieIds": [movie_id]})),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        message.starts_with("Completed search for 1 movies."),
        "{message}"
    );

    // MissingMoviesSearch: monitored movies without a file, not queued.
    let message = denkeeper_server::movie_search::movie_search_commands::missing_movies_search(
        &pool,
        &command("MissingMoviesSearch", json!({})),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        message.starts_with("Completed search for 1 movies."),
        "{message}"
    );

    // D186 (20d): a version's own search grabs for it, its history
    // linked; the missing search takes a movie wanted for a version.
    let any_profile: i32 =
        sqlx::query_scalar("SELECT id FROM movie_quality_profiles ORDER BY id LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    let movie = i32::try_from(movie_id).unwrap();
    let version = denkeeper_db::movies::add_movie_version(&pool, movie, "Cut", any_profile, true)
        .await
        .unwrap();
    let grabs_of_version = || {
        let pool = pool.clone();
        async move {
            denkeeper_db::movies::movie_version_history(&pool, version)
                .await
                .unwrap()
                .iter()
                .filter(|row| row.event_type == MovieHistoryEvent::Grabbed)
                .count()
        }
    };
    let main_grabs = || {
        let pool = pool.clone();
        async move {
            denkeeper_db::movies::movie_history_of(&pool, movie, Some(MovieHistoryEvent::Grabbed))
                .await
                .unwrap()
                .len()
        }
    };
    let main_before = main_grabs().await;
    let message = denkeeper_server::movie_search::movie_version_search::movie_versions_search(
        &pool,
        &command("MovieVersionsSearch", json!({"versionIds": [version]})),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        message,
        "Completed search for 1 versions. 1 reports downloaded."
    );
    assert_eq!(grabs_of_version().await, 1);
    assert_eq!(
        main_grabs().await,
        main_before,
        "the main's history unchanged"
    );
    let message = denkeeper_server::movie_search::movie_search_commands::missing_movies_search(
        &pool,
        &command("MissingMoviesSearch", json!({})),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        message.starts_with("Completed search for 1 movies."),
        "{message}"
    );

    // Without a movie, Radarr lists the feeds judged as RSS.
    let feeds = send(&app, "GET", "/api/v3/release", None).await;
    assert_eq!(feeds.status, StatusCode::OK, "{}", feeds.body);
    spec.check("get", "/api/v3/release", feeds.status, &feeds.body);
    let listed = feeds.body.as_array().unwrap();
    assert!(
        !listed.is_empty(),
        "without a movie, the RSS feeds' releases are listed: {}",
        feeds.body
    );
    assert!(
        listed
            .iter()
            .any(|release| release["mappedMovieId"] == movie_id),
        "{}",
        feeds.body
    );
    let last = fake.requests().last().cloned().unwrap();
    assert!(
        last.contains("t=movie") && !last.contains("imdbid"),
        "{last}"
    );

    // RssSync: the shows' feeds (none here) and the movies'.
    let synced = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap()
        .unwrap();
    let found: usize = synced
        .trim_start_matches("RSS Sync Completed. Reports found: ")
        .split(',')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(found >= listed.len(), "{synced}");
    let unknown = send(&app, "GET", "/api/v3/release?movieId=999", None).await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.body["message"], "Movie with ID 999 does not exist");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_held_movie_release_stays_while_its_indexer_fails_and_goes_once_gone(pool: PgPool) {
    // Radarr's `ProcessDecisionInternal`: only an NZB the indexer answers
    // 404 or 410 for rejects the release (`ReleaseUnavailableException`);
    // any other failure skips it, and a held release stays held.
    let tmdb = FakeTmdb::start().await;
    tmdb.serve(&format!("/movie/{MOVIE}"), movie_details());
    let app = app(pool.clone(), Some(tmdb_client(&tmdb)));
    let movies = tempfile::tempdir().unwrap();
    let movies_path = movies.path().display().to_string();
    let root = send(
        &app,
        "POST",
        "/api/v3/rootfolder",
        Some(json!({"path": movies_path})),
    )
    .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let added = send(
        &app,
        "POST",
        "/api/v3/movie",
        Some(
            json!({"tmdbId": MOVIE, "title": "Possible Heist", "qualityProfileId": 4,
                    "rootFolderPath": movies_path, "monitored": true,
                    "minimumAvailability": "announced",
                    "addOptions": {"searchForMovie": false, "monitor": "movieOnly"}}),
        ),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    let fake = FakeIndexer::start().await;
    fake.with(|state| state.caps = MOVIE_CAPS.to_owned());
    let settings = json!({"baseUrl": fake.base_url(), "apiPath": "/api", "apiKey": "movie-key",
                          "categories": [2000]});
    denkeeper_db::indexers::insert_indexer(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::indexers::IndexerDefinition {
            name: "Usenet films".to_owned(),
            implementation: "Newznab".to_owned(),
            config_contract: "NewznabSettings".to_owned(),
            settings: settings.as_object().unwrap().clone(),
            enable_rss: true,
            enable_automatic_search: true,
            enable_interactive_search: true,
            protocol: "usenet".to_owned(),
            priority: 25,
            season_search_maximum_single_episode_age: 0,
            download_client_id: None,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Film drop".to_owned(),
            implementation: "UsenetBlackhole".to_owned(),
            config_contract: "UsenetBlackholeSettings".to_owned(),
            settings: blackhole.as_object().unwrap().clone(),
            enable: true,
            protocol: "usenet".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    // No free space check on the test's disk for a 10 GiB release.
    let mut media = send(&app, "GET", "/api/v3/config/mediamanagement", None)
        .await
        .body;
    media["skipFreeSpaceCheckWhenImporting"] = json!(true);
    let saved = send(&app, "PUT", "/api/v3/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    sqlx::query("UPDATE movie_delay_profiles SET usenet_delay = 60")
        .execute(&pool)
        .await
        .unwrap();
    let title = "Possible.Heist.2021.1080p.BluRay.x264-PUSH";
    let pushed = json!({"title": title,
                        "downloadUrl": format!("{}/download/held.nzb", fake.base_url()),
                        "protocol": "usenet", "publishDate": chrono::Utc::now().to_rfc3339(),
                        "indexer": "Usenet films", "size": 10_737_418_240_i64});
    let held = send(&app, "POST", "/api/v3/release/push", Some(pushed)).await;
    assert_eq!(held.status, StatusCode::OK, "{}", held.body);
    assert_eq!(held.body[0]["temporarilyRejected"], true, "{}", held.body);
    let held_reasons = || async {
        sqlx::query_scalar::<_, String>("SELECT reason FROM movie_pending_releases")
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    assert_eq!(held_reasons().await, ["delay"], "held for the delay");
    let sent = nzb_folder.path().join(format!("{title}.nzb"));

    // Due, but the indexer answers 503: tried, neither grabbed nor held
    // anew, and the held row stays for the next pass.
    sqlx::query("UPDATE movie_delay_profiles SET usenet_delay = 0")
        .execute(&pool)
        .await
        .unwrap();
    fake.with(|state| state.download_status = Some(503));
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 1, grabbed: 0, still pending: 0"),
        "the grab was tried and skipped"
    );
    assert!(!sent.exists(), "nothing reached the client");
    assert_eq!(
        held_reasons().await,
        ["delay"],
        "a failed fetch keeps the release held"
    );
    // Radarr's `DownloadReport` records the failed fetch: the indexer
    // backs off.
    let resting: i64 =
        sqlx::query_scalar("SELECT count(*) FROM indexer_status WHERE disabled_till > now()")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(resting, 1, "the indexer backs off after the 503");
    sqlx::query("DELETE FROM indexer_status")
        .execute(&pool)
        .await
        .unwrap();

    // The indexer no longer has the NZB (404): the held release goes.
    fake.with(|state| state.download_status = None);
    let message = denkeeper_server::search::rss_sync::process_pending_releases(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("Pending releases: 1, grabbed: 0, still pending: 0"),
        "the grab was tried again"
    );
    assert!(!sent.exists(), "nothing reached the client");
    assert!(
        held_reasons().await.is_empty(),
        "a release the indexer no longer has isn't held"
    );
}

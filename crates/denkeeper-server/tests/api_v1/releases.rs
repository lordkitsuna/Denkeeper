//! Releases: searches and their decisions, the grabs and the history,
//! blocklist and queue they fill, held and pushed releases, and parsed
//! titles.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use denkeeper_db::commands::Registry;
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_fakes::webhook::FakeReceiver;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{ARTIST, command};
use denkeeper_test_support::http::{Reply, send};
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;
use tempfile::TempDir;

use crate::{SPEC, app_with_folders, delivered, music_hook, serve_artist};

const MUSIC_CAPS: &str = r#"<caps><limits max="100" default="100"/><searching>
<search available="yes" supportedParams="q"/>
<audio-search available="yes" supportedParams="q,artist,album"/>
</searching><categories><category id="3000" name="Audio"/></categories></caps>"#;

const MUSIC_FEED: &str = r#"<rss version="2.0" xmlns:newznab="http://www.newznab.com/DTD/2010/feeds/attributes/"><channel>
<item><title>Made Up Band - First (2001) [MP3 320]</title><guid>first</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/first.nzb" length="60000" type="application/x-nzb"/>
<newznab:attr name="size" value="60000"/></item>
<item><title>Made Up Band - Second (2005) [FLAC]</title><guid>second</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/second.nzb" length="400000" type="application/x-nzb"/>
<newznab:attr name="size" value="400000"/></item>
<item><title>Other Band - Thing (2010) [FLAC]</title><guid>other</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/other.nzb" length="400000" type="application/x-nzb"/></item>
<item><title>random-garbage</title><guid>garbage</guid>
<pubDate>Sat, 14 Mar 2026 17:10:42 -0400</pubDate>
<enclosure url="http://example.invalid/garbage.nzb" length="1000" type="application/x-nzb"/></item>
</channel></rss>"#;

/// What [`searched_artist`] sets up.
struct Searched {
    server_folders: TestFolders,
    app: Router,
    hook: FakeReceiver,
    /// Serves the artist to the app's MusicBrainz client.
    _musicbrainz: FakeMusicBrainz,
    /// The root folder.
    _music: TempDir,
    artist: i64,
    /// The artist's albums: First, then Second.
    albums: Reply,
    second: i64,
    indexer: FakeIndexer,
    /// Where the indexer serves its NZB files.
    downloads: String,
    /// Second's interactive search.
    found: Reply,
}

/// What the release tests share: the fake MusicBrainz artist added
/// under a music root folder (asking for a missing search) and
/// refreshed, the music's Webhook, a Newznab indexer serving
/// [`MUSIC_FEED`], the free space check off, and Second's interactive
/// search, whose decisions the release cache keeps for grabs.
async fn searched_artist(pool: PgPool) -> Searched {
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
            "addOptions": {"monitor": "all", "searchForMissingAlbums": true},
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
    let second = albums.body[1]["id"].as_i64().unwrap();

    let indexer = FakeIndexer::start().await;
    let downloads = format!("{}/download", indexer.base_url());
    indexer.with(|state| {
        state.caps = MUSIC_CAPS.to_owned();
        state.feed = MUSIC_FEED.replace("http://example.invalid", &downloads);
        for name in ["first.nzb", "second.nzb"] {
            state.files.push((
                name.to_owned(),
                br#"<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file subject="a"/></nzb>"#
                    .to_vec(),
            ));
        }
    });
    let settings = json!({"baseUrl": indexer.base_url(), "apiPath": "/api", "apiKey": "music-key",
                          "categories": [3000]});
    denkeeper_db::indexers::insert_indexer(
        &pool,
        denkeeper_profiles::Library::Music,
        &denkeeper_db::indexers::IndexerDefinition {
            name: "Usenet music".to_owned(),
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
    // Lidarr's `FreeSpaceSpecification` reads the importing switch: with
    // it on, a minimum no disk has rejects nothing.
    let mut media = send(&app, "GET", "/api/v1/config/mediamanagement", None)
        .await
        .body;
    media["skipFreeSpaceCheckWhenImporting"] = json!(true);
    media["minimumFreeSpaceWhenImporting"] = json!(2_000_000_000);
    let saved = send(&app, "PUT", "/api/v1/config/mediamanagement/1", Some(media)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let found = send(
        &app,
        "GET",
        &format!("/api/v1/release?albumId={second}"),
        None,
    )
    .await;
    Searched {
        server_folders,
        app,
        hook,
        _musicbrainz: fake,
        _music: music,
        artist,
        albums,
        second,
        indexer,
        downloads,
        found,
    }
}

/// What [`grab_second`] made.
struct Grab {
    nzb_folder: TempDir,
    watch_folder: TempDir,
    posted: Value,
    grabbed: Reply,
}

/// The music's usenet blackhole and the interactive grab of Second's
/// FLAC release (`best`, from [`searched_artist`]'s search) sent to it.
async fn grab_second(pool: PgPool, app: Router, best: &Value) -> Grab {
    let nzb_folder = tempfile::tempdir().unwrap();
    let watch_folder = tempfile::tempdir().unwrap();
    let blackhole = json!({"nzbFolder": nzb_folder.path().display().to_string(),
                           "watchFolder": watch_folder.path().display().to_string()});
    denkeeper_db::downloads::insert_download_client(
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
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let posted = json!({"guid": "second", "indexerId": best["indexerId"], "title": best["title"]});
    let grabbed = send(&app, "POST", "/api/v1/release", Some(posted.clone())).await;
    Grab {
        nzb_folder,
        watch_folder,
        posted,
        grabbed,
    }
}

/// A tracked grab of the artist's discography, Second then First, on
/// the blackhole [`grab_second`] adds; its tracked download's id.
async fn track_discography(pool: PgPool, artist: i64, second: i64, first: i64) -> i32 {
    let client: i32 = sqlx::query_scalar("SELECT id FROM download_clients LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::downloads::record_music_grab(
        &mut connection,
        &denkeeper_db::downloads::MusicGrab {
            download_client_id: client,
            download_id: "SABnzbd_nzo_1".to_owned(),
            protocol: denkeeper_profiles::DownloadProtocol::Usenet,
            title: "Made Up Band - Discography".to_owned(),
            indexer: "Usenet music".to_owned(),
            artist_id: i32::try_from(artist).unwrap(),
            album_ids: vec![
                i32::try_from(second).unwrap(),
                i32::try_from(first).unwrap(),
            ],
        },
    )
    .await
    .unwrap()
}

/// The music client's poll, with Second's download and an unknown
/// artist's in the blackhole's watch folder.
async fn poll_downloads(pool: PgPool, server_folders: &TestFolders, watch_folder: &TempDir) {
    for name in [
        "Made Up Band - Second (2005) [FLAC]",
        "Nobody Here - Nothing (2010) [FLAC]",
    ] {
        let folder = watch_folder.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("01 - One.flac"), b"audio").unwrap();
    }
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, server_folders)
        .await
        .unwrap();
}

/// What [`music_searches_skip_queued_albums_and_a_failed_grab_searches_again`]
/// changes, without its checks: Second's and the artist's searches
/// (First grabbed) and First's grab marked as failed.
async fn search_and_fail_first(pool: PgPool, app: Router, artist: i64, second: i64) {
    denkeeper_server::music_search::music_search_commands::album_search(
        &pool,
        &command("AlbumSearch", json!({"albumIds": [second]})),
    )
    .await
    .unwrap();
    denkeeper_server::music_search::music_search_commands::artist_search(
        &pool,
        &command("ArtistSearch", json!({"artistId": artist})),
    )
    .await
    .unwrap();
    let grab_id: i32 = sqlx::query_scalar(
        "SELECT id FROM music_history
         WHERE source_title LIKE 'Made Up Band - First%' AND event_type = 'grabbed'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    send(
        &app,
        "POST",
        &format!("/api/v1/history/failed/{grab_id}"),
        None,
    )
    .await;
}

/// An album's interactive search and the RSS feed's decisions, as
/// Lidarr's `/api/v1/release` shows them; the album's files on disk
/// reject its releases.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_albums_releases_and_the_rss_feed_are_decided_as_lidarrs(pool: PgPool) {
    let Searched {
        server_folders: _server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist,
        albums: _,
        second,
        indexer,
        downloads: _,
        found,
    } = searched_artist(pool.clone()).await;
    let spec: &Spec = &SPEC;
    // Lidarr's ArtistScannedHandler: the add asked for a missing search.
    let searches: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'MissingAlbumSearch'")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(searches, [json!({"artistId": artist})]);

    assert_eq!(found.status, StatusCode::OK, "{}", found.body);
    spec.check("get", "/api/v1/release", found.status, &found.body);
    let searches: Vec<String> = indexer
        .requests()
        .into_iter()
        .filter(|query| !query.contains("t=caps"))
        .collect();
    assert!(
        searches[0].starts_with("t=music&cat=3000&extended=1&apikey=music-key&offset=0&limit=100")
            && searches[0].ends_with("&q=&artist=Made%20Up%20Band&album=Second"),
        "{searches:?}"
    );
    let releases = found.body.as_array().unwrap();
    let titles: Vec<&str> = releases
        .iter()
        .map(|r| r["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Made Up Band - Second (2005) [FLAC]",
            "Made Up Band - First (2001) [MP3 320]",
            "Other Band - Thing (2010) [FLAC]",
            "random-garbage",
        ],
        "the artist's releases best first, then the others in order"
    );
    let best = &releases[0];
    assert_eq!(best["approved"], true, "{best}");
    assert_eq!(best["downloadAllowed"], true);
    assert_eq!(best["quality"]["quality"]["name"], "FLAC");
    assert_eq!(best["artistName"], "Made Up Band");
    assert_eq!(best["albumTitle"], "Second");
    assert_eq!(best["releaseWeight"], 0);
    assert_eq!(best["indexer"], "Usenet music");
    assert_eq!(best["protocol"], "usenet");
    assert!(best.get("artistId").is_none(), "only sent with a push");
    assert_eq!(releases[1]["rejected"], true);
    assert_eq!(
        releases[1]["rejections"],
        json!(["Album wasn't requested", "Wrong album"])
    );
    assert_eq!(releases[2]["rejections"], json!(["Unknown Artist"]));
    assert_eq!(releases[2]["downloadAllowed"], false);
    assert_eq!(
        releases[3]["rejections"],
        json!(["Unable to parse release"])
    );
    assert_eq!(releases[3]["quality"]["quality"]["name"], "Unknown");

    // With every track of Second in a FLAC file (19h3), Lidarr's disk
    // specifications read the files: no upgrade.
    let second_tracks: Vec<i32> = sqlx::query_scalar(
        "SELECT t.id FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
         WHERE r.album_id = $1 AND r.monitored",
    )
    .bind(i32::try_from(second).unwrap())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        !second_tracks.is_empty(),
        "the second album has monitored tracks to give files"
    );
    for track in &second_tracks {
        sqlx::query(
            "WITH f AS (
                 INSERT INTO track_files (album_id, path, size, modified, quality_id)
                 VALUES ($1, '/nowhere/' || $2 || '.flac', 1, now(), 6) RETURNING id)
             UPDATE tracks SET track_file_id = (SELECT id FROM f) WHERE id = $2",
        )
        .bind(i32::try_from(second).unwrap())
        .bind(track)
        .execute(&pool)
        .await
        .unwrap();
    }
    let on_disk = send(
        &app,
        "GET",
        &format!("/api/v1/release?albumId={second}"),
        None,
    )
    .await;
    let flac = &on_disk.body[0];
    assert_eq!(flac["title"], "Made Up Band - Second (2005) [FLAC]");
    assert_eq!(flac["approved"], false, "{flac}");
    assert!(
        flac["rejections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason.as_str().unwrap().starts_with("Existing files")),
        "{flac}"
    );
    sqlx::query("DELETE FROM track_files WHERE album_id = $1")
        .bind(i32::try_from(second).unwrap())
        .execute(&pool)
        .await
        .unwrap();

    // Without a search: the RSS feed's decisions, unparsable ones left out.
    let rss = send(&app, "GET", "/api/v1/release", None).await;
    assert_eq!(rss.status, StatusCode::OK, "{}", rss.body);
    spec.check("get", "/api/v1/release", rss.status, &rss.body);
    let last = indexer
        .requests()
        .into_iter()
        .rfind(|query| !query.contains("t=caps"))
        .unwrap();
    assert!(last.starts_with("t=music&cat=3000"), "{last}");
    assert_eq!(rss.body.as_array().unwrap().len(), 3, "{}", rss.body);

    let unknown = send(&app, "GET", "/api/v1/release?albumId=999", None).await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(unknown.body["message"], "Album with ID 999 does not exist");
}

/// Lidarr's interactive grab, sent to the music's blackhole, a tracked
/// grab's albums, the grab in the history and the Webhook.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_music_release_is_grabbed_to_the_blackhole_and_kept_in_the_history(pool: PgPool) {
    let Searched {
        server_folders: _server_folders,
        app,
        hook,
        _musicbrainz,
        _music,
        artist,
        albums,
        second,
        indexer: _indexer,
        downloads: _,
        found,
    } = searched_artist(pool.clone()).await;
    let spec: &Spec = &SPEC;
    let best = &found.body[0];
    // Grabbing: the music's usenet blackhole takes the NZB; a history row
    // per album.
    let Grab {
        nzb_folder,
        watch_folder: _watch_folder,
        posted,
        grabbed,
    } = grab_second(pool.clone(), app.clone(), best).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(grabbed.body, posted, "the request, echoed");
    assert!(
        nzb_folder
            .path()
            .join("Made Up Band - Second (2005) [FLAC].nzb")
            .exists(),
        "the grab writes the release's NZB to the blackhole folder"
    );
    let (event, album, quality, data): (String, Option<i32>, i32, Value) = sqlx::query_as(
        "SELECT event_type::text, album_id, quality_id, data FROM music_history WHERE artist_id = $1",
    )
    .bind(i32::try_from(artist).unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (event.as_str(), album, quality),
        ("grabbed", Some(i32::try_from(second).unwrap()), 6)
    );
    assert_eq!(data["downloadClient"], "UsenetBlackhole");
    assert_eq!(data["releaseSource"], "InteractiveSearch");
    assert_eq!(data["protocol"], "UsenetDownloadProtocol");
    assert_eq!(data["downloadForced"], "False");
    assert_eq!(data["indexerFlags"], "0");
    assert_eq!(data["size"], "400000");
    // An unparsable release has no artist; an unknown artist's has the
    // searched one, as Lidarr's, for a forced grab (here, of a file the
    // indexer doesn't serve).
    let forced = send(
        &app,
        "POST",
        "/api/v1/release",
        Some(json!({"guid": "other", "indexerId": best["indexerId"]})),
    )
    .await;
    assert_eq!(forced.status, StatusCode::CONFLICT, "{}", forced.body);
    let unknown = send(
        &app,
        "POST",
        "/api/v1/release",
        Some(json!({"guid": "garbage", "indexerId": best["indexerId"]})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(
        unknown.body["message"],
        "Unable to find matching artist and albums"
    );
    let expired = send(
        &app,
        "POST",
        "/api/v1/release",
        Some(json!({"guid": "nothing", "indexerId": 1})),
    )
    .await;
    assert_eq!(expired.status, StatusCode::NOT_FOUND);
    let invalid = send(&app, "POST", "/api/v1/release", Some(json!({"guid": ""}))).await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert_eq!(invalid.body[0]["propertyName"], "IndexerId");
    assert_eq!(invalid.body[1]["errorCode"], "NotEmptyValidator");

    // A tracked grab keeps its albums in order (a blackhole gives none).
    let first = albums.body[0]["id"].as_i64().unwrap();
    let tracked = track_discography(pool.clone(), artist, second, first).await;
    let held: Vec<i32> = sqlx::query_scalar(
        "SELECT album_id FROM tracked_download_albums WHERE tracked_download_id = $1 ORDER BY position",
    )
    .bind(tracked)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(held, [second, first].map(|id| i32::try_from(id).unwrap()));

    // The grab in the history, Lidarr's shape.
    let history = send(
        &app,
        "GET",
        "/api/v1/history?includeArtist=true&includeAlbum=true&sortKey=albums.title",
        None,
    )
    .await;
    assert_eq!(history.status, StatusCode::OK, "{}", history.body);
    spec.check("get", "/api/v1/history", history.status, &history.body);
    assert_eq!(history.body["totalRecords"], 1);
    assert_eq!(history.body["sortKey"], "albums.title");
    let row = &history.body["records"][0];
    assert_eq!(row["eventType"], "grabbed");
    assert_eq!(row["albumId"], second);
    assert_eq!(row["trackId"], 0);
    assert_eq!(row["quality"]["quality"]["name"], "FLAC");
    assert_eq!(row["artist"]["id"], artist);
    assert_eq!(row["album"]["title"], "Second");
    assert!(row.get("track").is_none(), "not asked for");
    assert!(row.get("downloadId").is_none(), "a blackhole gives none");
    let failures = send(&app, "GET", "/api/v1/history?eventType=4", None).await;
    assert_eq!(failures.body["totalRecords"], 0);
    let by_quality = send(
        &app,
        "GET",
        &format!("/api/v1/history?quality=6&artistIds={artist}"),
        None,
    )
    .await;
    assert_eq!(by_quality.body["totalRecords"], 1);
    let since = send(
        &app,
        "GET",
        "/api/v1/history/since?date=2020-01-01T00:00:00Z&eventType=grabbed",
        None,
    )
    .await;
    assert_eq!(since.status, StatusCode::OK, "{}", since.body);
    spec.check("get", "/api/v1/history/since", since.status, &since.body);
    assert_eq!(since.body.as_array().unwrap().len(), 1);
    let of_album = send(
        &app,
        "GET",
        &format!("/api/v1/history/artist?artistId={artist}&albumId={second}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/history/artist",
        of_album.status,
        &of_album.body,
    );
    assert_eq!(of_album.body.as_array().unwrap().len(), 1);
    let of_first = send(
        &app,
        "GET",
        &format!(
            "/api/v1/history/artist?artistId={artist}&albumId={}",
            albums.body[0]["id"]
        ),
        None,
    )
    .await;
    assert_eq!(of_first.body, json!([]));
    let no_artist = send(&app, "GET", "/api/v1/history/artist?artistId=999", None).await;
    assert_eq!(no_artist.status, StatusCode::NOT_FOUND);

    // The music's Webhook heard the grabs, Lidarr's release with them.
    let bodies = delivered(&pool, &hook).await;
    let grab = bodies
        .iter()
        .find(|body| body["eventType"] == "Grab")
        .unwrap_or_else(|| panic!("{bodies:?}"));
    assert!(grab["release"]["releaseTitle"].is_string(), "{grab}");
    assert!(!grab["albums"].as_array().unwrap().is_empty(), "{grab}");
}

/// Lidarr's blocklist: paged with each row's artist, removed one at a
/// time or in bulk.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_music_blocklist_is_paged_and_emptied(pool: PgPool) {
    let Searched {
        server_folders: _server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist,
        albums: _,
        second,
        indexer: _indexer,
        downloads: _,
        found: _,
    } = searched_artist(pool.clone()).await;
    let spec: &Spec = &SPEC;
    // The blocklist: paged with each row's artist, removed one at a time
    // or in bulk.
    let mut connection = pool.acquire().await.unwrap();
    let mut blocked = Vec::new();
    for title in [
        "Made Up Band - First (2001) [MP3 320]",
        "Made Up Band - Second (2005) [FLAC]",
    ] {
        blocked.push(
            denkeeper_db::music::NewMusicBlocklist {
                artist_id: i32::try_from(artist).unwrap(),
                album_ids: vec![i32::try_from(second).unwrap()],
                source_title: title.to_owned(),
                quality_id: 6,
                revision_version: 1,
                revision_real: 0,
                revision_is_repack: false,
                published_date: None,
                size: Some(400_000),
                protocol: "usenet".to_owned(),
                indexer: Some("Usenet music".to_owned()),
                indexer_flags: 0,
                message: Some("Download failed".to_owned()),
                torrent_info_hash: None,
            }
            .insert(&mut connection)
            .await
            .unwrap(),
        );
    }
    drop(connection);
    let listed = send(
        &app,
        "GET",
        "/api/v1/blocklist?sortKey=sourceTitle&sortDirection=ascending",
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    spec.check("get", "/api/v1/blocklist", listed.status, &listed.body);
    assert_eq!(listed.body["totalRecords"], 2);
    let first_blocked = &listed.body["records"][0];
    assert_eq!(
        first_blocked["sourceTitle"],
        "Made Up Band - First (2001) [MP3 320]"
    );
    assert_eq!(first_blocked["albumIds"], json!([second]));
    assert_eq!(first_blocked["protocol"], "usenet");
    assert_eq!(first_blocked["artist"]["artistName"], "Made Up Band");
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v1/blocklist/{}", blocked[0]),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK);
    let bulk = send(
        &app,
        "DELETE",
        "/api/v1/blocklist/bulk",
        Some(json!({"ids": [blocked[1], 999]})),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::OK, "{}", bulk.body);
    let emptied = send(&app, "GET", "/api/v1/blocklist", None).await;
    assert_eq!(emptied.body["totalRecords"], 0);
}

/// The music client's poll and Lidarr's queue, after a grab and a
/// tracked one.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_downloads_are_polled_into_lidarrs_queue(pool: PgPool) {
    let Searched {
        server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist,
        albums,
        second,
        indexer: _indexer,
        downloads: _,
        found,
    } = searched_artist(pool.clone()).await;
    let spec: &Spec = &SPEC;
    let best = &found.body[0];
    let Grab {
        nzb_folder: _nzb_folder,
        watch_folder,
        posted: _,
        grabbed: _,
    } = grab_second(pool.clone(), app.clone(), best).await;
    let first = albums.body[0]["id"].as_i64().unwrap();
    track_discography(pool.clone(), artist, second, first).await;

    // The music client's poll: downloads in the watch folder are matched
    // to the artist and its album by their titles.
    poll_downloads(pool.clone(), &server_folders, &watch_folder).await;
    let tracked: Vec<(String, Option<i32>, String)> = sqlx::query_as(
        "SELECT title, artist_id, state FROM tracked_downloads WHERE artist_id IS NOT NULL
            OR title LIKE 'Nobody%' ORDER BY title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let artist_id = i32::try_from(artist).unwrap();
    assert_eq!(
        tracked,
        [
            (
                "Made Up Band - Discography".to_owned(),
                Some(artist_id),
                "downloading".to_owned()
            ),
            (
                "Made Up Band - Second (2005) [FLAC]".to_owned(),
                Some(artist_id),
                "downloading".to_owned()
            ),
            (
                "Nobody Here - Nothing (2010) [FLAC]".to_owned(),
                None,
                "downloading".to_owned()
            ),
        ]
    );
    let polled = denkeeper_db::downloads::music_queue_downloads(&pool)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.view.title.starts_with("Made Up Band - Second"))
        .unwrap();
    assert_eq!(polled.album_ids, [i32::try_from(second).unwrap()]);
    let shows = send(&app, "GET", "/api/v5/queue", None).await;
    assert_eq!(
        shows.body["totalRecords"], 0,
        "the shows' queue has its own"
    );

    // Lidarr's queue: an item per album of a known artist's download; the
    // unknown one only when asked for.
    let queue = send(
        &app,
        "GET",
        "/api/v1/queue?includeArtist=true&includeAlbum=true",
        None,
    )
    .await;
    spec.check("get", "/api/v1/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    assert_eq!(queue.body["sortKey"], "timeleft");
    assert_eq!(queue.body["sortDirection"], "descending");
    let item = &queue.body["records"][0];
    assert_eq!(item["artistId"], artist);
    assert_eq!(item["albumId"], second);
    assert_eq!(item["title"], "Made Up Band - Second (2005) [FLAC]");
    assert_eq!(item["quality"]["quality"]["name"], "FLAC");
    assert_eq!(item["trackedDownloadState"], "downloading");
    assert_eq!(item["trackedDownloadStatus"], "ok");
    assert_eq!(item["artist"]["id"], artist);
    assert_eq!(item["album"]["id"], second);
    assert_eq!(item["downloadForced"], false);
    assert!(
        item["customFormats"].is_array(),
        "the queue item carries its custom formats as a list: {}",
        item
    );
    let bare = send(&app, "GET", "/api/v1/queue", None).await;
    assert!(
        bare.body["records"][0].get("artist").is_none(),
        "{}",
        bare.body
    );
    let all = send(
        &app,
        "GET",
        "/api/v1/queue?includeUnknownArtistItems=true&sortKey=artists.sortName&sortDirection=ascending",
        None,
    )
    .await;
    spec.check("get", "/api/v1/queue", all.status, &all.body);
    assert_eq!(all.body["totalRecords"], 2);
    let titles: Vec<&str> = all.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Made Up Band - Second (2005) [FLAC]",
            "Nobody Here - Nothing (2010) [FLAC]"
        ]
    );
    assert!(
        all.body["records"][1].get("artistId").is_none(),
        "a queue record matching no artist has no artistId: {}",
        all.body
    );
    let filtered = send(
        &app,
        "GET",
        "/api/v1/queue?includeUnknownArtistItems=true&protocol=TorrentDownloadProtocol",
        None,
    )
    .await;
    assert_eq!(
        filtered.body["totalRecords"], 0,
        "the blackhole is usenet's"
    );
    let by_quality = send(&app, "GET", "/api/v1/queue?quality=1", None).await;
    assert_eq!(by_quality.body["totalRecords"], 0);
    let status = send(&app, "GET", "/api/v1/queue/status", None).await;
    spec.check("get", "/api/v1/queue/status", status.status, &status.body);
    assert_eq!(
        (
            &status.body["totalCount"],
            &status.body["count"],
            &status.body["unknownCount"]
        ),
        (&json!(2), &json!(1), &json!(1))
    );
    let details = send(
        &app,
        "GET",
        &format!("/api/v1/queue/details?artistId={artist}"),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v1/queue/details",
        details.status,
        &details.body,
    );
    assert_eq!(details.body.as_array().unwrap().len(), 1);
    assert_eq!(details.body[0]["album"]["id"], second, "albums by default");
    let by_album = send(&app, "GET", "/api/v1/queue/details?albumIds=999", None).await;
    assert_eq!(by_album.body, json!([]));
}

/// The artist's search and Lidarr's search commands against the
/// polled queue, and a grab marked as failed.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_searches_skip_queued_albums_and_a_failed_grab_searches_again(pool: PgPool) {
    let Searched {
        server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist,
        albums,
        second,
        indexer,
        downloads: _,
        found,
    } = searched_artist(pool.clone()).await;
    let best = &found.body[0];
    let Grab {
        nzb_folder: _nzb_folder,
        watch_folder,
        posted: _,
        grabbed: _,
    } = grab_second(pool.clone(), app.clone(), best).await;
    let first = albums.body[0]["id"].as_i64().unwrap();
    track_discography(pool.clone(), artist, second, first).await;
    poll_downloads(pool.clone(), &server_folders, &watch_folder).await;

    // The artist's search: by name alone, both monitored albums wanted;
    // Second's FLAC is already in the queue (Lidarr's QueueSpecification).
    let by_artist = send(
        &app,
        "GET",
        &format!("/api/v1/release?artistId={artist}"),
        None,
    )
    .await;
    assert_eq!(by_artist.status, StatusCode::OK, "{}", by_artist.body);
    let last = indexer
        .requests()
        .into_iter()
        .rfind(|query| !query.contains("t=caps"))
        .unwrap();
    assert!(last.ends_with("&q=&artist=Made%20Up%20Band"), "{last}");
    let approved: Vec<&str> = by_artist
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["approved"] == true)
        .map(|r| r["title"].as_str().unwrap())
        .collect();
    assert_eq!(approved, ["Made Up Band - First (2001) [MP3 320]"]);
    let queued = by_artist
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["title"] == "Made Up Band - Second (2005) [FLAC]")
        .unwrap();
    assert_eq!(
        queued["rejections"],
        json!(["Release in queue already meets cutoff: FLAC v1"]),
        "{queued}"
    );

    // Lidarr's AlbumSearch and ArtistSearch commands: Second's search
    // grabs nothing (queued), the artist's grabs First.
    let searched = denkeeper_server::music_search::music_search_commands::album_search(
        &pool,
        &command("AlbumSearch", json!({"albumIds": [second]})),
    )
    .await
    .unwrap();
    assert_eq!(
        searched.as_deref(),
        Some("Album search completed. 0 reports downloaded.")
    );
    let last_search: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT last_search_time FROM albums WHERE id = $1")
            .bind(i32::try_from(second).unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        last_search.is_some(),
        "the album search records when it ran"
    );
    let searched = denkeeper_server::music_search::music_search_commands::artist_search(
        &pool,
        &command("ArtistSearch", json!({"artistId": artist})),
    )
    .await
    .unwrap();
    assert_eq!(
        searched.as_deref(),
        Some("Artist search completed. 1 reports downloaded.")
    );
    let grabbed: Vec<String> = sqlx::query_scalar(
        "SELECT data->>'releaseSource' FROM music_history
         WHERE source_title LIKE 'Made Up Band - First%' AND event_type = 'grabbed'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(grabbed, ["UserInvokedSearch"]);
    let missing = denkeeper_server::music_search::music_search_commands::album_search(
        &pool,
        &command("AlbumSearch", json!({"albumIds": [999]})),
    )
    .await
    .unwrap_err();
    assert_eq!(missing.message, "Album with ID 999 does not exist");

    // Lidarr's MarkAsFailed for First's grab: the release blocklisted, a
    // downloadFailed row for its album, and an AlbumSearch to replace it.
    let first = albums.body[0]["id"].as_i64().unwrap();
    let grab_id: i32 = sqlx::query_scalar(
        "SELECT id FROM music_history
         WHERE source_title LIKE 'Made Up Band - First%' AND event_type = 'grabbed'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let marked = send(
        &app,
        "POST",
        &format!("/api/v1/history/failed/{grab_id}"),
        None,
    )
    .await;
    assert_eq!(marked.status, StatusCode::OK, "{}", marked.body);
    assert_eq!(marked.body, json!({}));
    let blocked: (Vec<i32>, String, Option<String>) = sqlx::query_as(
        "SELECT album_ids, protocol, message FROM music_blocklist
         WHERE source_title LIKE 'Made Up Band - First%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        blocked,
        (
            vec![i32::try_from(first).unwrap()],
            "usenet".to_owned(),
            Some("Manually marked as failed".to_owned())
        )
    );
    let failed_rows: Vec<(Option<i32>, String)> = sqlx::query_as(
        "SELECT album_id, data->>'message' FROM music_history WHERE event_type = 'downloadFailed'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        failed_rows,
        [(
            Some(i32::try_from(first).unwrap()),
            "Manually marked as failed".to_owned()
        )]
    );
    let redownload: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'AlbumSearch' ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(redownload.len(), 1);
    assert_eq!(redownload[0]["albumIds"], json!([first]));
    let gone = send(&app, "POST", "/api/v1/history/failed/999999", None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

/// Queue removal, then releases held by a delay (searched, from the
/// RSS feed) and the missing search, each from the state the one
/// before leaves.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn music_queue_items_are_removed_and_releases_held_until_grabbed(pool: PgPool) {
    let Searched {
        server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist,
        albums,
        second,
        indexer: _indexer,
        downloads: _,
        found,
    } = searched_artist(pool.clone()).await;
    let spec: &Spec = &SPEC;
    let best = &found.body[0];
    let Grab {
        nzb_folder: _nzb_folder,
        watch_folder,
        posted: _,
        grabbed: _,
    } = grab_second(pool.clone(), app.clone(), best).await;
    let first = albums.body[0]["id"].as_i64().unwrap();
    track_discography(pool.clone(), artist, second, first).await;
    poll_downloads(pool.clone(), &server_folders, &watch_folder).await;
    search_and_fail_first(pool.clone(), app.clone(), artist, second).await;

    // Queue removal: ignoring Second's download (not from the client),
    // removing the unknown one from the client; unknown ids are a 404
    // alone and skipped in bulk; there are no pending releases to grab.
    let all = send(
        &app,
        "GET",
        "/api/v1/queue?includeUnknownArtistItems=true",
        None,
    )
    .await;
    let id_of = |prefix: &str| {
        all.body["records"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["title"].as_str().unwrap().starts_with(prefix))
            .unwrap()["id"]
            .as_i64()
            .unwrap()
    };
    let (second_item, unknown_item) = (id_of("Made Up Band - Second"), id_of("Nobody Here"));
    let ignored = send(
        &app,
        "DELETE",
        &format!("/api/v1/queue/{second_item}?removeFromClient=false"),
        None,
    )
    .await;
    assert_eq!(ignored.status, StatusCode::OK, "{}", ignored.body);
    let ignored_rows: Vec<(Option<i32>, String)> = sqlx::query_as(
        "SELECT album_id, data->>'message' FROM music_history WHERE event_type = 'downloadIgnored'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        ignored_rows,
        [(
            Some(i32::try_from(second).unwrap()),
            "Manually ignored".to_owned()
        )]
    );
    assert!(
        watch_folder
            .path()
            .join("Made Up Band - Second (2005) [FLAC]")
            .exists(),
        "left in the client"
    );
    let removed = send(
        &app,
        "DELETE",
        "/api/v1/queue/bulk",
        Some(json!({"ids": [unknown_item, 12345]})),
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.body);
    assert_eq!(removed.body, json!({}));
    assert!(
        !watch_folder
            .path()
            .join("Nobody Here - Nothing (2010) [FLAC]")
            .exists(),
        "removed from the client"
    );
    let left = send(
        &app,
        "GET",
        "/api/v1/queue?includeUnknownArtistItems=true",
        None,
    )
    .await;
    assert_eq!(left.body["totalRecords"], 0, "{}", left.body);
    let missing = send(&app, "DELETE", "/api/v1/queue/12345", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let no_pending = send(&app, "POST", "/api/v1/queue/grab/12345", None).await;
    assert_eq!(no_pending.status, StatusCode::NOT_FOUND);
    let none = send(
        &app,
        "POST",
        "/api/v1/queue/grab/bulk",
        Some(json!({"ids": []})),
    )
    .await;
    assert_eq!(none.body, json!({}));

    // Pending releases: a long usenet delay (the release is months old)
    // holds Second's release back in an automatic search (a user's passes
    // it), as Lidarr's PendingReleaseService; shown in the queue as
    // `delay`.
    let automatic = || {
        let mut automatic = command("AlbumSearch", json!({"albumIds": [second]}));
        automatic.trigger = denkeeper_db::commands::Trigger::Unspecified;
        automatic
    };
    sqlx::query(
        "UPDATE music_delay_profiles SET usenet_delay = 1000000, bypass_if_highest_quality = false",
    )
    .execute(&pool)
    .await
    .unwrap();
    let held =
        denkeeper_server::music_search::music_search_commands::album_search(&pool, &automatic())
            .await
            .unwrap();
    assert_eq!(
        held.as_deref(),
        Some("Album search completed. 0 reports downloaded.")
    );
    let pending: Vec<(String, Vec<i32>, String)> =
        sqlx::query_as("SELECT reason, album_ids, release_source FROM music_pending_releases")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        pending,
        [(
            "delay".to_owned(),
            vec![i32::try_from(second).unwrap()],
            "Search".to_owned()
        )]
    );
    let queue = send(&app, "GET", "/api/v1/queue", None).await;
    spec.check("get", "/api/v1/queue", queue.status, &queue.body);
    assert_eq!(queue.body["totalRecords"], 1, "{}", queue.body);
    let item = &queue.body["records"][0];
    assert_eq!(item["status"], "delay");
    assert_eq!(item["albumId"], second);
    assert_eq!(item["title"], "Made Up Band - Second (2005) [FLAC]");
    assert!(item.get("trackedDownloadState").is_none(), "{item}");
    assert!(item.get("downloadId").is_none(), "{item}");
    assert!(
        item["estimatedCompletionTime"].is_string(),
        "a delayed release shows when it will be grabbed: {}",
        item
    );
    let status = send(&app, "GET", "/api/v1/queue/status", None).await;
    assert_eq!(
        (&status.body["totalCount"], &status.body["count"]),
        (&json!(1), &json!(1))
    );
    // Holding it again keeps one row.
    denkeeper_server::music_search::music_search_commands::album_search(&pool, &automatic())
        .await
        .unwrap();
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM music_pending_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    // Grabbed from the queue: sent to the client, no longer held.
    let pending_id = item["id"].as_i64().unwrap();
    let grabbed = send(
        &app,
        "POST",
        &format!("/api/v1/queue/grab/{pending_id}"),
        None,
    )
    .await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM music_pending_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    let sources: Vec<String> = sqlx::query_scalar(
        "SELECT data->>'releaseSource' FROM music_history
         WHERE source_title LIKE 'Made Up Band - Second%' AND event_type = 'grabbed'
         ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(sources.last().map(String::as_str), Some("Search"));
    // Held again and removed with a blocklist.
    denkeeper_server::music_search::music_search_commands::album_search(&pool, &automatic())
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v1/queue", None).await;
    let pending_id = queue.body["records"][0]["id"].as_i64().unwrap();
    let removed = send(
        &app,
        "DELETE",
        &format!("/api/v1/queue/{pending_id}?blocklist=true"),
        None,
    )
    .await;
    assert_eq!(removed.status, StatusCode::OK, "{}", removed.body);
    let message: String = sqlx::query_scalar(
        "SELECT message FROM music_blocklist WHERE source_title LIKE 'Made Up Band - Second%'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(message, "Pending release manually blocklisted");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM music_pending_releases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    sqlx::query("UPDATE music_delay_profiles SET usenet_delay = 0")
        .execute(&pool)
        .await
        .unwrap();

    // RSS sync (Lidarr's RssSyncService): with the blocklist cleared and a
    // long delay, the feed's First is held (Second's recent grab meets the
    // cutoff: Lidarr's HistorySpecification); once First's album is
    // unmonitored, the next sync drops it (RemoveRejected).
    sqlx::query("DELETE FROM music_blocklist")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE music_delay_profiles SET usenet_delay = 1000000")
        .execute(&pool)
        .await
        .unwrap();
    let synced = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(
        synced
            .as_deref()
            .unwrap()
            .ends_with("Reports grabbed: 0, Reports pending: 1"),
        "{synced:?}"
    );
    let held: Vec<(Vec<i32>, String, String)> = sqlx::query_as(
        "SELECT album_ids, reason, release_source FROM music_pending_releases ORDER BY title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        held,
        [(
            vec![i32::try_from(first).unwrap()],
            "delay".to_owned(),
            "Rss".to_owned()
        )]
    );
    sqlx::query("UPDATE albums SET monitored = false WHERE id = $1")
        .bind(i32::try_from(first).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    let held: Vec<Vec<i32>> =
        sqlx::query_scalar("SELECT album_ids FROM music_pending_releases ORDER BY title")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(held.is_empty(), "{held:?}");
    sqlx::query("UPDATE albums SET monitored = true WHERE id = $1")
        .bind(i32::try_from(first).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE music_delay_profiles SET usenet_delay = 0")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM music_pending_releases")
        .execute(&pool)
        .await
        .unwrap();

    // Lidarr's MissingAlbumSearch: with the queue cleared, every missing
    // album of the artist is searched, least recently searched first;
    // what it grabs is queued, so a second run searches none.
    sqlx::query("DELETE FROM tracked_downloads")
        .execute(&pool)
        .await
        .unwrap();
    let wanted: Vec<i32> = sqlx::query_scalar(
        "SELECT al.id FROM albums al WHERE al.monitored AND al.release_date <= current_date ORDER BY al.id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let before = chrono::Utc::now();
    let searched = denkeeper_server::music_search::music_search_commands::missing_album_search(
        &pool,
        &command("MissingAlbumSearch", json!({"artistId": artist})),
    )
    .await
    .unwrap();
    let message = searched.unwrap();
    assert!(
        message.starts_with(&format!("Completed search for {} albums. ", wanted.len())),
        "{message}"
    );
    let stale: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM albums WHERE id = ANY($1) AND last_search_time < $2",
    )
    .bind(&wanted)
    .bind(before)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stale, 0);
    assert_eq!(
        message,
        format!(
            "Completed search for {n} albums. {n} reports downloaded.",
            n = wanted.len()
        )
    );
    // The blackhole's grabs reach the queue once its watch folder is
    // polled; queued albums aren't searched again.
    for name in [
        "Made Up Band - First (2001) [MP3 320]",
        "Made Up Band - Second (2005) [FLAC]",
    ] {
        let folder = watch_folder.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("01 - One.flac"), b"audio").unwrap();
    }
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let again = denkeeper_server::music_search::music_search_commands::missing_album_search(
        &pool,
        &command("MissingAlbumSearch", json!({})),
    )
    .await
    .unwrap();
    assert_eq!(
        again.as_deref(),
        Some("Completed search for 0 albums. 0 reports downloaded.")
    );
}

/// Lidarr's pushed releases: judged as RSS, held by the delay, and
/// waiting while their indexer backs off.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn pushed_music_releases_are_judged_as_rss(pool: PgPool) {
    let Searched {
        server_folders: _server_folders,
        app,
        hook: _hook,
        _musicbrainz,
        _music,
        artist: _,
        albums,
        second: _,
        indexer: _indexer,
        downloads,
        found,
    } = searched_artist(pool.clone()).await;
    let spec: &Spec = &SPEC;
    let best = &found.body[0];
    let Grab {
        nzb_folder: _nzb_folder,
        watch_folder: _watch_folder,
        posted: _,
        grabbed: _,
    } = grab_second(pool.clone(), app.clone(), best).await;
    let first = albums.body[0]["id"].as_i64().unwrap();

    // Pushed releases (Lidarr's ReleasePushController): judged as RSS,
    // held by the delay; a title that doesn't parse is a 400.
    let invalid = send(
        &app,
        "POST",
        "/api/v1/release/push",
        Some(json!({"protocol": "usenet"})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    sqlx::query("UPDATE music_delay_profiles SET usenet_delay = 1000000")
        .execute(&pool)
        .await
        .unwrap();
    let pushed = |title: &str| {
        json!({"title": title, "downloadUrl": format!("{downloads}/first.nzb"),
               "protocol": "UsenetDownloadProtocol",
               "publishDate": chrono::Utc::now().to_rfc3339(),
               "indexer": "usenet MUSIC", "size": 50_000})
    };
    let held = send(
        &app,
        "POST",
        "/api/v1/release/push",
        Some(pushed("Made Up Band - First (2001) [MP3 320]")),
    )
    .await;
    assert_eq!(held.status, StatusCode::OK, "{}", held.body);
    spec.check("post", "/api/v1/release/push", held.status, &held.body);
    assert_eq!(held.body["temporarilyRejected"], true, "{}", held.body);
    assert_eq!(
        held.body["indexerId"], best["indexerId"],
        "resolved by name"
    );
    assert_eq!(held.body["protocol"], "usenet");
    let pending: Vec<(Vec<i32>, String, String)> =
        sqlx::query_as("SELECT album_ids, reason, release_source FROM music_pending_releases")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        pending,
        [(
            vec![i32::try_from(first).unwrap()],
            "delay".to_owned(),
            "ReleasePush".to_owned()
        )]
    );
    let garbage = send(
        &app,
        "POST",
        "/api/v1/release/push",
        Some(pushed("random-garbage")),
    )
    .await;
    assert_eq!(garbage.status, StatusCode::BAD_REQUEST, "{}", garbage.body);
    assert_eq!(garbage.body[0]["errorMessage"], "Unable to parse");
    sqlx::query("UPDATE music_delay_profiles SET usenet_delay = 0")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM music_pending_releases")
        .execute(&pool)
        .await
        .unwrap();
    // Lidarr's BlockedIndexerSpecification: a push from the indexer while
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
        "/api/v1/release/push",
        Some(pushed("Made Up Band - First (2001) [MP3 320]")),
    )
    .await;
    assert_eq!(blocked.status, StatusCode::OK, "{}", blocked.body);
    let message = "Indexer Usenet music is blocked till 1/1/2099 12:00:00 PM due to failures, \
                   cannot grab release.";
    assert!(
        blocked.body["rejections"]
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
    sqlx::query("DELETE FROM music_pending_releases")
        .execute(&pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn release_titles_are_parsed_as_lidarrs(pool: PgPool) {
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
    // A format the title matches, scored 25 by the artist's profile.
    let format = send(
        &app,
        "POST",
        "/api/v1/customformat",
        Some(json!({"name": "Lossless", "includeCustomFormatWhenRenaming": false,
                    "specifications": [{"name": "flac", "implementation": "ReleaseTitleSpecification",
                                        "negate": false, "required": true,
                                        "fields": [{"name": "value", "value": "FLAC"}]}]})),
    )
    .await;
    assert_eq!(format.status, StatusCode::CREATED, "{}", format.body);
    let mut profile = send(
        &app,
        "GET",
        &format!("/api/v1/qualityprofile/{quality}"),
        None,
    )
    .await
    .body;
    for item in profile["formatItems"].as_array_mut().unwrap() {
        if item["format"] == format.body["id"] {
            item["score"] = json!(25);
        }
    }
    let saved = send(
        &app,
        "PUT",
        &format!("/api/v1/qualityprofile/{quality}"),
        Some(profile),
    )
    .await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);

    let parsed = send(
        &app,
        "GET",
        "/api/v1/parse?title=Made%20Up%20Band%20-%20Second%20(2005)%20%5BFLAC%5D",
        None,
    )
    .await;
    spec.check("get", "/api/v1/parse", parsed.status, &parsed.body);
    assert_eq!(parsed.body["title"], "Made Up Band - Second (2005) [FLAC]");
    let info = &parsed.body["parsedAlbumInfo"];
    assert_eq!(info["artistName"], "Made Up Band");
    assert_eq!(info["albumTitle"], "Second");
    assert_eq!(info["releaseDate"], "2005");
    assert_eq!(info["quality"]["quality"]["name"], "FLAC");
    assert_eq!(parsed.body["artist"]["id"], artist);
    let albums: Vec<&str> = parsed.body["albums"]
        .as_array()
        .unwrap()
        .iter()
        .map(|album| album["title"].as_str().unwrap())
        .collect();
    assert_eq!(albums, ["Second"]);
    assert_eq!(
        parsed.body["customFormats"],
        json!([{"id": format.body["id"], "name": "Lossless"}])
    );
    assert_eq!(parsed.body["customFormatScore"], 25);

    // An artist not in the library: the parse and formats, nothing mapped.
    let other = send(
        &app,
        "GET",
        "/api/v1/parse?title=Someone%20Else%20-%20Album%20(2001)%20%5BFLAC%5D",
        None,
    )
    .await;
    spec.check("get", "/api/v1/parse", other.status, &other.body);
    assert!(
        other.body.get("artist").is_none(),
        "a title naming no artist in the library parses without one: {}",
        other.body
    );
    assert_eq!(other.body["albums"], json!([]));
    assert_eq!(other.body["parsedAlbumInfo"]["artistName"], "Someone Else");
    assert_eq!(other.body["customFormatScore"], 0);
    assert_eq!(other.body["customFormats"][0]["name"], "Lossless");

    let unparsed = send(&app, "GET", "/api/v1/parse?title=nothing", None).await;
    assert_eq!(unparsed.body, json!({"id": 0, "title": "nothing"}));
    let blank = send(&app, "GET", "/api/v1/parse?title=%20", None).await;
    assert_eq!(blank.status, StatusCode::OK);
    assert_eq!(blank.body, Value::Null);
}

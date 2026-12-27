//! Searches, the RSS sync and grabs.

use axum::http::StatusCode;
use denkeeper_db::history::HistoryEventType;
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{SHOW, command};
use denkeeper_test_support::http::Reply;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::SPEC;
use crate::common::{
    app, app_with_folders, automatic_setup, episode_id, group_format, library_with_show,
    magnet_item, send, torznab_feed, torznab_indexer, torznab_item, torznab_sized,
    transmission_client,
};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn interactive_search_matches_and_judges_releases(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let fake = FakeIndexer::start().await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            torznab_item("wanted", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 50),
            torznab_item("other", "Possible.Agents.S01E02.1080p.WEB-DL-GRP", 50),
            torznab_item("stranger", "Unknown.Show.S01E03.720p.HDTV-GRP", 50),
            torznab_item("lonely", "Possible.Agents.S01E03.1080p.WEB-DL-LONE", 0),
            torznab_item("noise", "[nothing]", 5),
            torznab_item("uhd", "Possible.Agents.S01E03.2160p.WEB-DL-GRP", 50),
            torznab_sized(
                "tiny",
                "Possible.Agents.S01E03.720p.HDTV.x264-TINY",
                50,
                1000,
            ),
        ]);
    });
    let created = send(
        &app,
        "POST",
        "/api/v5/indexer?skipTesting=true",
        Some(torznab_indexer(&fake.base_url())),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let indexer = created.body["id"].as_i64().unwrap();

    let missing = send(&app, "GET", "/api/v5/release?seriesId=1", None).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);

    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    spec.check("get", "/api/v5/release", reply.status, &reply.body);
    let releases = reply.body.as_array().unwrap();
    assert_eq!(releases.len(), 7, "{}", reply.body);
    let by_guid = |guid: &str| {
        releases
            .iter()
            .find(|r| r["release"]["guid"] == guid)
            .unwrap()
    };
    let reasons = |guid: &str| -> Vec<String> {
        by_guid(guid)["decision"]["rejections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["reason"].as_str().unwrap().to_owned())
            .collect()
    };

    // Upstream's order: the series' releases by the profile's quality order
    // (an earlier episode first among equals), then what matched no series.
    let order: Vec<&str> = releases
        .iter()
        .map(|r| r["release"]["guid"].as_str().unwrap())
        .collect();
    assert_eq!(
        order,
        [
            "uhd", "other", "lonely", "wanted", "tiny", "stranger", "noise"
        ]
    );
    let wanted = by_guid("wanted");
    assert_eq!(wanted["decision"]["approved"], true);
    assert_eq!(wanted["mappedSeriesId"], show.series);
    assert_eq!(wanted["mappedEpisodeNumbers"], json!([3]));
    assert_eq!(wanted["mappedSeasonNumber"], 1);
    assert_eq!(wanted["episodeRequested"], true);
    assert_eq!(wanted["release"]["indexerId"], indexer);
    assert_eq!(wanted["release"]["indexer"], "Jackett tracker");
    assert_eq!(wanted["release"]["seeders"], 50);
    assert_eq!(wanted["release"]["leechers"], 2);
    assert_eq!(
        wanted["parsedInfo"]["quality"]["quality"]["name"],
        "HDTV-720p"
    );
    assert_eq!(wanted["releaseWeight"], 3);
    assert_eq!(
        wanted["qualityWeight"], 601,
        "HDTV-720p is the profile's 7th entry"
    );

    // The "Any" profile wants neither 2160p nor a 1000-byte episode.
    assert_eq!(reasons("uhd"), ["qualityNotWanted"]);
    assert_eq!(
        by_guid("tiny")["decision"]["rejections"][0]["message"],
        "1000.0 B is smaller than minimum allowed 66.0 MB (for 22min)"
    );

    // Sonarr's `EpisodeRequestedSpecification` and
    // `SingleEpisodeSearchMatchSpecification` both turn it down.
    assert_eq!(
        reasons("other"),
        ["wrongEpisode", "wrongEpisode"],
        "S01E02 in the search for S01E03"
    );
    assert_eq!(
        by_guid("other")["downloadAllowed"],
        true,
        "mapped, just not asked for"
    );
    assert_eq!(reasons("stranger"), ["unknownSeries"]);
    assert_eq!(reasons("lonely"), ["minimumSeeders"]);
    assert_eq!(
        by_guid("lonely")["decision"]["rejections"][0]["message"],
        "Not enough seeders: 0. Minimum seeders: 1"
    );
    assert_eq!(reasons("noise"), ["unableToParse"]);
    assert!(
        by_guid("noise").get("parsedInfo").is_none(),
        "an unparsable release carries no parsed info: {}",
        by_guid("noise")
    );

    // The indexer was asked by the series' TMDB id and the episode's numbers.
    let searches: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|q| q.contains("t=tvsearch"))
        .collect();
    assert!(
        searches[0].contains(&format!("tmdbid={SHOW}")) && searches[0].contains("season=1&ep=3"),
        "{searches:?}"
    );

    // A season search asks for the season; releases from it are requested.
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?seriesId={}&seasonNumber=1", show.series),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let releases = reply.body.as_array().unwrap();
    let other = releases
        .iter()
        .find(|r| r["release"]["guid"] == "other")
        .unwrap();
    assert_eq!(
        other["decision"]["approved"], true,
        "S01E02 is in season 1: {other}"
    );
    let last = fake
        .requests()
        .into_iter()
        .rfind(|q| q.contains("t=tvsearch"))
        .unwrap();
    assert!(last.contains("season=1") && !last.contains("ep="), "{last}");

    // A file on disk meets the profile's cutoff (upgrades off: the first
    // allowed quality, SDTV).
    let mut connection = pool.acquire().await.unwrap();
    let file = denkeeper_db::library::NewEpisodeFile {
        series_id: show.series,
        relative_path: "Season 01/E03.mkv".to_owned(),
        size: 1 << 30,
        scene_name: None,
        release_group: None,
        quality: json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}),
    };
    denkeeper_db::library::insert_episode_file(
        &mut connection,
        &file,
        &[denkeeper_db::library::Coverage {
            episode_id: i32::try_from(episode).unwrap(),
            part: 0,
        }],
    )
    .await
    .unwrap();
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    let releases = reply.body.as_array().unwrap();
    let wanted = releases
        .iter()
        .find(|r| r["release"]["guid"] == "wanted")
        .unwrap();
    assert_eq!(
        wanted["decision"]["rejections"][0]["message"], "Existing file meets cutoff: SDTV",
        "{wanted}"
    );
    let other = releases
        .iter()
        .find(|r| r["release"]["guid"] == "lonely")
        .unwrap();
    let reasons: Vec<&str> = other["decision"]["rejections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["reason"].as_str().unwrap())
        .collect();
    assert_eq!(
        reasons,
        ["qualityUpgradesDisabled", "diskCutoffMet", "minimumSeeders"]
    );
}

const TORRENT: &[u8] =
    b"d8:announce5:dummy4:infod6:lengthi1e4:name5:a.mkv12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn grabbing_sends_to_the_client_and_records_the_grab(pool: PgPool) {
    let server_folders = TestFolders::new();
    let spec: &Spec = &SPEC;
    let show = library_with_show(&pool).await;
    let app = app_with_folders(pool.clone(), None, &server_folders);
    let transmission = FakeTransmission::start().await;
    let fake = FakeIndexer::start().await;
    let magnet = "magnet:?xt=urn:btih:9fb267cff5ae5603f07a347676ec3bf3e35f75e1&dn=x";
    let file_item = format!(
        r#"<item><title>Possible.Agents.S01E03.720p.HDTV.x264-GRP</title><guid>file</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{}/download/a.torrent" length="1000" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="9"/></item>"#,
        fake.base_url()
    );
    let magnet_item = format!(
        r#"<item><title>Possible Agents Double Pack 1080p</title><guid>magnet</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{magnet_xml}" length="1000" type="application/x-bittorrent;x-scheme-handler/magnet"/>
<torznab:attr name="magneturl" value="{magnet_xml}"/><torznab:attr name="seeders" value="9"/></item>"#,
        magnet_xml = magnet.replace('&', "&amp;")
    );
    fake.with(|state| {
        state.feed = torznab_feed(&[file_item, magnet_item]);
        state.files = vec![("a.torrent".to_owned(), TORRENT.to_vec())];
    });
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
    let indexer = indexer.body["id"].as_i64().unwrap();

    // Grabbing needs a search first; the request itself is validated.
    let invalid = send(
        &app,
        "POST",
        "/api/v5/release",
        Some(json!({"guid": "", "indexerId": 0})),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let names: Vec<&str> = invalid
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Guid", "IndexerId"]);
    let unknown = send(
        &app,
        "POST",
        "/api/v5/release",
        Some(json!({"guid": "file", "indexerId": indexer})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(
        unknown.body["message"],
        "Couldn't find requested release in cache, try searching again"
    );

    let episode = episode_id(&app, show.series, 1, 3).await;
    let search = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);

    // The torrent file: fetched from the indexer, sent to Transmission.
    let body = json!({"guid": "file", "indexerId": indexer, "searchInfo": {"episodeId": episode}});
    let grabbed = send(&app, "POST", "/api/v5/release", Some(body.clone())).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    spec.check("post", "/api/v5/release", grabbed.status, &grabbed.body);
    assert_eq!(grabbed.body, body, "the request echoed");
    let added = transmission.calls("torrent-add");
    assert_eq!(added.len(), 1, "{added:?}");
    assert!(
        added[0]["metainfo"]
            .as_str()
            .is_some_and(|data| !data.is_empty()),
        "{added:?}"
    );
    assert_eq!(added[0]["labels"], json!(["tv-sonarr"]));
    let hash = denkeeper_download::info_hash_from_torrent(TORRENT).unwrap();

    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    spec.check("get", "/api/v5/queue", queue.status, &queue.body);
    let item = &queue.body["records"][0];
    assert_eq!(item["downloadId"], hash.as_str(), "{}", queue.body);
    assert_eq!(item["indexer"], "Jackett tracker");
    assert!(item.get("added").is_some(), "grab time recorded: {item}");
    assert_eq!(item["seriesId"], show.series);
    assert_eq!(item["episodeIds"], json!([episode]));

    let history = send(
        &app,
        "GET",
        "/api/v5/history?includeSubresources=episode",
        None,
    )
    .await;
    assert_eq!(history.status, StatusCode::OK, "{}", history.body);
    spec.check("get", "/api/v5/history", history.status, &history.body);
    assert_eq!(history.body["totalRecords"], 1);
    let row = &history.body["records"][0];
    assert_eq!(row["eventType"], "grabbed");
    assert_eq!(row["downloadId"], hash.as_str());
    assert_eq!(row["data"]["guid"], "file");
    assert_eq!(row["data"]["indexer"], "Jackett tracker");
    assert_eq!(row["data"]["downloadClientName"], "Transmission");
    assert_eq!(row["episode"]["id"], episode);
    assert_eq!(row["quality"]["quality"]["name"], "HDTV-720p");

    // The magnet, declared by the user to hold S01E01 and S01E02 (D14), at
    // the quality and languages they say (upstream's override).
    let first = episode_id(&app, show.series, 1, 1).await;
    let second = episode_id(&app, show.series, 1, 2).await;
    let body = json!({"guid": "magnet", "indexerId": indexer,
                      "override": {"seriesId": show.series, "episodeIds": [first, second],
                                   "quality": {"quality": {"id": 9},
                                               "revision": {"version": 2, "real": 0}},
                                   "languages": [{"id": 2}]}});
    let grabbed = send(&app, "POST", "/api/v5/release", Some(body)).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    let added = transmission.calls("torrent-add");
    assert_eq!(added[1]["filename"], magnet, "{added:?}");
    let series_history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/series?seriesId={}&eventType=grabbed",
            show.series
        ),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/history/series",
        series_history.status,
        &series_history.body,
    );
    let declared: Vec<&Value> = series_history
        .body
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["data"]["guid"] == "magnet")
        .collect();
    assert_eq!(declared.len(), 2, "a row per declared episode");
    assert!(
        declared.iter().all(|row| row["data"]["declared"] == "true"),
        "each declared episode's row is marked declared: {:?}",
        declared
    );
    for row in &declared {
        assert_eq!(
            row["quality"]["quality"]["name"], "HDTV-1080p",
            "the override's quality: {row}"
        );
        assert_eq!(
            row["quality"]["revision"]["version"], 2,
            "the override's revision: {row}"
        );
        assert_eq!(
            row["languages"],
            json!([{"id": 2, "name": "French"}]),
            "the override's languages: {row}"
        );
    }
    let episode_history = send(
        &app,
        "GET",
        &format!(
            "/api/v5/history/episode?episodeId={second}&eventType=grabbed&includeSubresources=series"
        ),
        None,
    )
    .await;
    spec.check(
        "get",
        "/api/v5/history/episode",
        episode_history.status,
        &episode_history.body,
    );
    let rows = episode_history.body.as_array().unwrap();
    assert_eq!(rows.len(), 1, "{}", episode_history.body);
    assert_eq!(rows[0]["episodeId"], second);
    assert_eq!(rows[0]["data"]["guid"], "magnet");
    assert_eq!(rows[0]["series"]["id"], show.series);
    let no_episode = send(
        &app,
        "GET",
        "/api/v5/history/episode?episodeId=999999",
        None,
    )
    .await;
    assert_eq!(no_episode.status, StatusCode::NOT_FOUND);
    let since = send(
        &app,
        "GET",
        "/api/v5/history/since?date=2000-01-01T00:00:00Z",
        None,
    )
    .await;
    spec.check("get", "/api/v5/history/since", since.status, &since.body);
    assert_eq!(since.body.as_array().unwrap().len(), 3);

    // The client lists the magnet under another name; the grab's declared
    // episodes stay.
    transmission.with(|fake| {
        fake.torrents = vec![json!({
            "hashString": "9fb267cff5ae5603f07a347676ec3bf3e35f75e1",
            "name": "Some.Other.Name",
            "downloadDir": "/downloads",
            "totalSize": 1000,
            "leftUntilDone": 500,
            "status": 4,
            "labels": ["tv-sonarr"],
            "eta": 60,
        })];
    });
    denkeeper_server::downloads::monitor::refresh_monitored_downloads(&pool, &server_folders)
        .await
        .unwrap();
    let queue = send(&app, "GET", "/api/v5/queue", None).await;
    let magnet_item = queue.body["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["downloadId"] == "9FB267CFF5AE5603F07A347676EC3BF3E35F75E1")
        .unwrap()
        .clone();
    assert_eq!(
        magnet_item["episodeIds"],
        json!([first, second]),
        "{magnet_item}"
    );
    assert_eq!(magnet_item["title"], "Some.Other.Name");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn rss_sync_grabs_the_best_release_per_episode_once(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 1),
            magnet_item("web", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 2),
            magnet_item("sd", "Possible.Agents.S01E02.HDTV.x264-GRP", 3),
            magnet_item("uhd", "Possible.Agents.S01E02.2160p.WEB-DL-GRP", 4),
            magnet_item("stranger", "Unknown.Show.S01E03.720p.HDTV-GRP", 5),
        ]);
    });
    let message = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("RSS Sync Completed. Reports found: 5, Reports grabbed: 2")
    );
    let added: Vec<String> = transmission
        .calls("torrent-add")
        .iter()
        .map(|call| call["filename"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(added.len(), 2, "{added:?}");
    assert!(
        added[0].contains(&format!("{:040x}", 2)),
        "WEB-DL beats HDTV: {added:?}"
    );
    assert!(
        added[1].contains(&format!("{:040x}", 3)),
        "2160p isn't wanted: {added:?}"
    );

    let history = send(
        &app,
        "GET",
        &format!("/api/v5/history/series?seriesId={}", show.series),
        None,
    )
    .await;
    let sources: Vec<&str> = history
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["data"]["releaseSource"].as_str().unwrap())
        .collect();
    assert_eq!(sources, ["Rss", "Rss"], "{}", history.body);

    // The next sync finds the same releases and grabs nothing: they are
    // queued and recently grabbed.
    let message = denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("RSS Sync Completed. Reports found: 5, Reports grabbed: 0")
    );
    assert_eq!(transmission.calls("torrent-add").len(), 2);
}

/// Upstream's `GetRss`: without an episode or a season, the feeds' first
/// pages judged as RSS, best first per series, kept for a grab; nothing
/// grabbed by the listing, no mark moved (D192).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn releases_without_a_search_list_the_rss_feeds(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 1),
            magnet_item("web", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 2),
            magnet_item("stranger", "Unknown.Show.S01E03.720p.HDTV-GRP", 5),
            magnet_item("sd", "Possible.Agents.S01E02.HDTV.x264-GRP", 3),
        ]);
    });
    let feeds = send(&app, "GET", "/api/v5/release", None).await;
    assert_eq!(feeds.status, StatusCode::OK, "{}", feeds.body);
    spec.check("get", "/api/v5/release", feeds.status, &feeds.body);
    let releases = feeds.body.as_array().unwrap();
    let order: Vec<&str> = releases
        .iter()
        .map(|r| r["release"]["guid"].as_str().unwrap())
        .collect();
    assert_eq!(
        order,
        ["web", "hdtv", "sd", "stranger"],
        "the series' releases best first, then what matched none"
    );
    let by_guid = |guid: &str| {
        releases
            .iter()
            .find(|r| r["release"]["guid"] == guid)
            .unwrap()
    };
    assert_eq!(
        by_guid("sd")["decision"]["approved"],
        true,
        "RSS asks for no episode: {}",
        by_guid("sd")
    );
    assert_eq!(by_guid("sd")["mappedSeriesId"], show.series);
    assert_eq!(
        by_guid("stranger")["decision"]["rejections"][0]["reason"],
        "unknownSeries"
    );
    assert_eq!(by_guid("web")["releaseWeight"], 0);
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "a look at the feeds grabs nothing"
    );
    let indexer = by_guid("web")["release"]["indexerId"].as_i64().unwrap();
    let mark = denkeeper_db::indexers::last_rss_release(&pool, i32::try_from(indexer).unwrap())
        .await
        .unwrap();
    assert_eq!(mark, None, "a look at the feeds moves no mark");

    // The listed releases are kept for a grab, as a search's.
    let grabbed = send(
        &app,
        "POST",
        "/api/v5/release",
        Some(json!({"guid": "web", "indexerId": indexer})),
    )
    .await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(transmission.calls("torrent-add").len(), 1);
}

/// Upstream's `AddHistory`: a searched release says when it was grabbed
/// and when that download failed, from the episode's history or the
/// season's.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn searched_releases_carry_their_grab_history(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("web", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 1),
            magnet_item("hdtv", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 2),
        ]);
    });
    let by_guid = |body: &Value, guid: &str| -> Value {
        body.as_array()
            .unwrap()
            .iter()
            .find(|r| r["release"]["guid"] == guid)
            .unwrap()
            .clone()
    };
    let episode = episode_id(&app, show.series, 1, 3).await;
    let path = format!("/api/v5/release?episodeId={episode}");
    let first = send(&app, "GET", &path, None).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.body);
    assert!(
        by_guid(&first.body, "web").get("history").is_none(),
        "nothing grabbed yet: {}",
        first.body
    );
    let indexer = by_guid(&first.body, "web")["release"]["indexerId"].clone();
    let grabbed = send(
        &app,
        "POST",
        "/api/v5/release",
        Some(json!({"guid": "web", "indexerId": indexer})),
    )
    .await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    let rows = send(
        &app,
        "GET",
        &format!("/api/v5/history/episode?episodeId={episode}"),
        None,
    )
    .await;
    let grab = rows.body[0].clone();
    assert_eq!(grab["eventType"], "grabbed", "{}", rows.body);

    let again = send(&app, "GET", &path, None).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    spec.check("get", "/api/v5/release", again.status, &again.body);
    let web = by_guid(&again.body, "web");
    assert_eq!(web["history"]["grabbed"], grab["date"], "{web}");
    assert!(web["history"].get("failed").is_none(), "{web}");
    assert!(
        by_guid(&again.body, "hdtv").get("history").is_none(),
        "another release wasn't grabbed: {}",
        again.body
    );

    // The download fails: the season's search says so too.
    let mut connection = pool.acquire().await.unwrap();
    denkeeper_db::history::NewHistory {
        series_id: show.series,
        episode_ids: vec![i32::try_from(episode).unwrap()],
        source_title: "Possible.Agents.S01E03.1080p.WEB-DL-GRP".to_owned(),
        quality: grab["quality"].clone(),
        languages: json!([]),
        event_type: HistoryEventType::DownloadFailed,
        download_id: grab["downloadId"].as_str().map(str::to_owned),
        data: json!({}),
    }
    .insert(&mut connection)
    .await
    .unwrap();
    drop(connection);
    let rows = send(
        &app,
        "GET",
        &format!("/api/v5/history/episode?episodeId={episode}"),
        None,
    )
    .await;
    let failed = rows
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["eventType"] == "downloadFailed")
        .unwrap()
        .clone();
    let season = send(
        &app,
        "GET",
        &format!("/api/v5/release?seriesId={}&seasonNumber=1", show.series),
        None,
    )
    .await;
    assert_eq!(season.status, StatusCode::OK, "{}", season.body);
    spec.check("get", "/api/v5/release", season.status, &season.body);
    let web = by_guid(&season.body, "web");
    assert_eq!(web["history"]["grabbed"], grab["date"], "{web}");
    assert_eq!(web["history"]["failed"], failed["date"], "{web}");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn episode_search_grabs_and_records_the_search(pool: PgPool) {
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "web",
            "Possible.Agents.S01E03.1080p.WEB-DL-GRP",
            7,
        )]);
    });
    let episode = i32::try_from(episode_id(&app(pool.clone()), show.series, 1, 3).await).unwrap();
    let message = denkeeper_server::search::search_commands::episode_search(
        &pool,
        &command("EpisodeSearch", json!({"episodeIds": [episode]})),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("1 episode(s) grabbed"));
    assert_eq!(transmission.calls("torrent-add").len(), 1);
    let searched: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT last_search_time FROM episodes WHERE id = $1")
            .bind(episode)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(searched.is_some(), "last search time set");
}

/// Sonarr's `SingleEpisodeSearchMatchSpecification`: an episode search
/// turns down a season pack, however good.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_episode_search_turns_down_season_packs(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("pack", "Possible.Agents.S01.1080p.WEB-DL-GRP", 1),
            magnet_item("single", "Possible.Agents.S01E03.720p.HDTV.x264-GRP", 2),
        ]);
    });
    let episode = episode_id(&app, show.series, 1, 3).await;
    let reply = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let pack = reply
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["release"]["guid"] == "pack")
        .unwrap();
    assert_eq!(
        pack["decision"]["rejections"][0]["reason"], "fullSeason",
        "{pack}"
    );
    assert_eq!(
        pack["decision"]["rejections"][0]["message"], "Full season pack",
        "{pack}"
    );
    let message = denkeeper_server::search::search_commands::episode_search(
        &pool,
        &command(
            "EpisodeSearch",
            json!({"episodeIds": [i32::try_from(episode).unwrap()]}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        message.as_deref(),
        Some("1 episode(s) grabbed"),
        "one release for the episode"
    );
    let added = transmission.calls("torrent-add");
    assert_eq!(added.len(), 1, "{added:?}");
    assert!(
        added[0]["filename"]
            .as_str()
            .unwrap()
            .contains(&format!("{:040x}", 2)),
        "the single, not the better pack: {added:?}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cutoff_unmet_search_upgrades_files_below_the_cutoff(pool: PgPool) {
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    // S01E01's file is HDTV-720p; the profile wants Bluray-1080p.
    sqlx::query("UPDATE episode_files SET quality = $2 WHERE id = $1")
        .bind(show.file)
        .bind(json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE quality_profiles SET upgrade_allowed = true, cutoff = 7 WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    fake.with(|state| {
        state.feed = torznab_feed(&[
            magnet_item("web", "Possible.Agents.S01E01.1080p.WEB-DL-GRP", 7),
            magnet_item("missing", "Possible.Agents.S01E03.1080p.WEB-DL-GRP", 8),
        ]);
    });

    // Unmonitored episodes aren't searched unless asked for.
    let none = denkeeper_server::search::search_commands::cutoff_unmet_episode_search(
        &pool,
        &command("CutoffUnmetEpisodeSearch", json!({"monitored": false})),
    )
    .await
    .unwrap();
    assert_eq!(none.as_deref(), Some("0 release(s) grabbed"));

    let message = denkeeper_server::search::search_commands::cutoff_unmet_episode_search(
        &pool,
        &command("CutoffUnmetEpisodeSearch", json!({})),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("1 release(s) grabbed"));
    let added = transmission.calls("torrent-add");
    assert_eq!(added.len(), 1, "only E01 is below its cutoff");
    assert!(
        added[0]["filename"]
            .as_str()
            .unwrap()
            .contains(&format!("{:040x}", 7)),
        "{added:?}"
    );

    // Queued now: a second run leaves it alone.
    let again = denkeeper_server::search::search_commands::cutoff_unmet_episode_search(
        &pool,
        &command("CutoffUnmetEpisodeSearch", json!({})),
    )
    .await
    .unwrap();
    assert_eq!(again.as_deref(), Some("0 release(s) grabbed"));
    assert_eq!(transmission.calls("torrent-add").len(), 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn anime_seasons_search_packs_first(pool: PgPool) {
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    make_anime(&pool, show.series).await;
    let anime_queries = |fake: &FakeIndexer| -> Vec<String> {
        fake.requests()
            .into_iter()
            .filter(|query| !query.contains("t=caps"))
            .collect()
    };

    // A pack covers the season: no episode queries.
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item(
            "pack",
            "Possible.Agents.S01.1080p.WEB-DL-GRP",
            8,
        )]);
    });
    let message = denkeeper_server::search::search_commands::season_search(
        &pool,
        &command(
            "SeasonSearch",
            json!({"seriesId": show.series, "seasonNumber": 1}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("1 release(s) grabbed"));
    let queries = anime_queries(&fake);
    assert!(
        queries.iter().all(|query| query.contains("season=1")),
        "pack queries only: {queries:?}"
    );
    assert_eq!(transmission.calls("torrent-add").len(), 1);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn anime_seasons_fall_back_to_uncovered_episodes(pool: PgPool) {
    let (show, _app, transmission, fake) = automatic_setup(&pool).await;
    make_anime(&pool, show.series).await;
    // Only episode 2 is out; the pack queries find it, episode 3 needs its
    // own query, episode 1 has a file.
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item("two", "[GRP] Possible Agents - 02 [1080p]", 9)]);
    });
    let message = denkeeper_server::search::search_commands::season_search(
        &pool,
        &command(
            "SeasonSearch",
            json!({"seriesId": show.series, "seasonNumber": 1}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(message.as_deref(), Some("1 release(s) grabbed"));
    let queries: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|query| !query.contains("t=caps"))
        .collect();
    assert!(
        queries.iter().any(|query| query.contains("q=03")),
        "{queries:?}"
    );
    assert!(
        !queries
            .iter()
            .any(|query| query.contains("q=02") || query.contains("q=01")),
        "covered and filed episodes aren't searched: {queries:?}"
    );
    assert_eq!(
        transmission.calls("torrent-add").len(),
        1,
        "one release for episode 2"
    );
}

/// Upstream's `CutoffNotMet` reads the file's custom format score: a file
/// at the cutoff quality whose score meets the cutoff score isn't wanted,
/// so the anime season search leaves its episode out.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_file_meeting_the_cutoff_score_isnt_searched_again(pool: PgPool) {
    let (show, app, _transmission, fake) = automatic_setup(&pool).await;
    make_anime(&pool, show.series).await;
    // S01E01's file is HDTV-720p from GRP: the cutoff quality, and a
    // format scoring the cutoff score.
    sqlx::query("UPDATE episode_files SET quality = $2 WHERE id = $1")
        .bind(show.file)
        .bind(json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}))
        .execute(&pool)
        .await
        .unwrap();
    let format = send(
        &app,
        "POST",
        "/api/v5/customformat",
        Some(group_format("Ours", "^GRP$")),
    )
    .await;
    assert_eq!(format.status, StatusCode::CREATED, "{}", format.body);
    let mut profile = send(&app, "GET", "/api/v5/qualityprofile/1", None)
        .await
        .body;
    for item in profile["formatItems"].as_array_mut().unwrap() {
        item["score"] = json!(10);
    }
    profile["upgradeAllowed"] = json!(true);
    profile["cutoff"] = json!(4);
    profile["cutoffFormatScore"] = json!(10);
    let saved = send(&app, "PUT", "/api/v5/qualityprofile/1", Some(profile)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    fake.with(|state| {
        state.feed = torznab_feed(&[magnet_item("two", "[GRP] Possible Agents - 02 [1080p]", 9)]);
    });
    denkeeper_server::search::search_commands::season_search(
        &pool,
        &command(
            "SeasonSearch",
            json!({"seriesId": show.series, "seasonNumber": 1}),
        ),
    )
    .await
    .unwrap();
    let queries: Vec<String> = fake
        .requests()
        .into_iter()
        .filter(|query| !query.contains("t=caps"))
        .collect();
    assert!(
        queries.iter().any(|query| query.contains("q=03")),
        "episode 3 is still wanted: {queries:?}"
    );
    assert!(
        !queries.iter().any(|query| query.contains("q=01")),
        "episode 1's file meets the cutoff and its score: {queries:?}"
    );
}

/// The show as anime, with the indexer searching an anime category.
async fn make_anime(pool: &PgPool, series: i32) {
    sqlx::query("UPDATE series SET series_type = 'anime' WHERE id = $1")
        .bind(series)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE indexers SET settings = jsonb_set(settings, '{animeCategories}', '[5070]')",
    )
    .execute(pool)
    .await
    .unwrap();
}

/// An interactive search's grab of a torrent file holding `setup.exe`,
/// the indexer's "Reject Torrent Files with Blocked Extensions" ticked or
/// not.
async fn grab_an_executable(pool: &PgPool, check_files: bool) -> (Reply, FakeTransmission) {
    let (show, app, transmission, fake) = automatic_setup(pool).await;
    sqlx::query(
        "UPDATE indexers SET settings = settings || jsonb_build_object(
             'rejectTorrentFilesWithBlockedExtensionsWhileGrabbing', $1::boolean)",
    )
    .bind(check_files)
    .execute(pool)
    .await
    .unwrap();
    let torrent: &[u8] = b"d8:announce5:dummy4:infod5:filesld6:lengthi1e4:pathl5:a.mkveed6:lengthi1e4:pathl9:setup.exeeee4:name4:Show12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
    let item = format!(
        r#"<item><title>Possible.Agents.S01E03.720p.HDTV.x264-GRP</title><guid>file</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{}/download/a.torrent" length="1000" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="9"/></item>"#,
        fake.base_url()
    );
    fake.with(|state| {
        state.feed = torznab_feed(&[item]);
        state.files = vec![("a.torrent".to_owned(), torrent.to_vec())];
    });
    let indexer: i64 = sqlx::query_scalar("SELECT id::bigint FROM indexers")
        .fetch_one(pool)
        .await
        .unwrap();
    let episode = episode_id(&app, show.series, 1, 3).await;
    let search = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    let body = json!({"guid": "file", "indexerId": indexer, "searchInfo": {"episodeId": episode}});
    let reply = send(&app, "POST", "/api/v5/release", Some(body)).await;
    (reply, transmission)
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_torrent_holding_an_executable_is_blocklisted_at_grab(pool: PgPool) {
    let (refused, transmission) = grab_an_executable(&pool, true).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert!(
        refused.body["message"].as_str().is_some_and(
            |message| message.ends_with("Caution:\nFound executables with extensions: .exe")
        ),
        "{}",
        refused.body
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "a release with executables is not grabbed: {:?}",
        transmission.calls("torrent-add")
    );
    let (source, message): (String, String) =
        sqlx::query_as("SELECT source, message FROM blocklist")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(source, "TorrentFileValidation");
    assert_eq!(message, "Caution:\nFound executables with extensions: .exe");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_executable_in_a_torrent_is_sent_unless_the_indexer_checks_files(pool: PgPool) {
    let (grabbed, transmission) = grab_an_executable(&pool, false).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(transmission.calls("torrent-add").len(), 1, "sent");
    let blocked: i64 = sqlx::query_scalar("SELECT count(*) FROM blocklist")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(blocked, 0, "nothing blocklisted");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_blocklisted_hash_unknown_until_the_grab_is_refused_when_the_indexer_says(pool: PgPool) {
    let (show, app, transmission, fake) = automatic_setup(&pool).await;
    let item = format!(
        r#"<item><title>Possible.Agents.S01E03.720p.HDTV.x264-GRP</title><guid>file</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{}/download/a.torrent" length="1073741824" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="9"/></item>"#,
        fake.base_url()
    );
    fake.with(|state| {
        state.feed = torznab_feed(&[item]);
        state.files = vec![("a.torrent".to_owned(), TORRENT.to_vec())];
    });
    // Blocklisted by hash under another title: only the fetched torrent
    // tells it is the same.
    let hash = denkeeper_download::info_hash_from_torrent(TORRENT).unwrap();
    sqlx::query(
        "INSERT INTO blocklist (series_id, episode_ids, source_title, quality, protocol,
                                torrent_info_hash)
         VALUES ($1, '{}', 'Another.Name.For.It-GRP', '{}', 'torrent', $2)",
    )
    .bind(show.series)
    .bind(hash.to_lowercase())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE indexers
         SET settings = settings || '{\"rejectBlocklistedTorrentHashesWhileGrabbing\": true}'",
    )
    .execute(&pool)
    .await
    .unwrap();
    denkeeper_server::search::rss_sync::rss_sync(&pool)
        .await
        .unwrap();
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "the blocklisted torrent isn't sent: {:?}",
        transmission.calls("torrent-add")
    );

    // An interactive search's release goes, as upstream.
    let indexer: i64 = sqlx::query_scalar("SELECT id::bigint FROM indexers")
        .fetch_one(&pool)
        .await
        .unwrap();
    let episode = episode_id(&app, show.series, 1, 3).await;
    let search = send(
        &app,
        "GET",
        &format!("/api/v5/release?episodeId={episode}"),
        None,
    )
    .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    let body = json!({"guid": "file", "indexerId": indexer, "searchInfo": {"episodeId": episode}});
    let grabbed = send(&app, "POST", "/api/v5/release", Some(body)).await;
    assert_eq!(grabbed.status, StatusCode::OK, "{}", grabbed.body);
    assert_eq!(transmission.calls("torrent-add").len(), 1, "sent");
}

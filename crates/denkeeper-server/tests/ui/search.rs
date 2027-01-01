//! Searching: interactive search's releases and grabs, and the wanted
//! pages.

use axum::http::StatusCode;
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_test_support::fixtures::{SHOW, tmdb_client};
use denkeeper_test_support::html;
use denkeeper_test_support::page::{Call, send, sign_in};
use serde_json::json;

use crate::{api_json, api_post, app_with_tmdb, serve_show, setup, signed_in};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn interactive_search_lists_judges_and_grabs(pool: PgPool) {
    const TORRENT: &[u8] = b"d8:announce5:dummy4:infod6:lengthi1e4:name5:a.mkv12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    let series = api_json(&app, "/api/v5/series").await[0].clone();
    let id = i32::try_from(series["id"].as_i64().unwrap()).unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();
    denkeeper_test_support::fixtures::apply_add_choices(&pool, id).await;
    let episodes = api_json(&app, &format!("/api/v5/episode?seriesId={id}")).await;
    let first = episodes
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["episodeNumber"] == 1)
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    let transmission = FakeTransmission::start().await;
    denkeeper_db::downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &denkeeper_db::downloads::DownloadClientDefinition {
            name: "Transmission".to_owned(),
            implementation: "Transmission".to_owned(),
            config_contract: "TransmissionSettings".to_owned(),
            settings: transmission.settings(),
            enable: true,
            protocol: "torrent".to_owned(),
            priority: 1,
            remove_completed_downloads: true,
            remove_failed_downloads: true,
            tags: Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    let unsearched = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/search?episode={first}&results=1"),
        &cookie,
        None,
    )
    .await;
    assert!(
        unsearched.body.contains("No indexers to search")
            && html::has_link(&unsearched.body, "/settings/indexers"),
        "says where to add one: {}",
        unsearched.body
    );
    // D192: the search runs the indexers, so another site can't open it;
    // a link from Denkeeper's own pages can. Its results (D220), fetched
    // by the page's script or opened without script, likewise.
    for search_uri in [
        format!("/series/possible-agents/search?episode={first}"),
        format!("/series/possible-agents/search?episode={first}&results=1"),
        format!("/series/possible-agents/search?episode={first}&run=1"),
    ] {
        for (headers, expected) in [
            (
                &[("sec-fetch-site", "cross-site")][..],
                StatusCode::FORBIDDEN,
            ),
            (
                &[("referer", "https://evil.example/")][..],
                StatusCode::FORBIDDEN,
            ),
            (
                &[
                    ("sec-fetch-site", "same-origin"),
                    ("referer", "http://sonarr.test/series/possible-agents"),
                ][..],
                StatusCode::OK,
            ),
        ] {
            let mut call = Call::get(&search_uri);
            call.cookie = Some(&cookie);
            call.headers = headers;
            let reply = send(&app, call).await;
            assert_eq!(
                reply.status, expected,
                "{search_uri} {headers:?}: {}",
                reply.body
            );
        }
    }
    for uri in [
        "/movies/some-film/search".to_owned(),
        "/movies/some-film/search?results=1".to_owned(),
        "/movies/some-film/versions/1/search?results=1".to_owned(),
        "/series/possible-agents/versions/1/search?season=1".to_owned(),
        "/series/possible-agents/versions/1/search?season=1&results=1".to_owned(),
        "/music/album/00000000-0000-0000-0000-000000000000/search".to_owned(),
        "/music/album/00000000-0000-0000-0000-000000000000/search?results=1".to_owned(),
        // D235 (S9): pages whose GET reaches TMDB, MusicBrainz, the
        // download clients or the disk.
        "/add/new?term=possible".to_owned(),
        "/add/import?path=%2F".to_owned(),
        "/movies/add?term=film".to_owned(),
        "/movies/import?folder=%2F".to_owned(),
        "/music/add?term=band".to_owned(),
        "/music/import?folder=%2F".to_owned(),
        "/music/libraryimport".to_owned(),
        "/activity/cleanup?list=1".to_owned(),
        "/wanted/import?folder=%2F".to_owned(),
        // D263: outside work or a library read on open.
        "/movies/discover".to_owned(),
        "/series/possible-agents/organize".to_owned(),
        "/music/00000000-0000-0000-0000-000000000000/rename".to_owned(),
        "/music/00000000-0000-0000-0000-000000000000/retag".to_owned(),
    ] {
        let mut call = Call::get(&uri);
        call.cookie = Some(&cookie);
        call.headers = &[("sec-fetch-site", "cross-site")];
        assert_eq!(
            send(&app, call).await.status,
            StatusCode::FORBIDDEN,
            "{uri}"
        );
    }
    let indexer = FakeIndexer::start().await;
    let item = |guid: &str, title: &str| {
        format!(
            r#"<item><title>{title}</title><guid>{guid}</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="{}/download/{guid}.torrent" length="1073741824" type="application/x-bittorrent"/>
<torznab:attr name="seeders" value="9"/><torznab:attr name="peers" value="11"/></item>"#,
            indexer.base_url()
        )
    };
    indexer.with(|state| {
        state.feed = format!(
            r#"<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel>{}{}</channel></rss>"#,
            item("good", "Possible.Agents.S01E01.720p.HDTV.x264-GRP"),
            item("uhd", "Possible.Agents.S01E01.2160p.WEB-DL-GRP")
        );
        state.files = vec![("good.torrent".to_owned(), TORRENT.to_vec())];
    });
    let (status, created) = api_post(
        &app,
        "/api/v5/indexer?skipTesting=true",
        &json!({
            "name": "Fake tracker", "implementation": "Torznab", "configContract": "TorznabSettings",
            "enableRss": true, "enableAutomaticSearch": true, "enableInteractiveSearch": true,
            "priority": 25, "tags": [],
            "fields": [{"name": "baseUrl", "value": indexer.base_url()}, {"name": "apiPath", "value": "/api"},
                       {"name": "apiKey", "value": "key"}, {"name": "categories", "value": [5000]}]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let details = signed_in(&app, "GET", "/series/possible-agents", &cookie, None).await;
    assert!(
        html::has_link(
            &details.body,
            &format!("/series/possible-agents/search?episode={first}")
        ),
        "the episode's search: {}",
        details.body
    );
    assert!(
        html::has_link(&details.body, "/series/possible-agents/search?season=1"),
        "the season's search: {}",
        details.body
    );

    // The page opens before its results (D220): nothing is searched yet,
    // and the results area says the indexers are being asked.
    let waiting = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/search?episode={first}"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(waiting.status, StatusCode::OK, "{}", waiting.body);
    assert!(
        indexer.requests().is_empty(),
        "opening the page asks no indexer: {:?}",
        indexer.requests()
    );
    let area = html::elements(&waiting.body, "div")
        .into_iter()
        .find(|div| div.has_attribute("data-search-results"))
        .unwrap_or_else(|| panic!("a results area: {}", waiting.body));
    assert_eq!(
        area.attribute("data-search-results"),
        Some(format!("/series/possible-agents/search?episode={first}&results=1").as_str()),
        "the script fetches the results from the page's own address"
    );
    assert!(
        area.text().contains("Searching the indexers")
            && html::has_link_text(
                area.inner_html(),
                &format!("/series/possible-agents/search?episode={first}&run=1"),
                "Show the results"
            ),
        "the area waits, and without script links to the results: {}",
        waiting.body
    );
    assert!(
        waiting.body.contains("1x01 - Mission 1")
            && !waiting.body.contains("Possible.Agents.S01E01"),
        "the heading, without results: {}",
        waiting.body
    );
    // What the script fetches: the search's results alone.
    let fragment = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/search?episode={first}&results=1"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(fragment.status, StatusCode::OK, "{}", fragment.body);
    assert!(
        !indexer.requests().is_empty(),
        "the results ask the indexer"
    );
    assert!(
        fragment
            .body
            .contains("Possible.Agents.S01E01.720p.HDTV.x264-GRP")
            && fragment
                .body
                .contains("/series/possible-agents/search/grab")
            && !fragment.body.contains("<nav")
            && !fragment.body.contains("<html")
            && !fragment.body.contains("Searching the indexers"),
        "the release rows only: {}",
        fragment.body
    );
    // Without script, the whole page with its results.
    let page = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/search?episode={first}&run=1"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "1x01 - Mission 1",
        "Possible.Agents.S01E01.720p.HDTV.x264-GRP",
        "Possible.Agents.S01E01.2160p.WEB-DL-GRP",
        "Fake tracker",
        "1 GiB",
        "9 / 2",
        "HDTV-720p",
        "not wanted in profile",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    let season = signed_in(
        &app,
        "GET",
        "/series/possible-agents/search?season=1&run=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        season.body.contains("Season 1") && season.body.contains("x264-GRP"),
        "{}",
        season.body
    );
    let nothing = signed_in(&app, "GET", "/series/possible-agents/search", &cookie, None).await;
    assert_eq!(nothing.status, StatusCode::NOT_FOUND);

    let indexer_id = created["id"].as_i64().unwrap();
    // Blocklisted straight from the results (D191).
    assert!(
        page.body
            .contains("/series/possible-agents/search/blocklist"),
        "each result offers to blocklist the release: {}",
        page.body
    );
    let blocked = signed_in(
        &app,
        "POST",
        "/series/possible-agents/search/blocklist",
        &cookie,
        Some(&format!("guid=uhd&indexerId={indexer_id}")),
    )
    .await;
    assert_eq!(
        blocked.location.as_deref(),
        Some("/series/possible-agents?notice=blocklisted"),
        "{}",
        blocked.body
    );
    let blocklist = api_json(&app, "/api/v5/blocklist?page=1&pageSize=10").await;
    assert_eq!(
        blocklist["records"][0]["sourceTitle"], "Possible.Agents.S01E01.2160p.WEB-DL-GRP",
        "{blocklist}"
    );
    assert_eq!(blocklist["records"][0]["episodeIds"], json!([first]));
    assert_eq!(
        blocklist["records"][0]["message"],
        "Blocklisted from search results"
    );
    let again = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/search?episode={first}&run=1"),
        &cookie,
        None,
    )
    .await;
    assert!(
        again.body.contains("Release is blocklisted"),
        "{}",
        again.body
    );
    // The user's own words (D191): one text search, its results judged
    // for the episode and grabbable from the cache.
    assert!(again.body.contains(r#"name="q""#), "{}", again.body);
    // The next episode, one step away (D191).
    let next_id = episodes
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["seasonNumber"] == 1 && e["episodeNumber"] == 2)
        .expect("the show has a second episode")["id"]
        .clone();
    let next = format!("/series/possible-agents/search?episode={next_id}");
    assert!(
        html::elements(&again.body, "a")
            .iter()
            .any(|link| link.attribute("href") == Some(next.as_str())
                && link.attribute("rel") == Some("next"))
            && !again.body.contains(r#"rel="prev""#),
        "{}",
        again.body
    );
    let worded = signed_in(
        &app,
        "GET",
        &format!("/series/possible-agents/search?episode={first}&q=Agents+Possibles&run=1"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(worded.status, StatusCode::OK, "{}", worded.body);
    assert!(
        worded
            .body
            .contains("Possible.Agents.S01E01.720p.HDTV.x264-GRP")
            && worded.body.contains(r#"value="Agents Possibles""#)
            && worded.body.contains("Back to the usual search"),
        "{}",
        worded.body
    );
    assert!(
        indexer
            .requests()
            .iter()
            .any(|query| query.contains("t=search") && query.contains("q=Agents+Possibles")),
        "{:?}",
        indexer.requests()
    );
    let reply = signed_in(
        &app,
        "POST",
        "/series/possible-agents/search/grab",
        &cookie,
        Some(&format!("guid=good&indexerId={indexer_id}&episode={first}")),
    )
    .await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    assert_eq!(
        reply.location.as_deref(),
        Some("/series/possible-agents?notice=grabbed")
    );
    let back = signed_in(
        &app,
        "GET",
        "/series/possible-agents?notice=grabbed",
        &cookie,
        None,
    )
    .await;
    assert!(
        back.body.contains("Release sent to the download client."),
        "the series page confirms the grab: {}",
        back.body
    );
    let history = api_json(&app, "/api/v5/history?page=1&pageSize=10").await;
    assert_eq!(history["records"][0]["eventType"], "grabbed", "{history}");
    assert_eq!(history["records"][0]["episodeId"], first);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_wanted_pages_list_and_search(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    denkeeper_db::library::insert_root_folder(&pool, &root)
        .await
        .unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    let id = i32::try_from(
        api_json(&app, "/api/v5/series").await[0]["id"]
            .as_i64()
            .unwrap(),
    )
    .unwrap();
    denkeeper_metadata::refresh_series(&pool, &tmdb, id)
        .await
        .unwrap();
    denkeeper_test_support::fixtures::apply_add_choices(&pool, id).await;

    let page = signed_in(&app, "GET", "/wanted/missing", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "Mission 1",
        "Mission 2",
        "1x01",
        r#"href="/series/possible-agents""#,
        "Search All",
        // TMDB gives no air time, so the date itself shows.
        "Jun 11 2002",
    ] {
        assert!(page.body.contains(text), "{text}: {}", page.body);
    }
    assert!(
        page.body.find("Mission 2").unwrap() < page.body.find("Mission 1").unwrap(),
        "newest first, upstream's default"
    );
    assert!(
        page.body.contains("Search for all 2 missing episodes?"),
        "confirmed first"
    );
    let page = signed_in(
        &app,
        "GET",
        "/wanted/missing?sort=episodes.airDateUtc&dir=asc",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.find("Mission 1").unwrap() < page.body.find("Mission 2").unwrap(),
        "the ascending air date sort puts Mission 1 first: {}",
        page.body
    );
    assert!(
        page.body.contains("sort=episodes.airDateUtc&#38;dir=desc"),
        "the active column flips"
    );
    let episodes = api_json(&app, &format!("/api/v5/episode?seriesId={id}")).await;
    let first = episodes[0]["id"].clone();
    let page = signed_in(&app, "GET", "/wanted/missing?select=1", &cookie, None).await;
    assert!(
        page.body.contains(r#"id="wanted-select""#) && page.body.contains("Unmonitor Selected"),
        "select mode shows the wanted selection form and its unmonitor action: {}",
        page.body
    );
    let back = "%2Fwanted%2Fmissing%3Fmonitored%3Dtrue%26sort%3Depisodes.airDateUtc%26dir%3Ddesc";
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/selected",
        &cookie,
        Some(&format!("back={back}&action=search&ids={first}")),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some(
            "/wanted/missing?monitored=true&sort=episodes.airDateUtc&dir=desc&notice=searchSelected"
        )
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let search = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "EpisodeSearch")
        .expect("queued");
    assert_eq!(search["body"]["episodeIds"], json!([first]));
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/selected",
        &cookie,
        Some(&format!("back={back}&action=unmonitor&ids={first}")),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/wanted/missing?monitored=true&sort=episodes.airDateUtc&dir=desc&notice=unmonitored")
    );
    assert_eq!(
        api_json(&app, &format!("/api/v5/episode/{first}")).await["monitored"],
        false
    );
    let page = signed_in(
        &app,
        "GET",
        "/wanted/missing?monitored=false&select=1",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body.contains("Monitor Selected") && page.body.contains("Mission 1"),
        "the unmonitored episode, to monitor again: {}",
        page.body
    );
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/selected",
        &cookie,
        Some(&format!(
            "back=https%3A%2F%2Fexample.com&action=monitor&ids={first}"
        )),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/wanted/missing?notice=monitored"),
        "only the Wanted lists are places to go back to"
    );
    assert_eq!(
        api_json(&app, &format!("/api/v5/episode/{first}")).await["monitored"],
        true
    );
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/search",
        &cookie,
        Some(&format!(
            "episodeId={first}&from=%2Fwanted%2Fmissing&monitored=true"
        )),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/wanted/missing?monitored=true&notice=EpisodeSearch")
    );
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/search",
        &cookie,
        Some("from=%2Fwanted%2Fmissing&monitored=true"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/wanted/missing?monitored=true&notice=MissingEpisodeSearch"),
        "{}",
        reply.body
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let all = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "MissingEpisodeSearch")
        .unwrap();
    assert_eq!(all["body"]["monitored"], true);
    let page = signed_in(
        &app,
        "GET",
        "/wanted/missing?notice=MissingEpisodeSearch",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body
            .contains("Search for all missing episodes queued."),
        "the page confirms the missing episodes search: {}",
        page.body
    );
    let page = signed_in(
        &app,
        "GET",
        "/wanted/missing?monitored=false",
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("No missing episodes"), "{}", page.body);
    let page = signed_in(&app, "GET", "/wanted/cutoffunmet", &cookie, None).await;
    assert!(
        page.body.contains("No episodes below their cutoff"),
        "{}",
        page.body
    );
    assert!(!page.body.contains("Search All"), "nothing to search");

    // "Search All" on the cutoff list queues upstream's command.
    let reply = signed_in(
        &app,
        "POST",
        "/wanted/search",
        &cookie,
        Some("from=%2Fwanted%2Fcutoffunmet&monitored=true"),
    )
    .await;
    assert_eq!(
        reply.location.as_deref(),
        Some("/wanted/cutoffunmet?monitored=true&notice=CutoffUnmetEpisodeSearch"),
        "{}",
        reply.body
    );
    let commands = api_json(&app, "/api/v5/command").await;
    let all = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "CutoffUnmetEpisodeSearch")
        .unwrap();
    assert_eq!(all["body"]["monitored"], true);
    let page = signed_in(
        &app,
        "GET",
        "/wanted/cutoffunmet?notice=CutoffUnmetEpisodeSearch",
        &cookie,
        None,
    )
    .await;
    assert!(
        page.body
            .contains("Search for all episodes below their cutoff queued."),
        "the page confirms the cutoff unmet search: {}",
        page.body
    );
}

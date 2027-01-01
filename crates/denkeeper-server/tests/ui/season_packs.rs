//! Replace with Season Pack (D258): the season's downloads and their seed
//! time, the packs that lose nothing against its files, and the grab that
//! starts the replacement.

use axum::http::StatusCode;
use denkeeper_db::library::{self, Coverage, NewEpisodeFile};
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::indexer::FakeIndexer;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_fakes::transmission::FakeTransmission;
use denkeeper_test_support::fixtures::{SHOW, tmdb_client};
use denkeeper_test_support::html;
use denkeeper_test_support::page::sign_in;
use serde_json::json;

use crate::{api_json, api_post, app_with_tmdb, serve_show, setup, signed_in};

const PAGE: &str = "/series/possible-agents/season/1/pack";

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_season_is_replaced_by_the_pack_picked(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeTmdb::start().await;
    serve_show(&fake);
    let tmdb = tmdb_client(&fake);
    let app = app_with_tmdb(&pool, "", Some(tmdb.clone()));
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    library::insert_root_folder(&pool, &root).await.unwrap();
    let cookie = sign_in(&app, false).await;
    let form = format!(
        "term=possible&tmdbId={SHOW}&title=Possible+Agents&rootFolderPath={}&monitor=all&qualityProfileId=1&seriesType=standard&seasonFolder=on",
        root.replace('/', "%2F")
    );
    let added = signed_in(&app, "POST", "/add/new", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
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
    // S01E01 and S01E02 on disk in HDTV-720p.
    let episodes = api_json(&app, &format!("/api/v5/episode?seriesId={id}")).await;
    let mut connection = pool.acquire().await.unwrap();
    for number in [1, 2] {
        let episode = episodes
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["seasonNumber"] == 1 && e["episodeNumber"] == number)
            .unwrap()["id"]
            .as_i64()
            .unwrap();
        library::insert_episode_file(
            &mut connection,
            &NewEpisodeFile {
                series_id: id,
                relative_path: format!("Season 1/e{number}.mkv"),
                size: 1000,
                scene_name: None,
                release_group: Some("GRP".to_owned()),
                quality: json!({"quality": {"id": 4}, "revision": {"version": 1, "real": 0}}),
            },
            &[Coverage {
                episode_id: i32::try_from(episode).unwrap(),
                part: 0,
            }],
        )
        .await
        .unwrap();
    }
    drop(connection);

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
    let indexer = FakeIndexer::start().await;
    let item = |guid: &str, title: &str, n: u8| {
        let hash = format!("{n:040x}");
        format!(
            r#"<item><title>{title}</title><guid>{guid}</guid>
<pubDate>Sat, 14 Mar 2015 17:10:42 -0400</pubDate>
<enclosure url="magnet:?xt=urn:btih:{hash}&amp;dn=x" length="3221225472" type="application/x-bittorrent;x-scheme-handler/magnet"/>
<torznab:attr name="magneturl" value="magnet:?xt=urn:btih:{hash}&amp;dn=x"/><torznab:attr name="seeders" value="9"/></item>"#
        )
    };
    indexer.with(|state| {
        state.feed = format!(
            r#"<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel>{}{}</channel></rss>"#,
            item("sd", "Possible.Agents.S01.SDTV.XviD-GRP", 0x51),
            item("pack", "Possible.Agents.S01.720p.HDTV.x264-GRP", 0x52)
        );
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
        html::has_link(&details.body, PAGE),
        "the season's menu offers it: {}",
        details.body
    );
    assert!(
        !html::has_link(&details.body, "/series/possible-agents/season/2/pack"),
        "not for a season without files"
    );
    let specials = signed_in(
        &app,
        "GET",
        "/series/possible-agents/season/0/pack",
        &cookie,
        None,
    )
    .await;
    assert_eq!(specials.status, StatusCode::NOT_FOUND, "never the specials");
    let page = signed_in(&app, "GET", PAGE, &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    for text in [
        "Replace Season 1 with Its Pack",
        "No download Denkeeper knows is behind the season's files.",
        "2 file(s) came from downloads Denkeeper doesn't know",
        "plus 7 d 0 h",
    ] {
        assert!(page.body.contains(text), "{text}\n{}", page.body);
    }
    assert!(
        html::has_link(&page.body, &format!("{PAGE}?search=1")) && indexer.requests().is_empty(),
        "nothing searched before it is asked: {}",
        page.body
    );
    let searching = signed_in(&app, "GET", &format!("{PAGE}?search=1"), &cookie, None).await;
    assert!(
        searching
            .body
            .contains(&format!(r#"data-search-results="{PAGE}?list=1""#)),
        "the page opens and its script fetches the packs: {}",
        searching.body
    );
    let list = signed_in(&app, "GET", &format!("{PAGE}?list=1"), &cookie, None).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert!(
        list.body.contains("Possible.Agents.S01.720p.HDTV.x264-GRP")
            && !list.body.contains("Possible.Agents.S01.SDTV.XviD-GRP"),
        "the HDTV pack only: the SDTV one would lose quality: {}",
        list.body
    );
    let key = html::input_values(&list.body, "pack")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("a pack to pick: {}", list.body));

    let unconfirmed = signed_in(
        &app,
        "POST",
        PAGE,
        &cookie,
        Some(&format!("pack={}", key.replace(':', "%3A"))),
    )
    .await;
    assert_eq!(unconfirmed.status, StatusCode::BAD_REQUEST);
    let stale = signed_in(
        &app,
        "POST",
        PAGE,
        &cookie,
        Some("confirm=yes&pack=1%3Agone"),
    )
    .await;
    assert!(
        stale
            .location
            .as_deref()
            .is_some_and(|to| to.contains("30+minutes+old")),
        "{:?}",
        stale.location
    );
    assert!(
        transmission.calls("torrent-add").is_empty(),
        "nothing grabbed yet"
    );
    let replaced = signed_in(
        &app,
        "POST",
        PAGE,
        &cookie,
        Some(&format!("confirm=yes&pack={}", key.replace(':', "%3A"))),
    )
    .await;
    assert_eq!(replaced.status, StatusCode::SEE_OTHER, "{}", replaced.body);
    let added = transmission.calls("torrent-add");
    assert_eq!(added.len(), 1, "{added:?}");
    assert!(
        added[0].to_string().contains(&format!("{:040x}", 0x52)),
        "{added:?}"
    );
    let after = signed_in(
        &app,
        "GET",
        replaced.location.as_deref().unwrap(),
        &cookie,
        None,
    )
    .await;
    for text in [
        "The pack was sent to the download client",
        "Last replacement: The pack is downloading",
        "Possible.Agents.S01.720p.HDTV.x264-GRP",
    ] {
        assert!(after.body.contains(text), "{text}\n{}", after.body);
    }
    let started_by: String =
        denkeeper_db::sqlx::query_scalar("SELECT started_by FROM season_replacements")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(started_by, "manual");
}

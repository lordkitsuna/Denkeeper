//! Newznab and Torznab against a fake indexer, with the cases of upstream's
//! `TorznabFixture`, `NewznabFixture` and `NewznabCapabilitiesProviderFixture`
//! on upstream's feed files (`tests/fixtures`, from
//! `NzbDrone.Core.Test/Files/Indexers`).

mod support;

use chrono::TimeZone;
use chrono::Utc;
use denkeeper_indexers::DownloadProtocol;
use denkeeper_indexers::Indexer;
use denkeeper_indexers::IndexerError;
use denkeeper_indexers::IndexerFlags;
use denkeeper_indexers::parse_capabilities;
use denkeeper_parser::language::Language;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use support::FakeIndexer;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .expect("fixture")
}

fn settings(fake: &FakeIndexer, extra: Value) -> Map<String, Value> {
    let mut settings = json!({"baseUrl": fake.base_url(), "categories": [1]})
        .as_object()
        .expect("an object")
        .clone();
    if let Value::Object(extra) = extra {
        settings.extend(extra);
    }
    settings
}

async fn recent(implementation: &str, feed: &str) -> Vec<denkeeper_indexers::ReleaseInfo> {
    let fake = FakeIndexer::start().await;
    fake.with(|state| state.feed = fixture(feed));
    let indexer = Indexer::new(implementation, &settings(&fake, json!({})))
        .expect("indexer")
        .without_rate_limit();
    indexer.fetch_recent().await.expect("feed")
}

#[tokio::test]
async fn torznab_hdaccess() {
    let releases = recent("Torznab", "torznab_hdaccess_net.xml").await;
    assert_eq!(releases.len(), 5, "{releases:?}");
    let release = &releases[0];
    assert_eq!(
        release.title,
        "Better Call Saul S01E05 Alpine Shepherd 1080p NF WEBRip DD5.1 x264"
    );
    assert_eq!(release.protocol, DownloadProtocol::Torrent);
    assert_eq!(
        release.download_url.as_deref(),
        Some("https://hdaccess.net/download.php?torrent=11515&passkey=123456")
    );
    assert_eq!(
        release.info_url.as_deref(),
        Some("https://hdaccess.net/details.php?id=11515&hit=1")
    );
    assert_eq!(
        release.comment_url.as_deref(),
        Some("https://hdaccess.net/details.php?id=11515&hit=1#comments")
    );
    assert_eq!(
        Some(release.publish_date),
        Utc.with_ymd_and_hms(2015, 3, 14, 21, 10, 42).single()
    );
    assert_eq!(release.size, 2_538_463_390);
    assert_eq!(release.tvdb_id, 273_181);
    assert_eq!(release.tvrage_id, 37_780);
    assert_eq!(
        release.info_hash.as_deref(),
        Some("63e07ff523710ca268567dad344ce1e0e6b7e8a3")
    );
    assert_eq!(release.seeders, Some(7));
    assert_eq!(release.peers, Some(7));
}

#[tokio::test]
async fn torznab_tpb() {
    let releases = recent("Torznab", "torznab_tpb.xml").await;
    assert_eq!(releases.len(), 5, "{releases:?}");
    let release = &releases[0];
    let magnet = "magnet:?xt=urn:btih:9fb267cff5ae5603f07a347676ec3bf3e35f75e1&dn=Game+of+Thrones+S05E02+HDTV+x264-Xclusive+%5Beztv%5D&tr=udp:%2F%2Fopen.demonii.com:1337&tr=udp:%2F%2Ftracker.coppersurfer.tk:6969&tr=udp:%2F%2Ftracker.leechers-paradise.org:6969&tr=udp:%2F%2Fexodus.desync.com:6969";
    assert_eq!(
        release.title,
        "Series Title S05E02 HDTV x264-Xclusive [eztv]"
    );
    assert_eq!(release.magnet_url.as_deref(), Some(magnet));
    assert_eq!(release.download_url.as_deref(), Some(magnet));
    let page = "https://thepiratebay.se/torrent/11811366/Series_Title_S05E02_HDTV_x264-Xclusive_%5Beztv%5D";
    assert_eq!(release.info_url.as_deref(), Some(page));
    assert_eq!(release.comment_url.as_deref(), Some(page));
    assert_eq!(
        Some(release.publish_date),
        Utc.with_ymd_and_hms(2015, 4, 12, 3, 34, 0).single()
    );
    assert_eq!(release.size, 388_895_872);
    assert_eq!(
        release.info_hash.as_deref(),
        Some("9fb267cff5ae5603f07a347676ec3bf3e35f75e1")
    );
    assert_eq!(release.seeders, Some(34_128));
    assert_eq!(release.peers, Some(36_724));
}

#[tokio::test]
async fn torznab_animetosho() {
    let releases = recent("Torznab", "torznab_animetosho.xml").await;
    assert_eq!(releases.len(), 2, "{releases:?}");
    let release = &releases[0];
    assert_eq!(
        release.title,
        "[finFAGs]_Frame_Arms_Girl_07_(1280x720_TV_AAC)_[1262B6F7].mkv"
    );
    assert_eq!(
        release.download_url.as_deref(),
        Some("http://storage.localhost/torrents/123451.torrent")
    );
    let page =
        "https://localhost/view/finfags-_frame_arms_girl_07_-1280x720_tv_aac-_-1262b6f7-mkv.123451";
    assert_eq!(release.info_url.as_deref(), Some(page));
    assert_eq!(release.comment_url.as_deref(), Some(page));
    assert_eq!(
        Some(release.publish_date),
        Utc.with_ymd_and_hms(2017, 5, 17, 20, 36, 6).single()
    );
    assert_eq!(release.size, 316_477_946);
    assert_eq!((release.tvdb_id, release.tvrage_id), (0, 0));
    assert_eq!(
        release.info_hash.as_deref(),
        Some("2d69a861bef5a9f2cdf791b7328e37b7953205e1")
    );
    assert_eq!((release.seeders, release.peers), (None, None));
}

#[tokio::test]
async fn newznab_nzb_su() {
    let releases = recent("Newznab", "newznab_nzb_su.xml").await;
    assert_eq!(releases.len(), 100);
    let release = &releases[0];
    assert_eq!(
        release.title,
        "White.Collar.S03E05.720p.HDTV.X264-DIMENSION"
    );
    assert_eq!(release.protocol, DownloadProtocol::Usenet);
    assert_eq!(
        release.download_url.as_deref(),
        Some("http://nzb.su/getnzb/24967ef4c2e26296c65d3bbfa97aa8fe.nzb&i=37292&r=xxx")
    );
    assert_eq!(
        release.info_url.as_deref(),
        Some("http://nzb.su/details/24967ef4c2e26296c65d3bbfa97aa8fe")
    );
    assert_eq!(
        release.comment_url.as_deref(),
        Some("http://nzb.su/details/24967ef4c2e26296c65d3bbfa97aa8fe#comments")
    );
    assert_eq!(
        Some(release.publish_date),
        Utc.with_ymd_and_hms(2012, 2, 27, 16, 9, 39).single()
    );
    assert_eq!(release.size, 1_183_105_773);
}

#[tokio::test]
async fn newznab_takes_only_nzbs_from_a_mixed_feed() {
    let releases = recent("Newznab", "torznab_animetosho.xml").await;
    assert_eq!(releases.len(), 1, "{releases:?}");
    let release = &releases[0];
    assert_eq!(
        release.title,
        "[HorribleSubs] Frame Arms Girl - 07 [720p].mkv"
    );
    assert_eq!(release.protocol, DownloadProtocol::Usenet);
    assert_eq!(
        release.download_url.as_deref(),
        Some("http://storage.localhost/nzb/123452.nzb")
    );
    assert_eq!(
        Some(release.publish_date),
        Utc.with_ymd_and_hms(2017, 5, 15, 19, 15, 56).single()
    );
    assert_eq!(release.size, 473_987_489);
}

#[tokio::test]
async fn newznab_languages() {
    let releases = recent("Newznab", "newznab_language.xml").await;
    assert_eq!(releases.len(), 100);
    assert_eq!(
        releases[0].languages,
        [Language::ENGLISH, Language::JAPANESE]
    );
    assert_eq!(
        releases[1].languages,
        [Language::ENGLISH, Language::SPANISH]
    );
    assert_eq!(releases[2].languages, [Language::FRENCH]);
}

#[tokio::test]
async fn newznab_indexer_flags() {
    let releases = recent("Newznab", "newznab_indexerflags.xml").await;
    let cases: &[(&str, &[i32])] = &[
        ("no custom attributes", &[]),
        ("prematch=1 attribute", &[IndexerFlags::SCENE]),
        ("haspretime=1 attribute", &[IndexerFlags::SCENE]),
        ("prematch=0 attribute", &[]),
        ("haspretime=0 attribute", &[]),
        ("nuked=1 attribute", &[IndexerFlags::NUKED]),
        ("nuked=0 attribute", &[]),
        (
            "prematch=1 and nuked=1 attributes",
            &[IndexerFlags::SCENE, IndexerFlags::NUKED],
        ),
        ("haspretime=0 and nuked=0 attributes", &[]),
        ("subs=eng", &[IndexerFlags::SUBTITLES]),
        ("subs=''", &[]),
    ];
    for (guid, flags) in cases {
        let matching: Vec<_> = releases
            .iter()
            .filter(|release| release.guid == *guid)
            .collect();
        assert_eq!(matching.len(), 1, "{guid}");
        let expected: i32 = flags.iter().sum();
        assert_eq!(matching[0].indexer_flags.0, expected, "{guid}");
    }
}

#[tokio::test]
async fn errors_are_reported_as_upstream() {
    let fake = FakeIndexer::start().await;
    fake.with(|state| state.feed = fixture("unauthorized.xml"));
    let indexer = Indexer::new("Newznab", &settings(&fake, json!({"apiKey": "k"})))
        .expect("indexer")
        .without_rate_limit();
    let error = indexer.fetch_recent().await.expect_err("refused");
    assert_eq!(
        error,
        IndexerError::ApiKey("Incorrect user credentials".to_owned())
    );

    fake.with(|state| state.status = Some(503));
    let indexer = Indexer::new("Newznab", &settings(&fake, json!({"apiKey": "other"})))
        .expect("indexer")
        .without_rate_limit();
    let error = indexer.fetch_recent().await.expect_err("down");
    assert!(matches!(error, IndexerError::Unavailable(_)), "{error:?}");
}

#[test]
fn capabilities_follow_upstream() {
    let caps = fixture("newznab_caps.xml");
    let parsed = parse_capabilities(&caps).expect("caps");
    assert_eq!(
        (parsed.default_page_size, parsed.max_page_size),
        (25, 60),
        "page sizes"
    );
    assert_eq!(parsed.text_search_engine, "sphinx", "default engine");
    assert_eq!(parsed.tv_text_search_engine, "sphinx", "default engine");
    assert_eq!(parsed.categories[0].subcategories.len(), 8, "{parsed:?}");

    let no_limits = parse_capabilities(&caps.replace("<limits", "<abclimits")).expect("caps");
    assert_eq!(
        (no_limits.default_page_size, no_limits.max_page_size),
        (100, 100),
        "defaults"
    );

    let invalid = parse_capabilities(&caps.replace("<limits", "<>"));
    assert!(matches!(invalid, Err(IndexerError::Xml(_))), "{invalid:?}");

    let unexpected = parse_capabilities(&caps.replace("5030", "asdf"));
    assert!(
        matches!(unexpected, Err(IndexerError::Feed(_))),
        "caller falls back to defaults: {unexpected:?}"
    );

    let engines = parse_capabilities(
        &caps
            .replace("<search ", "<search searchEngine=\"raw\" ")
            .replace("<tv-search ", "<tv-search searchEngine=\"raw2\" "),
    )
    .expect("caps");
    assert_eq!(
        (
            engines.text_search_engine.as_str(),
            engines.tv_text_search_engine.as_str()
        ),
        ("raw", "raw2")
    );
}

#[tokio::test]
async fn capabilities_are_fetched_once() {
    let fake = FakeIndexer::start().await;
    fake.with(|state| state.feed = fixture("torznab_tpb.xml"));
    let indexer = Indexer::new("Torznab", &settings(&fake, json!({"apiKey": "once"})))
        .expect("indexer")
        .without_rate_limit();
    indexer.fetch_recent().await.expect("feed");
    indexer.fetch_recent().await.expect("feed");
    let caps = fake
        .requests()
        .iter()
        .filter(|query| query.contains("t=caps"))
        .count();
    assert_eq!(caps, 1, "{:?}", fake.requests());
}

#[tokio::test]
async fn unexpected_capabilities_fall_back_to_defaults() {
    let fake = FakeIndexer::start().await;
    fake.with(|state| {
        state.caps = fixture("newznab_caps.xml").replace("5030", "asdf");
        state.feed = fixture("newznab_nzb_su.xml");
    });
    let indexer = Indexer::new("Newznab", &settings(&fake, json!({"apiKey": "fallback"})))
        .expect("indexer")
        .without_rate_limit();
    let capabilities = indexer.capabilities().await.expect("defaults");
    assert_eq!(capabilities, denkeeper_indexers::Capabilities::default());
}

#[tokio::test]
async fn jackett_all_only_warns() {
    for (base, path) in [
        ("/torznab/all/api", "/api"),
        ("", "/api/v2.0/indexers/all/results/torznab"),
    ] {
        let fake = FakeIndexer::start().await;
        fake.with(|state| state.feed = fixture("torznab_tpb.xml"));
        let mut settings = settings(&fake, json!({"apiPath": path}));
        settings.insert(
            "baseUrl".to_owned(),
            json!(format!("{}{base}", fake.base_url())),
        );
        let indexer = Indexer::new("Torznab", &settings)
            .expect("indexer")
            .without_rate_limit();
        let failures = indexer.test().await;
        assert!(!failures.is_empty(), "{base}{path}");
        assert!(
            failures.iter().all(|failure| failure.is_warning),
            "{failures:?}"
        );
    }
}

#[tokio::test]
async fn test_requires_results_and_search_support() {
    let fake = FakeIndexer::start().await;
    fake.with(|state| state.feed = fixture("torznab_tpb.xml"));
    let indexer = Indexer::new("Torznab", &settings(&fake, json!({"apiKey": "works"})))
        .expect("indexer")
        .without_rate_limit();
    assert!(indexer.test().await.is_empty(), "works");

    fake.with(|state| state.feed = "<rss><channel></channel></rss>".to_owned());
    let indexer = Indexer::new("Torznab", &settings(&fake, json!({"apiKey": "empty"})))
        .expect("indexer")
        .without_rate_limit();
    let failures = indexer.test().await;
    assert!(
        failures[0]
            .message
            .starts_with("Query successful, but no results"),
        "{failures:?}"
    );

    fake.with(|state| {
        state.feed = fixture("torznab_tpb.xml");
        state.caps = "<caps><searching><search available=\"no\"/><tv-search available=\"yes\" supportedParams=\"q\"/></searching></caps>".to_owned();
    });
    let indexer = Indexer::new("Torznab", &settings(&fake, json!({"apiKey": "nosearch"})))
        .expect("indexer")
        .without_rate_limit();
    let failures = indexer.test().await;
    assert_eq!(
        failures[0].message, "Indexer does not support required search parameters",
        "{failures:?}"
    );
}

#[tokio::test]
async fn one_search_sends_an_identical_query_once() {
    let fake = FakeIndexer::start().await;
    fake.with(|state| state.feed = fixture("torznab_tpb.xml"));
    let indexer = Indexer::new("Torznab", &settings(&fake, json!({"apiKey": "memo"})))
        .expect("indexer")
        .without_rate_limit();
    let criteria = denkeeper_indexers::SearchCriteria {
        series: denkeeper_indexers::SeriesIds {
            tvdb_id: 5,
            ..denkeeper_indexers::SeriesIds::default()
        },
        is_anime: false,
        scene_titles: vec!["Series Title".to_owned()],
        season_scene_titles: Vec::new(),
        kind: denkeeper_indexers::SearchKind::Season { season: 5 },
    };
    let memo = denkeeper_indexers::SearchMemo::default();
    let first = indexer
        .search_memoized(&criteria, Some(&memo))
        .await
        .expect("search");
    let sent = memo.requests();
    assert!(sent >= 1, "the first search asks");
    let searches = |fake: &FakeIndexer| {
        fake.requests()
            .iter()
            .filter(|query| !query.contains("t=caps"))
            .count()
    };
    let before = searches(&fake);
    let again = indexer
        .search_memoized(&criteria, Some(&memo))
        .await
        .expect("search");
    assert_eq!(searches(&fake), before, "answered from memory");
    assert_eq!(memo.requests(), sent, "nothing more sent");
    assert_eq!(again.len(), first.len());
    indexer.search(&criteria).await.expect("search");
    assert!(searches(&fake) > before, "without a memo it asks again");
}

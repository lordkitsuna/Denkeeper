//! Search and feed URLs, with the cases of upstream's
//! `NewznabRequestGeneratorFixture`.

use denkeeper_indexers::Capabilities;
use denkeeper_indexers::Flavor;
use denkeeper_indexers::NewznabSettings;
use denkeeper_indexers::RequestChain;
use denkeeper_indexers::SearchCriteria;
use denkeeper_indexers::SearchKind;
use denkeeper_indexers::SeriesIds;
use denkeeper_indexers::recent_requests;
use denkeeper_indexers::search_requests;
use serde_json::json;

fn settings() -> NewznabSettings {
    let stored = json!({
        "baseUrl": "http://127.0.0.1:1234/",
        "categories": [1, 2],
        "animeCategories": [3, 4],
        "apiKey": "abcd",
    });
    NewznabSettings::from_stored(Flavor::Newznab, stored.as_object().expect("an object"))
        .expect("settings")
}

fn criteria(kind: SearchKind, titles: &[&str]) -> SearchCriteria {
    SearchCriteria {
        series: SeriesIds {
            tvdb_id: 20,
            tvrage_id: 10,
            tvmaze_id: 30,
            imdb_id: Some("t40".to_owned()),
            tmdb_id: 50,
        },
        is_anime: matches!(
            kind,
            SearchKind::AnimeEpisode { .. } | SearchKind::AnimeSeason { .. }
        ),
        scene_titles: titles.iter().map(|title| (*title).to_owned()).collect(),
        season_scene_titles: Vec::new(),
        kind,
    }
}

fn episode() -> SearchCriteria {
    criteria(
        SearchKind::SingleEpisode {
            season: 1,
            episode: 2,
        },
        &["Monkey Island"],
    )
}

fn season() -> SearchCriteria {
    criteria(SearchKind::Season { season: 1 }, &["Monkey Island"])
}

fn anime() -> SearchCriteria {
    criteria(
        SearchKind::AnimeEpisode {
            absolute: 100,
            season: 5,
            episode: 4,
        },
        &["Monkey+Island"],
    )
}

fn anime_season() -> SearchCriteria {
    criteria(
        SearchKind::AnimeSeason {
            season: 3,
            packs_first: false,
        },
        &["Monkey Island"],
    )
}

fn tv_params(params: &[&str]) -> Capabilities {
    Capabilities {
        tv_search_parameters: Some(params.iter().map(|param| (*param).to_owned()).collect()),
        ..Capabilities::default()
    }
}

/// The first URL of every paged request in tier `tier`.
fn tier(chain: &RequestChain, tier: usize) -> Vec<String> {
    chain.tiers[tier]
        .iter()
        .map(|request| request.urls().into_iter().next().expect("a page"))
        .collect()
}

/// The first URL of every paged request, all tiers.
fn all(chain: &RequestChain) -> Vec<String> {
    chain
        .all()
        .map(|request| request.urls().into_iter().next().expect("a page"))
        .collect()
}

fn search(capabilities: &Capabilities, criteria: &SearchCriteria) -> RequestChain {
    search_requests(&settings(), capabilities, 100, criteria)
}

#[test]
fn feed_uses_every_category_once() {
    let chain = recent_requests(&settings(), &Capabilities::default(), 100);
    let urls = all(&chain);
    assert_eq!(urls.len(), 1);
    assert!(urls[0].contains("&cat=1,2,3,4&"), "{urls:?}");

    let stored = json!({"baseUrl": "http://x", "categories": [1, 2, 3], "animeCategories": [3, 4]});
    let overlapping =
        NewznabSettings::from_stored(Flavor::Newznab, stored.as_object().expect("object"))
            .expect("settings");
    let urls = all(&recent_requests(
        &overlapping,
        &Capabilities::default(),
        100,
    ));
    assert!(
        urls[0].contains("&cat=1,2,3,4&"),
        "no duplicate categories: {urls:?}"
    );
    assert!(
        urls[0].starts_with("http://x/api?t=tvsearch&cat=1,2,3,4&extended=1&offset=0&limit=100"),
        "{urls:?}"
    );
}

#[test]
fn anime_search_uses_anime_categories_and_absolute_numbers() {
    let chain = search(&Capabilities::default(), &anime());
    let urls = all(&chain);
    assert_eq!(urls.len(), 2, "{urls:?}");
    assert!(urls.iter().all(|url| url.contains("&cat=3,4&")), "{urls:?}");
    assert!(
        urls[0].contains("?t=tvsearch&"),
        "ids by tvsearch: {urls:?}"
    );
    assert!(urls[1].contains("?t=search&"), "titles by search: {urls:?}");
    assert!(urls[0].contains("rid=10&q=100"), "{urls:?}");
    assert!(urls[1].contains("q=Monkey%20Island+100"), "{urls:?}");
}

#[test]
fn pages_follow_each_other_and_stop() {
    let chain = search(&Capabilities::default(), &anime());
    let pages = chain.tiers[0][0].urls();
    assert!(pages[0].contains("&offset=0&"), "{pages:?}");
    assert!(pages[1].contains("&offset=100&"), "{pages:?}");
    assert!(pages[2].contains("&offset=200&"), "{pages:?}");
    assert!(pages.len() < 500, "limited pages");
}

#[test]
fn anime_also_searches_standard_numbers_when_asked() {
    let stored = json!({"baseUrl": "http://127.0.0.1:1234/", "categories": [1, 2], "animeCategories": [3, 4],
                        "apiKey": "abcd", "animeStandardFormatSearch": true});
    let settings =
        NewznabSettings::from_stored(Flavor::Newznab, stored.as_object().expect("object"))
            .expect("settings");
    let urls = tier(
        &search_requests(&settings, &Capabilities::default(), 100, &anime()),
        0,
    );
    assert_eq!(urls.len(), 4, "{urls:?}");
    assert!(urls[0].contains("rid=10&q=100"), "{urls:?}");
    assert!(urls[1].contains("rid=10&season=5&ep=4"), "{urls:?}");
    assert!(urls[2].contains("q=Monkey%20Island+100"), "{urls:?}");
    assert!(
        urls[3].contains("q=Monkey%20Island&season=5&ep=4"),
        "{urls:?}"
    );

    let urls = tier(
        &search_requests(&settings, &Capabilities::default(), 100, &anime_season()),
        0,
    );
    assert_eq!(urls.len(), 2, "{urls:?}");
    assert!(urls[0].contains("rid=10&season=3"), "{urls:?}");
    assert!(urls[1].contains("q=Monkey%20Island&season=3"), "{urls:?}");

    let mut aliased = anime_season();
    aliased.season_scene_titles = vec!["Monkey Island".to_owned()];
    let urls = all(&search_requests(
        &settings,
        &Capabilities::default(),
        100,
        &aliased,
    ));
    assert_eq!(
        urls.iter().filter(|url| url.contains("q=")).count(),
        1,
        "{urls:?}"
    );
    assert!(
        urls.iter().any(|url| url.contains("?t=search&")
            && url.contains("q=Monkey%20Island")
            && !url.contains("season=")),
        "a season alias needs no season: {urls:?}"
    );

    let mut both = anime_season();
    both.scene_titles = vec![
        "Monkey Island".to_owned(),
        "Monkey Island Revenge".to_owned(),
    ];
    both.season_scene_titles = vec!["Monkey Island Revenge".to_owned()];
    let urls = all(&search_requests(
        &settings,
        &Capabilities::default(),
        100,
        &both,
    ));
    assert!(
        urls.iter()
            .any(|url| url.contains("q=Monkey%20Island&season=3")),
        "{urls:?}"
    );
    assert!(
        urls.iter()
            .any(|url| url.contains("q=Monkey%20Island%20Revenge") && !url.contains("season=")),
        "{urls:?}"
    );
}

#[test]
fn season_alias_without_standard_format_search() {
    let mut aliased = anime_season();
    aliased.season_scene_titles = vec!["Monkey Island".to_owned()];
    let urls = all(&search(&Capabilities::default(), &aliased));
    assert_eq!(urls.len(), 1, "{urls:?}");
    assert!(
        urls[0].contains("q=Monkey%20Island") && !urls[0].contains("season="),
        "{urls:?}"
    );
}

#[test]
fn ids_used_as_the_indexer_supports_them() {
    let urls = all(&search(&tv_params(&["q", "season", "ep"]), &episode()));
    assert_eq!(urls.len(), 1, "{urls:?}");
    assert!(
        !urls[0].contains("rid=10") && urls[0].contains("q=Monkey"),
        "no rid: {urls:?}"
    );

    let urls = tier(&search(&Capabilities::default(), &episode()), 0);
    assert_eq!(urls.len(), 1, "{urls:?}");
    assert!(urls[0].contains("rid=10"), "rid: {urls:?}");

    for (param, expected) in [
        ("tvdbid", "tvdbid=20"),
        ("tvmazeid", "tvmazeid=30"),
        ("imdbid", "imdbid=t40"),
        ("tmdbid", "tmdbid=50"),
    ] {
        let urls = tier(
            &search(&tv_params(&["q", param, "season", "ep"]), &episode()),
            0,
        );
        assert_eq!(urls.len(), 1, "{param}: {urls:?}");
        assert!(urls[0].contains(expected), "{param}: {urls:?}");
    }

    let urls = tier(
        &search(
            &tv_params(&["q", "tvdbid", "rid", "season", "ep"]),
            &episode(),
        ),
        0,
    );
    assert!(
        urls[0].contains("tvdbid=20") && !urls[0].contains("rid=10"),
        "tvdb first: {urls:?}"
    );
}

#[test]
fn aggregated_id_search() {
    let mut caps = tv_params(&["q", "tvdbid", "rid", "season", "ep"]);
    caps.supports_aggregate_id_search = true;
    let urls = tier(&search(&caps, &episode()), 0);
    assert_eq!(urls.len(), 1, "{urls:?}");
    assert!(
        urls[0].contains("tvdbid=20") && urls[0].contains("rid=10"),
        "{urls:?}"
    );

    let mut no_ids = tv_params(&["q", "season", "ep"]);
    no_ids.supports_aggregate_id_search = true;
    let chain = search(&no_ids, &episode());
    assert_eq!(chain.tiers.len(), 1, "{chain:?}");
    assert!(tier(&chain, 0)[0].contains("q="), "{chain:?}");

    let mut unknown = tv_params(&["q", "rid", "season", "ep"]);
    unknown.supports_aggregate_id_search = true;
    let mut criteria = episode();
    criteria.series.tvrage_id = 0;
    assert!(
        tier(&search(&unknown, &criteria), 0)[0].contains("q="),
        "no known ids: titles"
    );
}

#[test]
fn titles_are_the_second_tier() {
    let mut caps = tv_params(&["q", "title", "tvdbid", "rid", "season", "ep"]);
    caps.supports_aggregate_id_search = true;
    let chain = search(&caps, &episode());
    assert_eq!(chain.tiers.len(), 2, "{chain:?}");
    let second = tier(&chain, 1);
    assert!(
        !second[0].contains("tvdbid=20") && !second[0].contains("rid=10"),
        "{second:?}"
    );
    assert!(
        !second[0].contains("q=") && second[0].contains("title=Monkey%20Island"),
        "{second:?}"
    );

    let mut amp = episode();
    amp.scene_titles = vec!["Elith & Little".to_owned()];
    assert!(
        tier(&search(&caps, &amp), 1)[0].contains("title=Elith%20%26%20Little"),
        "escaped"
    );

    let mut q_caps = tv_params(&["q", "tvdbid", "rid", "season", "ep"]);
    q_caps.supports_aggregate_id_search = true;
    let chain = search(&q_caps, &episode());
    assert_eq!(chain.tiers.len(), 2, "{chain:?}");
    let second = tier(&chain, 1);
    assert!(
        !second[0].contains("tvdbid=20") && second[0].contains("q="),
        "{second:?}"
    );
}

#[test]
fn raw_engines_get_raw_titles() {
    let mut caps = tv_params(&["q", "season", "ep"]);
    caps.tv_text_search_engine = "raw".to_owned();
    let mut criteria = episode();
    criteria.scene_titles = vec!["Edith & Little".to_owned()];
    let chain = search(&caps, &criteria);
    assert_eq!(chain.tiers.len(), 1, "{chain:?}");
    let urls = tier(&chain, 0);
    assert!(urls[0].contains("q=Edith%20%26%20Little"), "{urls:?}");

    caps.tv_text_search_engine = "sphinx".to_owned();
    let urls = tier(&search(&caps, &criteria), 0);
    assert!(
        urls[0].contains("q=Edith%20and%20Little") && !urls[0].contains("%26"),
        "{urls:?}"
    );
}

#[test]
fn season_search_needs_only_the_season_parameter() {
    let urls = tier(
        &search(&tv_params(&["q", "tvdbid", "season"]), &season()),
        0,
    );
    assert_eq!(urls.len(), 1, "{urls:?}");
    assert!(urls[0].contains("tvdbid=20"), "{urls:?}");

    let chain = search(&tv_params(&["q", "tvdbid"]), &season());
    assert!(chain.tiers[0].is_empty(), "{chain:?}");
}

#[test]
fn anime_pack_queries_ignore_the_standard_format_setting() {
    let stored = json!({"baseUrl": "http://127.0.0.1:1234/", "categories": [1, 2], "animeCategories": [3, 4],
                        "apiKey": "abcd"});
    let settings =
        NewznabSettings::from_stored(Flavor::Newznab, stored.as_object().expect("object"))
            .expect("settings");
    let plain = all(&search_requests(
        &settings,
        &Capabilities::default(),
        100,
        &anime_season(),
    ));
    assert!(
        plain.is_empty(),
        "setting off, no season alias: nothing to send: {plain:?}"
    );
    let mut packs = anime_season();
    packs.kind = SearchKind::AnimeSeason {
        season: 3,
        packs_first: true,
    };
    let urls = tier(
        &search_requests(&settings, &Capabilities::default(), 100, &packs),
        0,
    );
    assert_eq!(urls.len(), 2, "{urls:?}");
    assert!(urls[0].contains("rid=10&season=3"), "{urls:?}");
    assert!(urls[1].contains("q=Monkey%20Island&season=3"), "{urls:?}");
}

/// The user's own query (D191): one plain text search, without the
/// series' ids or titles; nothing when the indexer has no `q`.
#[test]
fn a_text_search_sends_the_users_words() {
    let text = criteria(
        SearchKind::Text {
            query: " Possible Agents 1x01 PROPER ".to_owned(),
        },
        &["Possible Agents"],
    );
    let chain = search(&Capabilities::default(), &text);
    let urls = all(&chain);
    assert_eq!(urls.len(), 1, "{urls:?}");
    assert!(
        urls[0].contains("t=search") && urls[0].ends_with("&q=Possible+Agents+1x01+PROPER"),
        "{}",
        urls[0]
    );
    assert!(!urls[0].contains("tvdbid"), "{}", urls[0]);
    let none = Capabilities {
        search_parameters: Some(Vec::new()),
        ..Capabilities::default()
    };
    assert!(
        all(&search(&none, &text)).is_empty(),
        "an indexer with no search parameters gets no text search"
    );
}

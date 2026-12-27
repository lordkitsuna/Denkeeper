//! Radarr's movie search and feed URLs, with the cases of its
//! `NewznabRequestGeneratorFixture`.

use denkeeper_indexers::{
    Capabilities, Flavor, MovieSearchCriteria, NewznabSettings, RequestChain,
    movie_recent_requests, movie_search_requests, parse_capabilities,
};
use denkeeper_profiles::Library;
use serde_json::json;

fn settings(categories: &[i32]) -> NewznabSettings {
    let stored = json!({
        "baseUrl": "http://127.0.0.1:1234/",
        "categories": categories,
        "apiKey": "abcd",
    });
    NewznabSettings::from_stored_for(
        Flavor::Newznab,
        Library::Movies,
        stored.as_object().expect("an object"),
    )
    .expect("settings")
}

fn star_wars() -> MovieSearchCriteria {
    MovieSearchCriteria {
        tmdb_id: 11,
        imdb_id: Some("tt0076759".to_owned()),
        year: 1977,
        scene_titles: vec!["Star Wars".to_owned()],
    }
}

fn movie_params(params: &[&str], aggregate: bool) -> Capabilities {
    Capabilities {
        movie_search_parameters: Some(params.iter().map(|param| (*param).to_owned()).collect()),
        supports_aggregate_movie_id_search: aggregate,
        ..Capabilities::default()
    }
}

fn first_urls(chain: &RequestChain) -> Vec<String> {
    chain
        .tiers
        .iter()
        .filter_map(|tier| tier.first())
        .map(|request| request.urls()[0].clone())
        .collect()
}

#[test]
fn the_feed_uses_the_categories_once() {
    let chain = movie_recent_requests(&settings(&[1, 2, 2, 3]), &Capabilities::default(), 100);
    assert_eq!(
        first_urls(&chain),
        ["http://127.0.0.1:1234/api?t=movie&cat=1,2,3&extended=1&apikey=abcd&offset=0&limit=100"]
    );
}

#[test]
fn searches_page_and_stop() {
    let chain = movie_search_requests(
        &settings(&[1, 2]),
        &Capabilities::default(),
        100,
        &star_wars(),
    );
    assert_eq!(chain.tiers.len(), 2);
    let urls = chain.tiers[0][0].urls();
    assert!(
        urls[1].contains("&offset=100&") && urls[2].contains("&offset=200&"),
        "each page starts a hundred results on: {urls:?}"
    );
    assert!(
        urls.len() < 500,
        "paging stops at the limit: {} pages",
        urls.len()
    );
}

#[test]
fn ids_are_searched_as_the_indexer_allows() {
    let settings = settings(&[1, 2]);
    let search = |params: &[&str], aggregate: bool, criteria: &MovieSearchCriteria| {
        first_urls(&movie_search_requests(
            &settings,
            &movie_params(params, aggregate),
            100,
            criteria,
        ))
    };
    let urls = search(&["q"], false, &star_wars());
    assert_eq!(urls.len(), 1);
    assert!(
        !urls[0].contains("imdbid=0076759") && urls[0].contains("q=Star"),
        "an indexer without imdbid gets the title instead: {urls:?}"
    );
    assert!(
        search(&["q", "imdbid"], false, &star_wars())[0].contains("imdbid=0076759"),
        "an indexer with imdbid is searched by it"
    );
    assert!(
        search(&["q", "tmdbid"], false, &star_wars())[0].contains("tmdbid=11"),
        "an indexer with tmdbid is searched by it"
    );
    let preferred = search(&["q", "tmdbid", "imdbid"], false, &star_wars());
    assert!(
        preferred[0].contains("tmdbid=11") && !preferred[0].contains("imdbid"),
        "TMDB's id is preferred to IMDb's: {preferred:?}"
    );
    let aggregated = search(&["q", "tmdbid", "imdbid"], true, &star_wars());
    assert!(
        aggregated[0].ends_with("&tmdbid=11&imdbid=0076759"),
        "{}",
        aggregated[0]
    );
    assert!(
        aggregated[1].contains("q=Star%20Wars%201977") && !aggregated[1].contains("tmdbid"),
        "the second search is by title and year, without ids: {aggregated:?}"
    );
    let no_ids = search(&["q"], true, &star_wars());
    assert_eq!(no_ids.len(), 1);
    assert!(
        no_ids[0].contains("q="),
        "without id parameters the search is by text: {no_ids:?}"
    );
    let mut unknown = star_wars();
    unknown.imdb_id = None;
    assert!(
        search(&["q", "imdbid"], true, &unknown)[0].contains("q="),
        "a movie without its IMDb id falls back to text"
    );
}

#[test]
fn titles_are_cleaned_or_raw_and_the_year_may_go() {
    let criteria = MovieSearchCriteria {
        tmdb_id: 123,
        imdb_id: None,
        year: 2021,
        scene_titles: vec!["Some Movie & Title: Words".to_owned()],
    };
    let mut capabilities = movie_params(&["q"], false);
    let clean = first_urls(&movie_search_requests(
        &settings(&[1]),
        &capabilities,
        100,
        &criteria,
    ));
    assert!(
        clean[0].contains("q=Some%20Movie%20and%20Title%20Words%202021"),
        "{}",
        clean[0]
    );
    capabilities.text_search_engine = "raw".to_owned();
    let raw = first_urls(&movie_search_requests(
        &settings(&[1]),
        &capabilities,
        100,
        &criteria,
    ));
    assert!(
        raw[0].contains("q=Some%20Movie%20%26%20Title%3A%20Words"),
        "{}",
        raw[0]
    );
    let mut stored = json!({"baseUrl": "http://x", "categories": [1], "removeYear": true});
    let no_year = NewznabSettings::from_stored_for(
        Flavor::Newznab,
        Library::Movies,
        stored.as_object_mut().expect("an object"),
    )
    .expect("settings");
    let urls = first_urls(&movie_search_requests(
        &no_year,
        &capabilities,
        100,
        &criteria,
    ));
    assert!(
        urls[0].ends_with("q=Some%20Movie%20%26%20Title%3A%20Words"),
        "{}",
        urls[0]
    );
}

#[test]
fn movie_search_capabilities_are_read() {
    let caps = parse_capabilities(
        r#"<caps><searching><search available="yes" supportedParams="q"/>
        <movie-search available="yes" supportedParams="q,imdbid,tmdbid" searchEngine="raw"/></searching></caps>"#,
    )
    .expect("caps");
    assert_eq!(
        caps.movie_search_parameters.as_deref(),
        Some(["q".to_owned(), "imdbid".to_owned(), "tmdbid".to_owned()].as_slice())
    );
    assert!(
        caps.supports_aggregate_movie_id_search,
        "the capabilities allow both ids in one search"
    );
    assert_eq!(caps.movie_text_search_engine, "raw");
    let none =
        parse_capabilities(r#"<caps><searching><movie-search available="no"/></searching></caps>"#)
            .expect("caps");
    assert_eq!(none.movie_search_parameters, None);
}

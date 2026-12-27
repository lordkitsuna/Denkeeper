//! Radarr's movie lists (D160) against small fake servers.
#![allow(clippy::unwrap_used)]

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::get;
use denkeeper_importlists::{MovieImportList, find_movie_implementation};
use serde_json::{Map, Value, json};

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://127.0.0.1:{port}")
}

fn settings(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

async fn fake_radarr() -> String {
    serve(
        Router::new()
            .route(
                "/api/v3/movie",
                get(|headers: HeaderMap| async move {
                    if headers.get("X-Api-Key").and_then(|v| v.to_str().ok()) != Some("key") {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    axum::Json(json!([
                        {"title": "Kept", "tmdbId": 11, "year": 1977, "qualityProfileId": 1,
                         "path": "/movies/Kept (1977)", "tags": [5]},
                        {"title": "Other profile", "tmdbId": 12, "qualityProfileId": 2,
                         "path": "/movies/x", "tags": [5]},
                        {"title": "Other tag", "tmdbId": 13, "qualityProfileId": 1,
                         "path": "/movies/y", "tags": [6]},
                        {"title": "Other root", "tmdbId": 14, "qualityProfileId": 1,
                         "path": "/kids/z", "tags": [5]}
                    ]))
                    .into_response()
                }),
            )
            .route(
                "/api/v3/tag",
                get(|| async {
                    axum::Json(json!([{"id": 6, "label": "b"}, {"id": 5, "label": "a"}]))
                }),
            ),
    )
    .await
}

#[tokio::test]
async fn a_radarr_list_filters_its_movies() {
    let url = fake_radarr().await;
    let list = MovieImportList::new(
        "RadarrImport",
        &settings(json!({"baseUrl": format!("{url}/"), "apiKey": "key",
                         "profileIds": [1], "tagIds": [5], "rootFolderPaths": ["/MOVIES"]})),
    )
    .unwrap();
    let items = list.fetch().await.unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        (items[0].title.as_str(), items[0].tmdb_id, items[0].year),
        ("Kept", 11, 1977)
    );
    assert!(
        list.test().await.is_empty(),
        "a reachable Radarr list passes the test"
    );
    assert_eq!(
        list.action("getTags").await,
        json!({"options": [{"value": 5, "name": "a"}, {"value": 6, "name": "b"}]})
    );

    let wrong = MovieImportList::new(
        "radarrimport",
        &settings(json!({"baseUrl": url, "apiKey": "x"})),
    )
    .unwrap();
    assert_eq!(wrong.test().await[0].message, "API Key is invalid");
    assert_eq!(
        MovieImportList::new("RadarrImport", &settings(json!({})))
            .unwrap()
            .action("getTags")
            .await,
        json!({"devices": []})
    );
    let failures = find_movie_implementation("RadarrImport")
        .unwrap()
        .validate(&settings(json!({"baseUrl": "ftp://x", "apiKey": ""})));
    let messages: Vec<&str> = failures.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "must be valid URL that starts with http(s)://",
            "'Api Key' must not be empty."
        ]
    );
}

#[tokio::test]
async fn url_lists_read_json_and_feeds() {
    let url = serve(
        Router::new()
            .route(
                "/custom",
                get(|| async { axum::Json(json!([{"id": 603}, {"id": 0}])) }),
            )
            .route(
                "/stevenlu",
                get(|| async { axum::Json(json!([{"title": "Heat", "imdb_id": "tt0113277"}])) }),
            )
            .route(
                "/rss",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "application/rss+xml")],
                        "<rss><channel><item><title>Heat (1995)</title></item></channel></rss>",
                    )
                }),
            )
            .route(
                "/empty",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "application/rss+xml")],
                        "<rss><channel></channel></rss>",
                    )
                }),
            )
            .route(
                "/html",
                get(|| async { ([(header::CONTENT_TYPE, "text/html")], "<html></html>") }),
            ),
    )
    .await;
    let list = |implementation: &str, key: &str, path: &str| {
        MovieImportList::new(
            implementation,
            &settings(json!({ key: format!("{url}{path}") })),
        )
        .unwrap()
    };
    let custom = list("RadarrListImport", "url", "/custom")
        .fetch()
        .await
        .unwrap();
    assert_eq!(custom.iter().map(|i| i.tmdb_id).collect::<Vec<_>>(), [603]);
    let stevenlu = list("StevenLuImport", "link", "/stevenlu");
    assert_eq!(
        stevenlu.fetch().await.unwrap()[0].imdb_id.as_deref(),
        Some("tt0113277")
    );
    assert!(
        stevenlu.test().await.is_empty(),
        "a reachable StevenLu list passes the test"
    );
    let rss = list("RSSImport", "link", "/rss").fetch().await.unwrap();
    assert_eq!((rss[0].title.as_str(), rss[0].year), ("Heat", 1995));

    let empty = list("RSSImport", "link", "/empty").test().await;
    assert!(
        empty[0].is_warning,
        "an empty feed is only a warning: {empty:?}"
    );
    assert!(
        empty[0].message.starts_with("No results were returned"),
        "an empty feed says it returned nothing: {empty:?}"
    );
    let html = list("PlexRssImport", "url", "/html").test().await;
    assert!(
        html[0].message.contains("List responded with html content"),
        "{html:?}"
    );
    let gone = list("RadarrListImport", "url", "/gone").test().await;
    assert!(
        gone[0].message.contains("unexpected StatusCode [404]"),
        "{gone:?}"
    );
    assert!(
        MovieImportList::new("TraktListImport", &Map::new()).is_err(),
        "a list kind Denkeeper lacks is refused"
    );
}

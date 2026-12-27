//! The lists against small fake servers.
#![allow(clippy::unwrap_used)]

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use denkeeper_importlists::{ImportList, find_implementation};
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

fn keyed(headers: &HeaderMap) -> bool {
    headers.get("X-Api-Key").and_then(|v| v.to_str().ok()) == Some("key")
}

async fn fake_sonarr() -> String {
    serve(
        Router::new()
            .route(
                "/api/v3/series",
                get(|headers: HeaderMap| async move {
                    if !keyed(&headers) {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    axum::Json(json!([
                        {"title": "Kept", "tvdbId": 1, "qualityProfileId": 1, "languageProfileId": 1,
                         "rootFolderPath": "/tv/", "tags": [5],
                         "seasons": [{"seasonNumber": 1, "monitored": true}, {"seasonNumber": 2, "monitored": false}]},
                        {"title": "Other profile", "tvdbId": 2, "qualityProfileId": 2, "rootFolderPath": "/tv/", "tags": [5]},
                        {"title": "Other tag", "tvdbId": 3, "qualityProfileId": 1, "rootFolderPath": "/tv/", "tags": [6]},
                        {"title": "Other root", "tvdbId": 4, "qualityProfileId": 1, "rootFolderPath": "/anime/", "tags": [5]}
                    ]))
                    .into_response()
                }),
            )
            .route(
                "/api/v3/qualityprofile",
                get(|| async { axum::Json(json!([{"id": 2, "name": "b"}, {"id": 1, "name": "A"}])) }),
            ),
    )
    .await
}

#[tokio::test]
async fn a_sonarr_list_filters_and_syncs_seasons() {
    let url = fake_sonarr().await;
    let list = ImportList::new(
        "SonarrImport",
        &settings(
            json!({"baseUrl": format!("{url}/"), "apiKey": "key", "syncSeasonMonitoring": true,
                         "profileIds": [1], "tagIds": [5], "rootFolderPaths": ["/TV"]}),
        ),
    )
    .unwrap();
    let items = list.fetch().await.unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!((items[0].title.as_str(), items[0].tvdb_id), ("Kept", 1));
    assert_eq!(items[0].seasons.len(), 2);
    assert!(
        list.test().await.is_empty(),
        "a reachable Sonarr list passes the test"
    );
    assert_eq!(
        list.action("getProfiles").await,
        json!({"options": [{"value": 1, "name": "A"}, {"value": 2, "name": "b"}]})
    );

    let wrong = ImportList::new(
        "SonarrImport",
        &settings(json!({"baseUrl": url, "apiKey": "nope"})),
    )
    .unwrap();
    assert_eq!(wrong.test().await[0].message, "API Key is invalid");
    let implementation = find_implementation("sonarrimport").unwrap();
    let failures = implementation.validate(&settings(json!({"baseUrl": "ftp://x", "apiKey": ""})));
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
async fn a_custom_list_reads_its_json() {
    let url = serve(Router::new().route(
        "/list",
        get(|| async {
            axum::Json(json!([
                {"title": "One", "tvdbId": 10},
                {"tmdbId": 20, "imdbId": "tt0000020"},
                {"title": "One", "tvdbId": 10}
            ]))
        }),
    ))
    .await;
    let list = ImportList::new(
        "CustomImport",
        &settings(json!({"baseUrl": format!("{url}/list")})),
    )
    .unwrap();
    let items = list.fetch().await.unwrap();
    assert_eq!(items.len(), 2, "duplicates go");
    assert_eq!(items[1].title, "TvdbId: 0");
    assert_eq!(items[1].imdb_id.as_deref(), Some("tt0000020"));
    let missing = ImportList::new(
        "CustomImport",
        &settings(json!({"baseUrl": format!("{url}/gone")})),
    )
    .unwrap();
    assert_eq!(
        missing.test().await[0].message,
        "Unable to make the request to that URL. StatusCode: 404"
    );
}

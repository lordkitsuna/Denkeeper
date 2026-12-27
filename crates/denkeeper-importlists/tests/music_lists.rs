//! Lidarr's music lists (D177) against small fake servers.
#![allow(clippy::unwrap_used)]

use axum::Router;
use axum::extract::RawQuery;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use denkeeper_importlists::{MusicImportList, MusicListItem, find_music_implementation};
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

fn item(
    artist: Option<&str>,
    mbid: Option<&str>,
    album: Option<&str>,
    album_mbid: Option<&str>,
) -> MusicListItem {
    MusicListItem {
        artist: artist.map(str::to_owned),
        artist_mbid: mbid.map(str::to_owned),
        album: album.map(str::to_owned),
        album_mbid: album_mbid.map(str::to_owned),
    }
}

fn keyed(headers: &HeaderMap) -> bool {
    headers.get("X-Api-Key").and_then(|v| v.to_str().ok()) == Some("key")
}

async fn fake_lidarr() -> String {
    serve(
        Router::new()
            .route(
                "/api/v1/artist",
                get(|headers: HeaderMap| async move {
                    if !keyed(&headers) {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    axum::Json(json!([
                        {"id": 1, "artistName": "Kept", "foreignArtistId": "a1", "monitored": true,
                         "qualityProfileId": 1, "rootFolderPath": "/music/", "tags": [5]},
                        {"id": 2, "artistName": "Unmonitored", "foreignArtistId": "a2", "monitored": false,
                         "qualityProfileId": 1, "rootFolderPath": "/music/", "tags": [5]},
                        {"id": 3, "artistName": "Other tag", "foreignArtistId": "a3", "monitored": true,
                         "qualityProfileId": 1, "rootFolderPath": "/music/", "tags": [6]}
                    ]))
                    .into_response()
                }),
            )
            .route(
                "/api/v1/album",
                get(|headers: HeaderMap| async move {
                    if !keyed(&headers) {
                        return StatusCode::UNAUTHORIZED.into_response();
                    }
                    axum::Json(json!([
                        {"artistId": 1, "title": "One", "foreignAlbumId": "r1", "monitored": true},
                        {"artistId": 1, "title": "Skipped", "foreignAlbumId": "r2", "monitored": false},
                        {"artistId": 2, "title": "Two", "foreignAlbumId": "r3", "monitored": true},
                        {"artistId": 3, "title": "Three", "foreignAlbumId": "r4", "monitored": true}
                    ]))
                    .into_response()
                }),
            )
            .route(
                "/api/v1/qualityprofile",
                get(|| async { axum::Json(json!([{"id": 2, "name": "b"}, {"id": 1, "name": "A"}])) }),
            ),
    )
    .await
}

#[tokio::test]
async fn a_lidarr_list_gives_monitored_albums_of_monitored_artists() {
    let url = fake_lidarr().await;
    let list = MusicImportList::new(
        "LidarrImport",
        &settings(json!({"baseUrl": format!("{url}/"), "apiKey": "key", "tagIds": [5]})),
    )
    .unwrap();
    assert_eq!(
        list.fetch().await.unwrap(),
        [item(Some("Kept"), Some("a1"), Some("One"), Some("r1"))]
    );
    assert!(
        list.test().await.is_empty(),
        "a reachable Lidarr list passes the test"
    );
    assert_eq!(
        list.action("getProfiles").await,
        json!({"options": [{"value": 1, "name": "A"}, {"value": 2, "name": "b"}]})
    );
    let wrong = MusicImportList::new(
        "lidarrimport",
        &settings(json!({"baseUrl": url, "apiKey": "x"})),
    )
    .unwrap();
    assert_eq!(wrong.test().await[0].message, "API Key is invalid");
    let implementation = find_music_implementation("LidarrImport").unwrap();
    let failures = implementation.validate(&settings(json!({"baseUrl": "nope", "apiKey": ""})));
    assert_eq!(
        failures
            .iter()
            .map(|f| f.message.as_str())
            .collect::<Vec<_>>(),
        [
            "must be valid URL that starts with http(s)://",
            "'Api Key' must not be empty."
        ]
    );
}

#[tokio::test]
async fn custom_and_headphones_lists_give_artists() {
    let url = serve(
        Router::new()
            .route(
                "/list",
                get(|| async {
                    axum::Json(json!([{"MusicBrainzId": "a1"}, {"MusicBrainzId": "a1"}, {"MusicBrainzId": "a2"}]))
                }),
            )
            .route("/locked", get(|| async { StatusCode::UNAUTHORIZED }))
            .route(
                "/hp/api",
                get(|RawQuery(query): RawQuery| async move {
                    if query.as_deref() != Some("cmd=getIndex&apikey=k") {
                        return StatusCode::BAD_REQUEST.into_response();
                    }
                    axum::Json(json!([{"ArtistName": "Band", "ArtistId": "a3"}])).into_response()
                }),
            ),
    )
    .await;
    let custom = MusicImportList::new(
        "CustomImport",
        &settings(json!({"baseUrl": format!("{url}/list")})),
    )
    .unwrap();
    assert_eq!(
        custom.fetch().await.unwrap(),
        [
            item(None, Some("a1"), None, None),
            item(None, Some("a2"), None, None)
        ],
        "one of each"
    );
    let locked = MusicImportList::new(
        "CustomImport",
        &settings(json!({"baseUrl": format!("{url}/locked")})),
    )
    .unwrap();
    assert_eq!(
        locked.test().await[0].message,
        "It seems we are unauthorized to make this request."
    );
    let headphones = MusicImportList::new(
        "HeadphonesImport",
        &settings(json!({"baseUrl": format!("{url}/hp/"), "apiKey": "k"})),
    )
    .unwrap();
    assert_eq!(
        headphones.fetch().await.unwrap(),
        [item(Some("Band"), Some("a3"), None, None)]
    );
    assert!(
        headphones.test().await.is_empty(),
        "a reachable Headphones list passes the test"
    );
    let refused = MusicImportList::new(
        "HeadphonesImport",
        &settings(json!({"baseUrl": format!("{url}/hp/"), "apiKey": "wrong"})),
    )
    .unwrap();
    assert_eq!(
        refused.test().await[0].message,
        "Unable to connect to import list. Import List API call resulted in an unexpected StatusCode [400]"
    );
}

#[tokio::test]
async fn last_fm_lists_read_its_answers() {
    let url = serve(Router::new().route(
        "/2.0/",
        get(|RawQuery(query): RawQuery| async move {
            let query = query.unwrap_or_default();
            if !query.contains("api_key=k") {
                return (
                    StatusCode::FORBIDDEN,
                    axum::Json(json!({"error": 10, "message": "Invalid API key"})),
                )
                    .into_response();
            }
            if query.contains("method=tag.gettopartists") {
                return axum::Json(json!({"topartists": {"artist": []}})).into_response();
            }
            axum::Json(json!({"topartists": {"artist": [
                {"name": "A", "mbid": "a1"}, {"name": "B", "mbid": ""}
            ]}}))
            .into_response()
        }),
    ))
    .await;
    let base = format!("{url}/2.0/");
    let user = MusicImportList::new(
        "LastFmUser",
        &settings(json!({"baseUrl": base, "userId": "me", "apiKey": "k"})),
    )
    .unwrap();
    assert_eq!(
        user.fetch().await.unwrap(),
        [
            item(Some("A"), Some("a1"), None, None),
            item(Some("B"), None, None, None)
        ]
    );
    let tag = MusicImportList::new(
        "LastFmTag",
        &settings(json!({"baseUrl": base, "tagId": "rock", "apiKey": "k"})),
    )
    .unwrap();
    assert_eq!(
        tag.test().await[0].message,
        "No results were returned from your import list, please check your settings."
    );
    let wrong = MusicImportList::new(
        "LastFmUser",
        &settings(json!({"baseUrl": base, "userId": "me", "apiKey": "x"})),
    )
    .unwrap();
    assert_eq!(
        wrong.test().await[0].message,
        "Unable to connect to import list. Last.fm API call returned an error: Code 10, Message 'Invalid API key'"
    );
}

#[test]
fn musicbrainz_series_is_read_by_the_server() {
    let list = MusicImportList::new(
        "MusicBrainzSeries",
        &settings(json!({"seriesId": " 4b5f2897-9b05-4799-b895-6620e27143e7 "})),
    )
    .unwrap();
    assert_eq!(
        list.musicbrainz_series(),
        Some("4b5f2897-9b05-4799-b895-6620e27143e7")
    );
    assert!(
        MusicImportList::new("SpotifyPlaylist", &Map::new()).is_err(),
        "a list kind Denkeeper lacks is refused"
    );
}

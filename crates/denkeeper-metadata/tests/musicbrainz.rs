//! The MusicBrainz client and the artist fetch against a fake MusicBrainz
//! (D177): pacing aside, the requests Lidarr's mapping needs, paging,
//! the metadata profile's filter, retries and the User-Agent.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_metadata::musicbrainz::mb_client::{MusicBrainzClient, MusicBrainzError};
use denkeeper_metadata::{
    AlbumFilter, SeriesAlbum, artist_details, search_albums_by, search_artists, series_albums,
};
use serde_json::json;

const ARTIST: &str = "11111111-2222-3333-4444-555555555555";

fn client(fake: &FakeMusicBrainz) -> MusicBrainzClient {
    MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap()
}

fn track(id: &str, position: i32, artist: &str) -> serde_json::Value {
    json!({"id": id, "number": position.to_string(), "title": format!("Song {id}"),
           "position": position, "length": 180000, "recording": {"id": format!("rec-{id}")},
           "artist-credit": [{"artist": {"id": artist, "name": if artist == ARTIST { "Made Up Band" } else { "Guest" }}}]})
}

fn standard() -> AlbumFilter {
    AlbumFilter {
        primary_types: vec!["Album".to_owned()],
        secondary_types: vec!["Studio".to_owned()],
        release_statuses: vec!["Official".to_owned()],
    }
}

#[tokio::test]
async fn an_artist_comes_with_the_albums_its_profile_wants() {
    let fake = FakeMusicBrainz::start().await;
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band", "sort-name": "Band, Made Up", "type": "Group",
               "life-span": {"ended": true}, "aliases": [{"name": "MUB"}],
               "genres": [{"name": "rock", "count": 3}, {"name": "pop", "count": 5}],
               "rating": {"value": 4.5, "votes-count": 2},
               "relations": [{"type": "official homepage", "url": {"resource": "https://band.invalid/"}}]}),
    );
    // Two pages of release groups: the count says there's more.
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 4, "release-group-offset": 0, "release-groups": [
            {"id": "a1", "title": "First Album", "primary-type": "Album", "secondary-types": [],
             "first-release-date": "2001-05-01"},
            {"id": "a2", "title": "A Single", "primary-type": "Single", "secondary-types": []}
        ]}),
    );
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=2"),
        json!({"release-group-count": 4, "release-group-offset": 2, "release-groups": [
            {"id": "a3", "title": "Bootlegs Only", "primary-type": "Album", "secondary-types": []},
            {"id": "a4", "title": "Their Album, Featuring Us", "primary-type": "Album",
             "artist-credit": [{"artist": {"id": "guest-id"}}, {"artist": {"id": ARTIST}}]}
        ]}),
    );
    // g1's releases over two pages (a page ends at 500 tracks).
    let inc = "inc=media+recordings+artist-credits+labels&limit=100";
    fake.serve(
        &format!("/release?{inc}&offset=0&release-group=a1"),
        json!({"release-count": 2, "release-offset": 0, "releases": [
            {"id": "r1", "title": "First Album", "status": "Official", "date": "2001-05-01",
             "media": [{"position": 1, "format": "CD", "tracks": [track("t1", 1, ARTIST)]}]}
        ]}),
    );
    fake.serve(
        &format!("/release?{inc}&offset=1&release-group=a1"),
        json!({"release-count": 2, "release-offset": 1, "releases": [
            {"id": "r2", "title": "First Album (Deluxe)", "status": "Official",
             "media": [{"position": 1, "format": "Digital Media",
                        "tracks": [track("t2", 1, ARTIST), track("t3", 2, "guest-id")]}]}
        ]}),
    );
    fake.serve(
        &format!("/release?{inc}&offset=0&release-group=a3"),
        json!({"release-count": 1, "release-offset": 0, "releases": [
            {"id": "r3", "title": "Bootlegs Only", "status": "Bootleg",
             "media": [{"position": 1, "format": "CD", "tracks": [track("t4", 1, ARTIST)]}]}
        ]}),
    );
    fake.fail_next(&[StatusCode::SERVICE_UNAVAILABLE]);

    let details = artist_details(&client(&fake), ARTIST, &standard())
        .await
        .unwrap_or_else(|error| panic!("{error}: {:?}", fake.seen()));
    let artist = &details.artist;
    assert_eq!(
        (
            artist.name.as_str(),
            artist.sort_name.as_str(),
            artist.ended
        ),
        ("Made Up Band", "Band, Made Up", true)
    );
    assert_eq!(artist.genres, ["pop", "rock"], "most voted first");
    assert_eq!(artist.rating, Some(4.5));
    assert_eq!(
        artist.links,
        [(
            "official homepage".to_owned(),
            "https://band.invalid/".to_owned()
        )]
    );
    let titles: Vec<&str> = details.albums.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(
        titles,
        ["First Album"],
        "no single, no bootleg-only album, no album another artist leads"
    );
    let album = &details.albums[0];
    assert_eq!(
        album
            .releases
            .iter()
            .map(|r| (r.foreign_release_id.as_str(), r.monitored))
            .collect::<Vec<_>>(),
        [("r1", false), ("r2", true)]
    );
    assert_eq!(
        details
            .credited
            .iter()
            .map(|a| a.foreign_artist_id.as_str())
            .collect::<Vec<_>>(),
        ["guest-id"]
    );
    let seen = fake.seen();
    assert!(
        seen.iter().all(|s| s.user_agent.starts_with("Denkeeper/")),
        "{seen:?}"
    );
    assert!(
        !seen.iter().any(|s| s.key.contains("release-group=a2")),
        "an unwanted album's releases aren't fetched"
    );
    assert_eq!(seen.len(), 7, "the 503 was retried once: {seen:?}");
}

#[tokio::test]
async fn searching_takes_text_or_an_id() {
    let fake = FakeMusicBrainz::start().await;
    fake.serve(
        "/artist?limit=25&query=ac\\/dc",
        json!({"artists": [{"id": "a", "name": "AC/DC", "score": 100}]}),
    );
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band"}),
    );
    let client = client(&fake);
    let found = search_artists(&client, "AC/DC").await.unwrap();
    assert_eq!(found[0].name, "AC/DC");
    let by_id = search_artists(&client, &format!("lidarr:{ARTIST}"))
        .await
        .unwrap();
    assert_eq!(by_id[0].sort_name, "Made Up Band", "no sort name: the name");
    let unknown = search_artists(&client, "mbid:99999999-2222-3333-4444-555555555555")
        .await
        .unwrap();
    assert!(
        unknown.is_empty(),
        "an unknown MusicBrainz id finds no artist: {unknown:?}"
    );
    assert!(
        search_artists(&client, "lidarr:nope")
            .await
            .unwrap()
            .is_empty(),
        "a malformed lidarr: id finds nothing"
    );
}

#[tokio::test]
async fn series_and_album_searches_for_the_music_lists() {
    let fake = FakeMusicBrainz::start().await;
    let series = "99999999-8888-7777-6666-555555555555";
    fake.serve(
        &format!("/series/{series}?inc=release-group-rels"),
        json!({"id": series, "name": "Best Of", "relations": [
            {"type": "part of", "release_group": {"id": "g1", "title": "One"}},
            {"type": "part of", "url": {"resource": "https://example.invalid/"}},
            {"type": "part of", "release_group": {"id": "g2", "title": "Two"}}
        ]}),
    );
    fake.serve(
        "/release-group?limit=25&query=releasegroup:(first) AND artist:(made up band)",
        json!({"release-groups": [{"id": "g1", "title": "First",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}]}),
    );
    fake.serve(
        "/release-group?limit=25&query=first",
        json!({"release-groups": []}),
    );
    let client = client(&fake);
    assert_eq!(
        series_albums(&client, series).await.unwrap(),
        [
            SeriesAlbum {
                foreign_album_id: "g1".to_owned(),
                title: "One".to_owned()
            },
            SeriesAlbum {
                foreign_album_id: "g2".to_owned(),
                title: "Two".to_owned()
            },
        ]
    );
    let found = search_albums_by(&client, "First", Some("Made Up Band"))
        .await
        .unwrap();
    assert_eq!(found[0].artist.as_ref().unwrap().foreign_artist_id, ARTIST);
    assert!(
        search_albums_by(&client, "First", None)
            .await
            .unwrap()
            .is_empty(),
        "an album search without an artist finds nothing"
    );
    assert!(
        series_albums(&client, "11111111-0000-0000-0000-000000000000")
            .await
            .is_err(),
        "a series MusicBrainz lacks is an error"
    );
}

/// A pasted link's kind is kept (D192): a release group's link in an
/// artist search finds the artist it credits; an artist's link in an
/// album search asks nothing.
#[tokio::test]
async fn a_links_kind_says_what_it_names() {
    const GROUP: &str = "22222222-3333-4444-5555-666666666666";
    let fake = FakeMusicBrainz::start().await;
    fake.serve(
        &format!("/release-group/{GROUP}?inc=artist-credits"),
        json!({"id": GROUP, "title": "First", "primary-type": "Album",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band", "sort-name": "Band, Made Up"}),
    );
    let client = client(&fake);
    let found = search_artists(
        &client,
        &format!("https://musicbrainz.org/release-group/{GROUP}"),
    )
    .await
    .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].foreign_artist_id, ARTIST);
    assert_eq!(found[0].sort_name, "Band, Made Up", "the artist itself");
    let asked = fake.seen().len();
    let albums = denkeeper_metadata::search_albums(
        &client,
        &format!("https://musicbrainz.org/artist/{ARTIST}"),
    )
    .await
    .unwrap();
    assert!(
        albums.is_empty(),
        "an artist's link names no album: {albums:?}"
    );
    assert_eq!(fake.seen().len(), asked, "no request for an artist's link");
}

/// A mirror's 404 is a removal only in MusicBrainz's own words; any
/// other is a failed request, so a refresh marks nothing deleted (D192).
#[tokio::test]
async fn a_mirrors_bare_404_is_no_removal() {
    let fake = FakeMusicBrainz::start().await;
    let client = client(&fake);
    let unknown = client.artist(ARTIST).await;
    assert!(
        matches!(unknown, Err(MusicBrainzError::NotFound(_))),
        "{unknown:?}"
    );
    fake.fail_next(&[StatusCode::NOT_FOUND]);
    let bare = client.artist(ARTIST).await;
    assert!(
        matches!(bare, Err(MusicBrainzError::Status { status: 404, .. })),
        "{bare:?}"
    );
}

/// A mirror follows no redirect to another host: an unpaced client must
/// never end up asking musicbrainz.org (D192).
#[tokio::test]
async fn a_mirror_follows_no_redirect_elsewhere() {
    let fake = FakeMusicBrainz::start().await;
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band"}),
    );
    // The same fake under another name: a different host.
    let elsewhere = fake.root_url().replace("127.0.0.1", "localhost");
    let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let path = uri.path_and_query().map_or("/", |path| path.as_str());
        let target = format!("{elsewhere}{path}");
        async move { axum::response::Redirect::temporary(&target) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/ws/2", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mirror = MusicBrainzClient::with_base_url(base_url, Duration::ZERO).unwrap();
    let refused = mirror.artist(ARTIST).await;
    assert!(
        matches!(&refused, Err(MusicBrainzError::Request { source, .. }) if source.is_redirect()),
        "{refused:?}"
    );
    assert!(fake.seen().is_empty(), "the other host was never asked");
}

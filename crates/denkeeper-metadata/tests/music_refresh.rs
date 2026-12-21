//! Artists refreshed from a fake MusicBrainz into a real PostgreSQL 19
//! (D177): albums, releases and tracks written, track artists noted,
//! albums gone removed, new ones monitored by the artist's rule, the
//! user's release choice kept. Run:
//! DATABASE_URL=postgres://... cargo test -p denkeeper-metadata --features db-tests
#![cfg(feature = "db-tests")]
#![allow(clippy::unwrap_used)]

#[path = "support/music_brainz.rs"]
mod fake;

use std::time::Duration;

use denkeeper_db::music::{self, ArtistMetadataInput, NewArtist};
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::refresh_artist;
use fake::FakeMusicBrainz;
use serde_json::{Value, json};
use sqlx::PgPool;

/// A made-up artist; nothing here is real MusicBrainz data.
const ARTIST: &str = "11111111-2222-3333-4444-555555555555";
const GUEST: &str = "99999999-2222-3333-4444-555555555555";
const RELEASES: &str = "inc=media+recordings+artist-credits+labels&limit=100&offset=0";

fn track(id: &str, position: i32, artist: &str) -> Value {
    json!({"id": id, "number": position.to_string(), "title": format!("Song {id}"),
           "position": position, "length": 1000, "recording": {"id": format!("rec-{id}")},
           "artist-credit": [{"artist": {"id": artist, "name": "Someone"}}]})
}

fn release(id: &str, tracks: Vec<Value>) -> Value {
    json!({"id": id, "title": "Release", "status": "Official",
           "media": [{"position": 1, "format": "CD", "tracks": tracks}]})
}

fn serve(fake: &FakeMusicBrainz, name: &str, groups: &[(&str, &str)], releases: &[(&str, Value)]) {
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": name, "sort-name": name}),
    );
    let groups: Vec<Value> = groups
        .iter()
        .map(|(id, date)| {
            json!({"id": id, "title": format!("Album {id}"), "primary-type": "Album",
                   "first-release-date": date})
        })
        .collect();
    fake.serve(
        &format!("/release-group?artist={ARTIST}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": groups.len(), "release-groups": groups}),
    );
    for (group, body) in releases {
        fake.serve(
            &format!("/release?{RELEASES}&release-group={group}"),
            body.clone(),
        );
    }
}

async fn add(pool: &PgPool) -> i32 {
    let standard = music::music_metadata_profiles(pool)
        .await
        .unwrap()
        .into_iter()
        .find(|profile| profile.name == "Standard")
        .unwrap();
    let quality = music::music_quality_profiles(pool).await.unwrap()[0].id;
    music::add_artist(
        pool,
        &NewArtist {
            metadata: ArtistMetadataInput {
                foreign_artist_id: ARTIST.to_owned(),
                name: "Made Up Band".to_owned(),
                sort_name: "Made Up Band".to_owned(),
                disambiguation: String::new(),
                artist_type: None,
                status: "continuing".to_owned(),
                aliases: Vec::new(),
                genres: Vec::new(),
                links: json!([]),
                rating: None,
                rating_votes: 0,
            },
            clean_name: "madeupband".to_owned(),
            sort_name: "Made Up Band".to_owned(),
            path: "/music/Made Up Band".to_owned(),
            monitored: true,
            monitor_new_items: "new".to_owned(),
            quality_profile_id: quality,
            metadata_profile_id: standard.id,
            tags: Vec::new(),
            add_options: None,
        },
    )
    .await
    .unwrap()
}

async fn albums(pool: &PgPool) -> Vec<(String, bool)> {
    sqlx::query!("SELECT foreign_album_id, monitored FROM albums ORDER BY foreign_album_id")
        .fetch_all(pool)
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.foreign_album_id, row.monitored))
        .collect()
}

async fn monitored_releases(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar!(
        "SELECT foreign_release_id FROM album_releases WHERE monitored ORDER BY foreign_release_id"
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_artist_refreshes_its_albums_releases_and_tracks(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001-05-01"), ("a2", "2005")],
        &[
            (
                "a1",
                json!({"release-count": 2, "releases": [
                    release("b1", vec![track("c1", 1, ARTIST)]),
                    release("b2", vec![track("c2", 1, ARTIST), track("c3", 2, GUEST)]),
                ]}),
            ),
            (
                "a2",
                json!({"release-count": 1, "releases": [release("b3", vec![track("c4", 1, ARTIST)])]}),
            ),
        ],
    );
    let report = refresh_artist(&pool, &client, artist).await.unwrap();
    assert_eq!((report.albums_added, report.albums_removed), (2, 0));
    assert_eq!(
        albums(&pool).await,
        [("a1".to_owned(), true), ("a2".to_owned(), true)],
        "no album was there: all new ones are monitored"
    );
    assert_eq!(monitored_releases(&pool).await, ["b2", "b3"], "most tracks");
    let guest = sqlx::query_scalar!(
        r#"SELECT m.foreign_artist_id FROM tracks t JOIN artist_metadata m
           ON m.id = t.artist_metadata_id WHERE t.foreign_track_id = 'c3'"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(guest, GUEST);
    let b2 = sqlx::query!(
        "SELECT track_count, duration, media FROM album_releases WHERE foreign_release_id = 'b2'"
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((b2.track_count, b2.duration), (2, 2000));
    assert_eq!(
        b2.media,
        json!([{"mediumNumber": 1, "mediumName": "", "mediumFormat": "CD"}])
    );

    // The user picks the other release; MusicBrainz drops a2, adds an
    // older a3 and renames the artist.
    sqlx::query!("UPDATE album_releases SET monitored = false")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query!("UPDATE album_releases SET monitored = true WHERE foreign_release_id = 'b1'")
        .execute(&pool)
        .await
        .unwrap();
    serve(
        &fake,
        "Made Up Band (Renamed)",
        &[("a1", "2001-05-01"), ("a3", "1999")],
        &[(
            "a3",
            json!({"release-count": 1, "releases": [release("b4", vec![track("c5", 1, ARTIST)])]}),
        )],
    );
    let report = refresh_artist(&pool, &client, artist).await.unwrap();
    assert_eq!(
        (
            report.albums_added,
            report.albums_updated,
            report.albums_removed
        ),
        (1, 1, 1)
    );
    assert_eq!(
        albums(&pool).await,
        [("a1".to_owned(), true), ("a3".to_owned(), false)],
        "older than the newest album there: not monitored under `new`"
    );
    assert_eq!(monitored_releases(&pool).await, ["b1", "b4"], "b1 kept");
    let name = sqlx::query_scalar!(
        "SELECT name FROM artist_metadata WHERE foreign_artist_id = $1",
        ARTIST
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(name, "Made Up Band (Renamed)");
    let synced = sqlx::query_scalar!("SELECT last_info_sync FROM artists WHERE id = $1", artist)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(synced.is_some());
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failed_fetch_writes_nothing(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    serve(&fake, "Made Up Band", &[("a1", "2001")], &[]);
    let error = refresh_artist(&pool, &client, artist).await.unwrap_err();
    assert!(error.to_string().contains("/release"), "{error}");
    assert!(albums(&pool).await.is_empty());
}

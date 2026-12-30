//! Artists refreshed from a fake MusicBrainz into a real PostgreSQL 19
//! (D177): albums, releases and tracks written, track artists noted,
//! albums gone removed, new ones monitored by the artist's rule, the
//! user's release choice kept. Run:
//! DATABASE_URL=postgres://... cargo test -p denkeeper-metadata --features db-tests
#![cfg(feature = "db-tests")]
#![allow(clippy::unwrap_used)]

use std::sync::Mutex;
use std::time::Duration;

use denkeeper_db::music::{self, ArtistMetadataInput, NewArtist};
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::{AlbumRefreshOutcome, RemovedAlbums, refresh_album, refresh_artist};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};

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

/// The albums each refresh was about to remove, with their artist.
#[derive(Default)]
struct Removals(Mutex<Vec<(i32, Vec<i32>)>>);

impl Removals {
    fn taken(&self) -> Vec<(i32, Vec<i32>)> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

impl RemovedAlbums for Removals {
    async fn removing(
        &self,
        _connection: &mut PgConnection,
        artist_id: i32,
        album_ids: &[i32],
    ) -> Result<(), sqlx::Error> {
        self.0.lock().unwrap().push((artist_id, album_ids.to_vec()));
        Ok(())
    }
}

async fn album_id(pool: &PgPool, foreign: &str) -> i32 {
    sqlx::query_scalar("SELECT id FROM albums WHERE foreign_album_id = $1")
        .bind(foreign)
        .fetch_one(pool)
        .await
        .unwrap()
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
    let removals = Removals::default();
    let report = refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert_eq!((report.albums_added, report.albums_removed), (2, 0));
    assert!(removals.taken().is_empty(), "nothing removed");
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
    let a2 = album_id(&pool, "a2").await;
    let report = refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert_eq!(
        (
            report.albums_added,
            report.albums_updated,
            report.albums_removed
        ),
        (1, 1, 1)
    );
    assert_eq!(
        removals.taken(),
        [(artist, vec![a2])],
        "a2's removal is told before it goes"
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
    assert!(
        synced.is_some(),
        "a refresh records when the artist was synced"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failed_fetch_writes_nothing(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    serve(&fake, "Made Up Band", &[("a1", "2001")], &[]);
    let error = refresh_artist(&pool, &client, artist, &Removals::default())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("/release"), "{error}");
    assert!(
        albums(&pool).await.is_empty(),
        "a failed fetch stores no album"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn albums_added_by_hand_or_with_files_stay(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    let one = |release_id: &str, track_id: &str| json!({"release-count": 1, "releases": [release(release_id, vec![track(track_id, 1, ARTIST)])]});
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001"), ("a2", "2005"), ("a3", "2007")],
        &[
            ("a1", one("b1", "c1")),
            ("a2", one("b2", "c2")),
            ("a3", one("b3", "c3")),
        ],
    );
    let removals = Removals::default();
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    // a1 was added by hand, a2 has a file; MusicBrainz now lists a3
    // alone, still has a1 (renamed, another release) and no longer a2.
    sqlx::query("UPDATE albums SET add_type = 'manual' WHERE foreign_album_id = 'a1'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO track_files (album_id, path, size, modified, quality_id)
         SELECT id, '/music/Made Up Band/01.flac', 1, now(),
                (SELECT min(quality) FROM music_quality_definitions)
         FROM albums WHERE foreign_album_id = 'a2'",
    )
    .execute(&pool)
    .await
    .unwrap();
    serve(&fake, "Made Up Band", &[("a3", "2007")], &[]);
    fake.serve(
        "/release-group/a1?inc=artist-credits",
        json!({"id": "a1", "title": "Renamed", "primary-type": "Album",
               "first-release-date": "2001",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    fake.serve(
        &format!("/release?{RELEASES}&release-group=a1"),
        one("b9", "c9"),
    );
    let report = refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert_eq!((report.albums_added, report.albums_removed), (0, 0));
    assert!(removals.taken().is_empty(), "none of them removed");
    let ids: Vec<String> = albums(&pool).await.into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, ["a1", "a2", "a3"]);
    let title: String =
        sqlx::query_scalar("SELECT title FROM albums WHERE foreign_album_id = 'a1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(title, "Renamed");
    let releases: Vec<String> = sqlx::query_scalar(
        "SELECT r.foreign_release_id FROM album_releases r JOIN albums al ON al.id = r.album_id
         WHERE al.foreign_album_id = 'a1' ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(releases.contains(&"b9".to_owned()), "{releases:?}");

    // `RefreshAlbum`: a3, neither added by hand nor with files, is gone
    // from MusicBrainz now and deleted; a2 is kept; a1 is updated.
    fake.serve(
        "/release-group/a1?inc=artist-credits",
        json!({"id": "a1", "title": "Renamed Again",
               "primary-type": "Album", "first-release-date": "2001",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    let id_of = |foreign: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i32>("SELECT id FROM albums WHERE foreign_album_id = $1")
                .bind(foreign)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let (a1, a2, a3) = (id_of("a1").await, id_of("a2").await, id_of("a3").await);
    assert_eq!(
        refresh_album(&pool, &client, a3, &removals).await.unwrap(),
        AlbumRefreshOutcome::Deleted
    );
    assert_eq!(
        removals.taken(),
        [(artist, vec![a3])],
        "a3's removal is told before it goes"
    );
    assert_eq!(
        refresh_album(&pool, &client, a2, &removals).await.unwrap(),
        AlbumRefreshOutcome::Kept
    );
    assert_eq!(
        refresh_album(&pool, &client, a1, &removals).await.unwrap(),
        AlbumRefreshOutcome::Updated
    );
    let ids: Vec<String> = albums(&pool).await.into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, ["a1", "a2"]);
    let title: String = sqlx::query_scalar("SELECT title FROM albums WHERE id = $1")
        .bind(a1)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(title, "Renamed Again");
    let missing = refresh_album(&pool, &client, 999, &removals)
        .await
        .unwrap_err();
    assert!(removals.taken().is_empty(), "only a3 was removed");
    assert_eq!(missing.to_string(), "Album with ID 999 does not exist");
}

/// A track file of `album`'s, linked to the track `track`; its id.
async fn add_file(pool: &PgPool, album: &str, track: &str, path: &str) -> i32 {
    let file: i32 = sqlx::query_scalar(
        "INSERT INTO track_files (album_id, path, size, modified, quality_id)
         SELECT id, $2, 1, now(), (SELECT min(quality) FROM music_quality_definitions)
         FROM albums WHERE foreign_album_id = $1 RETURNING id",
    )
    .bind(album)
    .bind(path)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE tracks SET track_file_id = $1 WHERE foreign_track_id = $2")
        .bind(file)
        .bind(track)
        .execute(pool)
        .await
        .unwrap();
    file
}

/// The MusicBrainz id of the album a track file is recorded under.
async fn file_album(pool: &PgPool, file: i32) -> Option<String> {
    sqlx::query_scalar(
        "SELECT al.foreign_album_id FROM track_files tf
         LEFT JOIN albums al ON al.id = tf.album_id WHERE tf.id = $1",
    )
    .bind(file)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The file a track holds.
async fn track_file(pool: &PgPool, track: &str) -> Option<i32> {
    sqlx::query_scalar("SELECT track_file_id FROM tracks WHERE foreign_track_id = $1")
        .bind(track)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn releases_of(pool: &PgPool, album: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT r.foreign_release_id FROM album_releases r JOIN albums al ON al.id = r.album_id
         WHERE al.foreign_album_id = $1 ORDER BY 1",
    )
    .bind(album)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn tracks_of(pool: &PgPool, release: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT t.foreign_track_id FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
         WHERE r.foreign_release_id = $1 ORDER BY 1",
    )
    .bind(release)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Release b1, with a file, moves from album a1 to a2 at MusicBrainz;
/// `a2_first` lists a2 first, so it is written first.
async fn a_moved_release_takes_its_files(pool: PgPool, a2_first: bool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    let b1 = release("b1", vec![track("c1", 1, ARTIST)]);
    let b2 = release("b2", vec![track("c2", 1, ARTIST)]);
    let b3 = release("b3", vec![track("c3", 1, ARTIST)]);
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001"), ("a2", "2005")],
        &[
            (
                "a1",
                json!({"release-count": 2, "releases": [b1.clone(), b2.clone()]}),
            ),
            ("a2", json!({"release-count": 1, "releases": [b3.clone()]})),
        ],
    );
    let removals = Removals::default();
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    let file = add_file(&pool, "a1", "c1", "/music/Made Up Band/Album a1/01.flac").await;

    let groups = if a2_first {
        [("a2", "2005"), ("a1", "2001")]
    } else {
        [("a1", "2001"), ("a2", "2005")]
    };
    serve(
        &fake,
        "Made Up Band",
        &groups,
        &[
            ("a1", json!({"release-count": 1, "releases": [b2]})),
            ("a2", json!({"release-count": 2, "releases": [b3, b1]})),
        ],
    );
    let report = refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert_eq!(report.albums_removed, 0, "both albums are still listed");
    assert_eq!(releases_of(&pool, "a1").await, ["b2"], "b1 left a1");
    assert_eq!(releases_of(&pool, "a2").await, ["b1", "b3"], "b1 is a2's");
    assert_eq!(
        track_file(&pool, "c1").await,
        Some(file),
        "b1's track keeps its file"
    );
    assert_eq!(
        file_album(&pool, file).await.as_deref(),
        Some("a2"),
        "the file went with its release"
    );
    assert_eq!(
        monitored_releases(&pool).await,
        ["b2", "b3"],
        "one release monitored in each album"
    );

    let a1 = album_id(&pool, "a1").await;
    let deleted = music::delete_album(&pool, a1, true).await.unwrap();
    assert_eq!(
        deleted,
        Some(Vec::new()),
        "deleting a1 with its files deletes none of a2's"
    );
    assert_eq!(
        file_album(&pool, file).await.as_deref(),
        Some("a2"),
        "the file is still a2's"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_release_moved_to_an_album_written_first_takes_its_files(pool: PgPool) {
    a_moved_release_takes_its_files(pool, true).await;
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_release_moved_to_an_album_written_last_takes_its_files(pool: PgPool) {
    a_moved_release_takes_its_files(pool, false).await;
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_dropped_release_or_track_hands_its_file_on(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    let removals = Removals::default();
    let of_recording = |id: &str, recording: &str| {
        let mut made = track(id, 1, ARTIST);
        made["recording"]["id"] = json!(recording);
        made
    };
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001")],
        &[(
            "a1",
            json!({"release-count": 1, "releases": [release("b1", vec![track("c1", 1, ARTIST)])]}),
        )],
    );
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    let file = add_file(&pool, "a1", "c1", "/music/Made Up Band/Album a1/01.flac").await;

    // MusicBrainz drops b1 for b2, which has c1's recording under
    // another track id, and b4, which has more tracks (so it is its
    // pick) and one at c1's position.
    let b4 = release("b4", vec![track("c20", 1, ARTIST), track("c21", 2, ARTIST)]);
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001")],
        &[(
            "a1",
            json!({"release-count": 2, "releases": [
                b4.clone(), release("b2", vec![of_recording("c9", "rec-c1")])]}),
        )],
    );
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert_eq!(releases_of(&pool, "a1").await, ["b2", "b4"], "b1 is gone");
    assert_eq!(
        track_file(&pool, "c9").await,
        Some(file),
        "the file moved to the track of the same recording"
    );
    assert_eq!(
        track_file(&pool, "c20").await,
        None,
        "not by position first"
    );
    assert_eq!(
        monitored_releases(&pool).await,
        ["b2"],
        "the release the files moved to is monitored, as b1 was"
    );

    // b2's track gets another id: the file moves to it.
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001")],
        &[(
            "a1",
            json!({"release-count": 2, "releases": [
                b4, release("b2", vec![of_recording("c10", "rec-c1")])]}),
        )],
    );
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert_eq!(tracks_of(&pool, "b2").await, ["c10"], "c9 is gone");
    assert_eq!(
        track_file(&pool, "c10").await,
        Some(file),
        "c10 has the file"
    );
    assert_eq!(monitored_releases(&pool).await, ["b2"], "b2 kept monitored");

    // MusicBrainz now has b3 alone, with another song at another
    // position: nothing takes the file, so b2 stays with it.
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001")],
        &[(
            "a1",
            json!({"release-count": 1, "releases": [release("b3", vec![track("c11", 2, ARTIST)])]}),
        )],
    );
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert_eq!(
        releases_of(&pool, "a1").await,
        ["b2", "b3"],
        "b2 is kept for its file, b4 had none"
    );
    assert_eq!(track_file(&pool, "c10").await, Some(file), "still linked");
    assert_eq!(
        monitored_releases(&pool).await,
        ["b2"],
        "the release kept for its file stays monitored"
    );
    assert_eq!(
        file_album(&pool, file).await.as_deref(),
        Some("a1"),
        "the file stayed a1's"
    );
}

/// A history row for album `album`; its id.
async fn add_history(pool: &PgPool, artist: i32, album: &str, track: Option<&str>) -> i32 {
    sqlx::query_scalar(
        "INSERT INTO music_history (artist_id, album_id, track_id, event_type, quality_id,
                                    source_title, download_id)
         SELECT $1, al.id, (SELECT id FROM tracks WHERE foreign_track_id = $3), 'grabbed',
                (SELECT min(quality) FROM music_quality_definitions), 'Made Up Band - Album',
                'download-1'
         FROM albums al WHERE al.foreign_album_id = $2 RETURNING id",
    )
    .bind(artist)
    .bind(album)
    .bind(track)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The MusicBrainz id of the album a history row is recorded under.
async fn history_album(pool: &PgPool, history: i32) -> Option<String> {
    sqlx::query_scalar(
        "SELECT al.foreign_album_id FROM music_history h
         LEFT JOIN albums al ON al.id = h.album_id WHERE h.id = $1",
    )
    .bind(history)
    .fetch_optional(pool)
    .await
    .unwrap()
    .flatten()
}

/// MusicBrainz merges release group a1 into a9, which now lists a1's
/// releases: a1, neither added by hand nor with files, is not removed
/// with its history while a9 is added anew; it is re-keyed to a9 and
/// keeps its row, its monitoring and the user's release choice.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_album_merged_at_musicbrainz_keeps_its_row_and_choices(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    let b1 = release("b1", vec![track("c1", 1, ARTIST)]);
    let b2 = release("b2", vec![track("c2", 1, ARTIST), track("c3", 2, ARTIST)]);
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001"), ("a2", "2005")],
        &[
            (
                "a1",
                json!({"release-count": 2, "releases": [b1.clone(), b2.clone()]}),
            ),
            (
                "a2",
                json!({"release-count": 1, "releases": [release("b3", vec![track("c4", 1, ARTIST)])]}),
            ),
        ],
    );
    let removals = Removals::default();
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    // The user unmonitors a1 and picks its smaller release; a1 was grabbed.
    sqlx::query("UPDATE albums SET monitored = false WHERE foreign_album_id = 'a1'")
        .execute(&pool)
        .await
        .unwrap();
    for choice in [
        "UPDATE album_releases SET monitored = false WHERE foreign_release_id = 'b2'",
        "UPDATE album_releases SET monitored = true WHERE foreign_release_id = 'b1'",
    ] {
        sqlx::query(choice).execute(&pool).await.unwrap();
    }
    let a1 = album_id(&pool, "a1").await;
    let grabbed = add_history(&pool, artist, "a1", None).await;

    serve(
        &fake,
        "Made Up Band",
        &[("a9", "2001"), ("a2", "2005")],
        &[("a9", json!({"release-count": 2, "releases": [b1, b2]}))],
    );
    let report = refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert!(removals.taken().is_empty(), "nothing is removed");
    assert_eq!(
        (
            report.albums_added,
            report.albums_updated,
            report.albums_removed
        ),
        (0, 2, 0),
        "a1 is updated as a9, not removed with a9 added"
    );
    assert!(
        report.added.is_empty(),
        "nothing to search: {:?}",
        report.added
    );
    assert_eq!(album_id(&pool, "a9").await, a1, "a1's row is a9's now");
    assert_eq!(
        albums(&pool).await,
        [("a2".to_owned(), true), ("a9".to_owned(), false)],
        "a1's monitoring is kept, and no a1 is left"
    );
    assert_eq!(
        monitored_releases(&pool).await,
        ["b1", "b3"],
        "the user's release choice is kept"
    );
    assert_eq!(
        history_album(&pool, grabbed).await.as_deref(),
        Some("a9"),
        "a1's history is kept"
    );
}

/// MusicBrainz merges a1, which has a file, into a9; an earlier refresh
/// left an empty a9 beside it (as one did before merges were known).
/// Looked up by itself, a1 answers as a9: the empty a9 is folded into
/// a1, which becomes a9, with its file and history and the other's;
/// a refresh after that changes nothing, and nothing is added (so
/// nothing searched) either time.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_album_with_files_merged_at_musicbrainz_is_not_kept_twice(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    let b1 = release("b1", vec![track("c1", 1, ARTIST)]);
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001")],
        &[("a1", json!({"release-count": 1, "releases": [b1.clone()]}))],
    );
    let removals = Removals::default();
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    let file = add_file(&pool, "a1", "c1", "/music/Made Up Band/Album a1/01.flac").await;
    let imported = add_history(&pool, artist, "a1", Some("c1")).await;
    let a1 = album_id(&pool, "a1").await;
    sqlx::query(
        "INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title, album_type)
         SELECT artist_metadata_id, 'a9', 'Album a9', 'albuma9', 'Album' FROM albums
         WHERE foreign_album_id = 'a1'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let duplicate_history = add_history(&pool, artist, "a9", None).await;

    serve(
        &fake,
        "Made Up Band",
        &[("a9", "2001")],
        &[(
            "a9",
            json!({"release-count": 2, "releases": [
                b1, release("b6", vec![track("c6", 1, ARTIST)])]}),
        )],
    );
    fake.serve(
        "/release-group/a1?inc=artist-credits",
        json!({"id": "a9", "title": "Album a9", "primary-type": "Album",
               "first-release-date": "2001",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    for round in ["first", "second"] {
        let report = refresh_artist(&pool, &client, artist, &removals)
            .await
            .unwrap();
        assert!(
            report.added.is_empty(),
            "{round}: nothing added: {:?}",
            report.added
        );
        assert_eq!(
            (report.albums_updated, report.albums_removed),
            (1, 0),
            "{round}"
        );
        assert!(removals.taken().is_empty(), "{round}: nothing removed");
        let ids: Vec<String> = albums(&pool).await.into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["a9"], "{round}: one album, under the new id");
        assert_eq!(album_id(&pool, "a9").await, a1, "{round}: a1's row");
        assert_eq!(releases_of(&pool, "a9").await, ["b1", "b6"], "{round}");
        assert_eq!(track_file(&pool, "c1").await, Some(file), "{round}");
        assert_eq!(
            file_album(&pool, file).await.as_deref(),
            Some("a9"),
            "{round}: the file stays with its album"
        );
        assert_eq!(
            history_album(&pool, imported).await.as_deref(),
            Some("a9"),
            "{round}: a1's history is kept"
        );
        assert_eq!(
            history_album(&pool, duplicate_history).await.as_deref(),
            Some("a9"),
            "{round}: the folded album's history is kept"
        );
    }
}

/// MusicBrainz merges a1, which has a file, into a9, which the library
/// has too with its own release: a1 is folded into a9, as Lidarr merges
/// them, with its release, file and history; a9 keeps its row and its
/// release choice.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_album_merged_into_a_stored_one_is_folded_into_it(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    let b1 = release("b1", vec![track("c1", 1, ARTIST)]);
    let b9 = release("b9", vec![track("c9", 1, ARTIST)]);
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001"), ("a9", "2001")],
        &[
            ("a1", json!({"release-count": 1, "releases": [b1.clone()]})),
            ("a9", json!({"release-count": 1, "releases": [b9.clone()]})),
        ],
    );
    let removals = Removals::default();
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    let file = add_file(&pool, "a1", "c1", "/music/Made Up Band/Album a1/01.flac").await;
    let imported = add_history(&pool, artist, "a1", Some("c1")).await;
    let a9 = album_id(&pool, "a9").await;

    serve(
        &fake,
        "Made Up Band",
        &[("a9", "2001")],
        &[("a9", json!({"release-count": 2, "releases": [b9, b1]}))],
    );
    let report = refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert!(report.added.is_empty(), "nothing added: {:?}", report.added);
    assert!(removals.taken().is_empty(), "nothing removed");
    let ids: Vec<String> = albums(&pool).await.into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, ["a9"], "a1 is folded into a9");
    assert_eq!(album_id(&pool, "a9").await, a9, "a9 keeps its row");
    assert_eq!(releases_of(&pool, "a9").await, ["b1", "b9"]);
    assert_eq!(
        monitored_releases(&pool).await,
        ["b9"],
        "a9's release choice is kept"
    );
    assert_eq!(track_file(&pool, "c1").await, Some(file));
    assert_eq!(file_album(&pool, file).await.as_deref(), Some("a9"));
    assert_eq!(
        history_album(&pool, imported).await.as_deref(),
        Some("a9"),
        "a1's history is a9's"
    );
}

/// The MusicBrainz id of the album a leftover is recorded under.
async fn leftover_album(pool: &PgPool, leftover: i64) -> Option<String> {
    sqlx::query_scalar(
        "SELECT al.foreign_album_id FROM music_library_leftovers l
         LEFT JOIN albums al ON al.id = l.album_id WHERE l.id = $1",
    )
    .bind(leftover)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The MusicBrainz ids of a tracked download's albums.
async fn download_albums(pool: &PgPool, download: i32) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT al.foreign_album_id FROM tracked_download_albums tda
         JOIN albums al ON al.id = tda.album_id WHERE tda.tracked_download_id = $1",
    )
    .bind(download)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Release b1 moves from a1 to a2 at MusicBrainz: its track's history,
/// the grab that history came from, its leftover and the download it
/// was imported from go to a2 with its file, so a1's removal after
/// takes none of them along.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_moved_release_takes_its_history_leftovers_and_download(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    let b1 = release("b1", vec![track("c1", 1, ARTIST)]);
    let b2 = release("b2", vec![track("c2", 1, ARTIST)]);
    let b3 = release("b3", vec![track("c3", 1, ARTIST)]);
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001"), ("a2", "2005")],
        &[
            (
                "a1",
                json!({"release-count": 2, "releases": [b1.clone(), b2.clone()]}),
            ),
            ("a2", json!({"release-count": 1, "releases": [b3.clone()]})),
        ],
    );
    let removals = Removals::default();
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    let file = add_file(&pool, "a1", "c1", "/music/Made Up Band/Album a1/01.flac").await;
    let imported = add_history(&pool, artist, "a1", Some("c1")).await;
    let grabbed = add_history(&pool, artist, "a1", None).await;
    let leftover: i64 = sqlx::query_scalar(
        "INSERT INTO music_library_leftovers (path, size, album_id, reason, track_id)
         SELECT '/music/Made Up Band/Album a1/01 (2).flac', 1, al.id, 'a worse copy', t.id
         FROM albums al, tracks t
         WHERE al.foreign_album_id = 'a1' AND t.foreign_track_id = 'c1' RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO download_clients (name, implementation, config_contract, protocol, library)
         VALUES ('Transmission', 'Transmission', 'TransmissionSettings', 'torrent', 'music')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let download: i32 = sqlx::query_scalar(
        "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
                                        output_path, total_size, remaining_size, client_status,
                                        state, artist_id)
         SELECT id, 'download-1', 'torrent', 'Made Up Band - Album', '/downloads/album', 1, 0,
                'completed', 'imported', $1
         FROM download_clients RETURNING id",
    )
    .bind(artist)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tracked_download_albums (tracked_download_id, album_id, position)
         SELECT $1, id, 1 FROM albums WHERE foreign_album_id = 'a1'",
    )
    .bind(download)
    .execute(&pool)
    .await
    .unwrap();
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001"), ("a2", "2005")],
        &[
            ("a1", json!({"release-count": 1, "releases": [b2]})),
            (
                "a2",
                json!({"release-count": 2, "releases": [b3.clone(), b1.clone()]}),
            ),
        ],
    );
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert_eq!(file_album(&pool, file).await.as_deref(), Some("a2"));
    for (history, what) in [(imported, "the track's history"), (grabbed, "its grab")] {
        assert_eq!(
            history_album(&pool, history).await.as_deref(),
            Some("a2"),
            "{what} went with the release"
        );
    }
    assert_eq!(
        leftover_album(&pool, leftover).await.as_deref(),
        Some("a2"),
        "the leftover went with the release"
    );
    assert_eq!(
        download_albums(&pool, download).await,
        ["a2"],
        "the download went with the release"
    );

    // MusicBrainz drops a1, which has no file left: it goes alone.
    serve(
        &fake,
        "Made Up Band",
        &[("a2", "2005")],
        &[("a2", json!({"release-count": 2, "releases": [b3, b1]}))],
    );
    let a1 = album_id(&pool, "a1").await;
    refresh_artist(&pool, &client, artist, &removals)
        .await
        .unwrap();
    assert_eq!(removals.taken(), [(artist, vec![a1])], "a1 is removed");
    for (history, what) in [(imported, "the track's history"), (grabbed, "the grab")] {
        assert_eq!(
            history_album(&pool, history).await.as_deref(),
            Some("a2"),
            "{what} stays"
        );
    }
    assert_eq!(
        download_albums(&pool, download).await,
        ["a2"],
        "the download stays"
    );
}

/// Gives the albums a file as they are about to be removed, as an import
/// committing while the refresh waited on MusicBrainz would.
struct FileArrives;

impl RemovedAlbums for FileArrives {
    async fn removing(
        &self,
        connection: &mut PgConnection,
        _artist_id: i32,
        album_ids: &[i32],
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "INSERT INTO track_files (album_id, path, size, modified, quality_id)
             SELECT id, '/music/Made Up Band/Album a1/01.flac', 1, now(),
                    (SELECT min(quality) FROM music_quality_definitions)
             FROM albums WHERE id = ANY($1)",
        )
        .bind(album_ids)
        .execute(connection)
        .await?;
        Ok(())
    }
}

/// `RefreshAlbum` of an album MusicBrainz no longer has, automatic and
/// without files when read: one that has a file by the time it would be
/// deleted is kept, and what was said of its removal is taken back.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_album_given_a_file_during_its_refresh_is_not_deleted(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    serve(
        &fake,
        "Made Up Band",
        &[("a1", "2001")],
        &[(
            "a1",
            json!({"release-count": 1, "releases": [release("b1", vec![track("c1", 1, ARTIST)])]}),
        )],
    );
    refresh_artist(&pool, &client, artist, &Removals::default())
        .await
        .unwrap();
    let a1 = album_id(&pool, "a1").await;
    assert_eq!(
        refresh_album(&pool, &client, a1, &FileArrives)
            .await
            .unwrap(),
        AlbumRefreshOutcome::Kept,
        "an album with a file is not deleted"
    );
    assert_eq!(album_id(&pool, "a1").await, a1, "a1 is still there");
    let files: i64 = sqlx::query_scalar("SELECT count(*) FROM track_files")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(files, 0, "the removal's transaction was rolled back");
}

/// `RefreshArtist` removing an album MusicBrainz stopped listing while an
/// import links a track file to it: the import's transaction holds the
/// album's row, the refresh waits for it, and once the import commits
/// the album has a file and is kept, the file still on it (the audit's
/// I3; `RefreshAlbum`'s own lock is the test above).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_album_given_a_file_while_its_artist_refreshes_keeps_it(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap();
    let artist = add(&pool).await;
    let one = |id: &str| {
        (
            id.to_owned(),
            json!({"release-count": 1, "releases": [release(&format!("{id}-r"), vec![track(&format!("{id}-t"), 1, ARTIST)])]}),
        )
    };
    let (a1, a1_releases) = one("a1");
    let (a2, a2_releases) = one("a2");
    serve(
        &fake,
        "Made Up Band",
        &[(&a1, "2001"), (&a2, "2002")],
        &[(&a1, a1_releases), (&a2, a2_releases.clone())],
    );
    refresh_artist(&pool, &client, artist, &Removals::default())
        .await
        .unwrap();
    let album = album_id(&pool, "a1").await;

    // The import, mid-transaction: its file linked to a1, not committed.
    let mut import = pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO track_files (album_id, path, size, modified, quality_id)
         VALUES ($1, '/music/Made Up Band/Album a1/01.flac', 1, now(),
                 (SELECT min(quality) FROM music_quality_definitions))",
    )
    .bind(album)
    .execute(&mut *import)
    .await
    .unwrap();

    // MusicBrainz no longer lists a1; the refresh starts meanwhile.
    serve(
        &fake,
        "Made Up Band",
        &[(&a2, "2002")],
        &[(&a2, a2_releases)],
    );
    let refreshing = {
        let pool = pool.clone();
        tokio::spawn(async move {
            refresh_artist(&pool, &client, artist, &Removals::default())
                .await
                .unwrap();
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    import.commit().await.unwrap();
    refreshing.await.unwrap();

    assert_eq!(
        album_id(&pool, "a1").await,
        album,
        "a1, with its file, is kept"
    );
    let unmapped: i64 =
        sqlx::query_scalar("SELECT count(*) FROM track_files WHERE album_id IS NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(unmapped, 0, "the file is still on its album");
}

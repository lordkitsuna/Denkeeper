//! Album-first music's library side (D198, 23b and 23f) against
//! PostgreSQL (`db-tests`): the Music page's Albums view (albums with
//! files, sorted, filtered, searched, paged) and the artist page's
//! filter; local albums left alone by refreshes on a fake MusicBrainz,
//! and left out of Wanted > Missing and the missing search.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test music_albums_view
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// the shared fake MusicBrainz.
#![allow(clippy::unwrap_used)]

#[path = "../../denkeeper-metadata/tests/support/music_brainz.rs"]
mod music_brainz;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{self, Body};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode, header};
use denkeeper_db::Secret;
use denkeeper_db::commands::{CommandFlags, Registry};
use denkeeper_db::music::{self, ArtistMetadataInput, NewArtist};
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::{AlbumRefreshOutcome, refresh_album, refresh_artist};
use denkeeper_server::api::ApiState;
use denkeeper_server::app_state::AppState;
use denkeeper_server::client_info::Peer;
use denkeeper_server::config::Config;
use denkeeper_server::music_artists::AlbumDeleteNotices;
use denkeeper_server::ping::FixedHealth;
use denkeeper_server::ui::credentials;
use denkeeper_server::ui::ui_state::UiState;
use music_brainz::FakeMusicBrainz;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

const PASSWORD: &str = "correct horse battery";
const PEER: &str = "203.0.113.7:50000";

/// Made-up MusicBrainz ids; nothing here is MusicBrainz's data.
const ALPHA: &str = "11111111-2222-3333-4444-555555555555";
const BETA: &str = "22222222-2222-3333-4444-555555555555";
const GAMMA: &str = "33333333-2222-3333-4444-555555555555";
const LOCAL_ALBUM: &str = "local-00000000-0000-4000-8000-000000000001";
const LOCAL_ARTIST: &str = "local-00000000-0000-4000-8000-000000000002";

fn app(pool: &PgPool) -> Router {
    let mut registry = Registry::new();
    for name in [
        "RefreshArtist",
        "RefreshAlbum",
        "AlbumSearch",
        "MissingAlbumSearch",
        "CutoffUnmetAlbumSearch",
        "ArtistSearch",
    ] {
        registry.register(name, CommandFlags::default(), |_| async { Ok(None) });
    }
    let env = [
        ("DENKEEPER_URL_BASE", String::new()),
        ("DENKEEPER_ALLOWED_HOSTS", "denkeeper.lan".to_owned()),
    ];
    let config = Config::from_sources(None, |name| {
        env.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.clone())
    })
    .unwrap();
    denkeeper_server::app::router(
        &config.server,
        AppState {
            health: Arc::new(FixedHealth::Healthy),
            ui: UiState::new(pool.clone()),
            api: ApiState {
                api_key: Arc::new(Secret::new("k".repeat(32))),
                limited_key: Default::default(),
                pool: pool.clone(),
                registry: Arc::new(registry),
                url_base: "".into(),
                tmdb: None,
                musicbrainz: None,
                releases: Arc::default(),
                log_files: None,
                lifecycle: Default::default(),
            },
        },
    )
}

struct Reply {
    status: StatusCode,
    set_cookie: Vec<String>,
    body: String,
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    form: Option<&str>,
) -> Reply {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, "sonarr.test");
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let body = match form {
        Some(form) => {
            request = request
                .header(header::ORIGIN, "http://sonarr.test")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            Body::from(form.to_owned())
        }
        None => Body::empty(),
    };
    let mut request = request.body(body).unwrap();
    let peer: SocketAddr = PEER.parse().unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(Peer::Tcp(peer)));
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let set_cookie = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .collect();
    let bytes = body::to_bytes(response.into_body(), 1 << 22).await.unwrap();
    Reply {
        status,
        set_cookie,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

/// The settings row and the account, then signs in: the session cookie.
async fn signed_in(pool: &PgPool, app: &Router) -> String {
    denkeeper_db::host_settings::api_key(pool).await.unwrap();
    credentials::ensure_initial_user(pool, None, Some(&Secret::new(PASSWORD.to_owned())))
        .await
        .unwrap();
    let form = format!(
        "username=Denkeeper&password={}&returnUrl=%2Fmusic",
        PASSWORD.replace(' ', "+")
    );
    let reply = send(app, "POST", "/login", None, Some(&form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "{}", reply.body);
    reply.set_cookie[0].split(';').next().unwrap().to_owned()
}

async fn page(app: &Router, cookie: &str, uri: &str) -> String {
    let reply = send(app, "GET", uri, Some(cookie), None).await;
    assert_eq!(reply.status, StatusCode::OK, "{uri}: {}", reply.body);
    reply.body
}

/// A MusicBrainz artist in the library, by the Standard metadata
/// profile; its id.
async fn add_artist(pool: &PgPool, foreign: &str, name: &str) -> i32 {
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
                foreign_artist_id: foreign.to_owned(),
                name: name.to_owned(),
                sort_name: name.to_owned(),
                disambiguation: String::new(),
                artist_type: None,
                status: "continuing".to_owned(),
                aliases: Vec::new(),
                genres: Vec::new(),
                links: json!([]),
                rating: None,
                rating_votes: 0,
            },
            clean_name: name.to_lowercase().replace(' ', ""),
            sort_name: name.to_owned(),
            path: format!("/music/{name}"),
            monitored: true,
            monitor_new_items: "all".to_owned(),
            quality_profile_id: quality,
            metadata_profile_id: standard.id,
            tags: Vec::new(),
            add_options: None,
        },
    )
    .await
    .unwrap()
}

/// A local artist (D198), as Library Import makes one; its id.
async fn add_local_artist(pool: &PgPool, name: &str) -> i32 {
    let quality = music::music_quality_profiles(pool).await.unwrap()[0].id;
    let metadata = music::music_metadata_profiles(pool).await.unwrap()[0].id;
    sqlx::query_scalar(
        "WITH m AS (
             INSERT INTO artist_metadata (foreign_artist_id, name, sort_name, local)
             VALUES ($1, $2, $2, true) RETURNING id)
         INSERT INTO artists (artist_metadata_id, clean_name, sort_name, path,
                              quality_profile_id, metadata_profile_id)
         SELECT m.id, lower($2), $2, '/music/' || $2, $3, $4 FROM m
         RETURNING id",
    )
    .bind(LOCAL_ARTIST)
    .bind(name)
    .bind(quality)
    .bind(metadata)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// What an album is made with in these tests.
struct Album<'a> {
    foreign: &'a str,
    title: &'a str,
    date: Option<&'a str>,
    /// Its one track has a file.
    with_file: bool,
}

/// An album of `artist` with one monitored release of one track (local
/// ones get local ids throughout); its id.
async fn add_album(pool: &PgPool, artist: i32, album: &Album<'_>) -> i32 {
    let local = album.foreign.starts_with("local-");
    let id: i32 = sqlx::query_scalar(
        "INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title,
                             album_type, release_date, monitored, local)
         SELECT artist_metadata_id, $2, $3, lower($3), 'Album', $4::date, true, $5
         FROM artists WHERE id = $1 RETURNING id",
    )
    .bind(artist)
    .bind(album.foreign)
    .bind(album.title)
    .bind(album.date)
    .bind(local)
    .fetch_one(pool)
    .await
    .unwrap();
    let release: i32 = sqlx::query_scalar(
        "INSERT INTO album_releases (album_id, foreign_release_id, title, status, track_count,
                                     monitored)
         VALUES ($1, $2 || '-release', $3, 'Official', 1, true) RETURNING id",
    )
    .bind(id)
    .bind(album.foreign)
    .bind(album.title)
    .fetch_one(pool)
    .await
    .unwrap();
    let track: i32 = sqlx::query_scalar(
        "INSERT INTO tracks (album_release_id, foreign_track_id, foreign_recording_id,
                             artist_metadata_id, track_number, absolute_track_number, title,
                             medium_number)
         SELECT $1, $2 || '-track', $2 || '-recording', artist_metadata_id, '1', 1, 'One', 1
         FROM artists WHERE id = $3 RETURNING id",
    )
    .bind(release)
    .bind(album.foreign)
    .bind(artist)
    .fetch_one(pool)
    .await
    .unwrap();
    if album.with_file {
        sqlx::query(
            "WITH f AS (
                 INSERT INTO track_files (album_id, path, size, modified, quality_id)
                 VALUES ($1, $2, 1000, now(), (SELECT min(quality) FROM music_quality_definitions))
                 RETURNING id)
             UPDATE tracks SET track_file_id = (SELECT id FROM f) WHERE id = $3",
        )
        .bind(id)
        .bind(format!("/music/files/{}/01 One.flac", album.foreign))
        .bind(track)
        .execute(pool)
        .await
        .unwrap();
    }
    id
}

/// Where `needle` is in `body`, failing when it isn't.
fn at(body: &str, needle: &str) -> usize {
    body.find(needle)
        .unwrap_or_else(|| panic!("{needle} is on the page: {body}"))
}

fn card(title: &str) -> String {
    format!(r#"data-album="{title}""#)
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_albums_view_lists_albums_with_files(pool: PgPool) {
    let app = app(&pool);
    let cookie = signed_in(&pool, &app).await;
    let empty = page(&app, &cookie, "/music?view=albums").await;
    assert!(empty.contains("No albums with files yet"), "{empty}");

    let alpha = add_artist(&pool, ALPHA, "Alpha Band").await;
    let beta = add_artist(&pool, BETA, "Beta Singer").await;
    let gamma = add_artist(&pool, GAMMA, "Gamma").await;
    for (foreign, title, date, with_file) in [
        ("a-second", "Second", Some("2005-01-01"), true),
        ("a-first", "First", Some("2001-01-01"), true),
        ("a-empty", "Empty", Some("2003-01-01"), false),
    ] {
        let album = Album {
            foreign,
            title,
            date,
            with_file,
        };
        add_album(&pool, alpha, &album).await;
    }
    let home = Album {
        foreign: LOCAL_ALBUM,
        title: "Home Tapes",
        date: None,
        with_file: true,
    };
    add_album(&pool, beta, &home).await;
    for number in 1..=49 {
        let (foreign, title) = (format!("g-{number:02}"), format!("Gamma {number:02}"));
        let album = Album {
            foreign: &foreign,
            title: &title,
            date: None,
            with_file: true,
        };
        add_album(&pool, gamma, &album).await;
    }

    // The artists' view links to the albums' and back.
    let artists = page(&app, &cookie, "/music").await;
    assert!(
        artists.contains(r#"href="/music?view=albums""#),
        "{artists}"
    );

    // 52 albums with files, 50 a page: by artist, then date, then title;
    // the one without files isn't there.
    let first = page(&app, &cookie, "/music?view=albums").await;
    assert!(
        first.contains(r#"<span class="count">52</span>"#),
        "{first}"
    );
    assert!(!first.contains(&card("Empty")), "no files: {first}");
    let order = [
        at(&first, &card("First")),
        at(&first, &card("Second")),
        at(&first, &card("Home Tapes")),
        at(&first, &card("Gamma 01")),
        at(&first, &card("Gamma 47")),
    ];
    assert!(order.is_sorted(), "by artist, date, title: {order:?}");
    assert!(!first.contains(&card("Gamma 48")), "on page 2: {first}");
    assert!(first.contains("Page 1 of 2"), "{first}");
    assert!(
        first.contains(r#"href="/music?view=albums&#38;page=2""#)
            || first.contains(r#"href="/music?view=albums&page=2""#),
        "{first}"
    );
    assert!(
        first.contains(&format!(r#"href="/music/album/{LOCAL_ALBUM}""#))
            && first.contains(&format!(r#"href="/music/{BETA}""#)),
        "the album and its artist are linked: {first}"
    );
    assert!(first.contains("2001"), "the year: {first}");
    assert!(first.contains("1 / 1"), "tracks with files: {first}");
    let second = page(&app, &cookie, "/music?view=albums&page=2").await;
    assert!(
        second.contains(&card("Gamma 48")) && second.contains(&card("Gamma 49")),
        "{second}"
    );
    assert!(!second.contains(&card("First")), "{second}");
    let past = page(&app, &cookie, "/music?view=albums&page=9").await;
    assert!(past.contains(&card("Gamma 49")), "the last page: {past}");

    // The filter: local ones only, with their badge, or MusicBrainz's.
    let local = page(&app, &cookie, "/music?view=albums&filter=local").await;
    assert!(local.contains(&card("Home Tapes")), "{local}");
    assert!(!local.contains(&card("First")), "{local}");
    assert!(local.contains(">Local</span>"), "the badge: {local}");
    let known = page(&app, &cookie, "/music?view=albums&filter=musicbrainz").await;
    assert!(
        known.contains(&card("First")) && !known.contains(&card("Home Tapes")),
        "{known}"
    );

    // The search: by title, or by artist; the filter stays with it.
    let by_title = page(&app, &cookie, "/music?view=albums&q=SECOND").await;
    assert!(
        by_title.contains(&card("Second")) && !by_title.contains(&card("First")),
        "{by_title}"
    );
    let by_artist = page(&app, &cookie, "/music?view=albums&q=beta").await;
    assert!(
        by_artist.contains(&card("Home Tapes")) && !by_artist.contains(&card("Gamma 01")),
        "{by_artist}"
    );
    let none = page(&app, &cookie, "/music?view=albums&filter=local&q=alpha").await;
    assert!(none.contains("No albums match"), "{none}");

    // The local album's page carries the badge and offers no search.
    let album = page(&app, &cookie, &format!("/music/album/{LOCAL_ALBUM}")).await;
    assert!(album.contains(">Local</span>"), "{album}");
    assert!(
        !album.contains(&format!(r#"href="/music/album/{LOCAL_ALBUM}/search""#)),
        "nothing to search for: {album}"
    );
    assert!(!album.contains("musicbrainz.org/release-group"), "{album}");

    // The artist page: all albums by default, as Lidarr; those with files
    // when asked.
    let all = page(&app, &cookie, &format!("/music/{ALPHA}")).await;
    assert!(
        all.contains("Empty") && all.contains("First") && all.contains("Second"),
        "{all}"
    );
    assert!(all.contains("All albums"), "{all}");
    assert!(
        all.contains(&format!(r#"href="/music/{ALPHA}?albums=withFiles""#)),
        "{all}"
    );
    let with_files = page(&app, &cookie, &format!("/music/{ALPHA}?albums=withFiles")).await;
    assert!(
        with_files.contains("First") && with_files.contains("Second"),
        "{with_files}"
    );
    assert!(!with_files.contains(">Empty<"), "no files: {with_files}");
}

fn client(fake: &FakeMusicBrainz) -> MusicBrainzClient {
    MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap()
}

/// MusicBrainz's answers for ALPHA's refresh: one album, `a1`.
fn serve_alpha(fake: &FakeMusicBrainz) {
    fake.serve(
        &format!("/artist/{ALPHA}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ALPHA, "name": "Alpha Band", "sort-name": "Alpha Band"}),
    );
    fake.serve(
        &format!("/release-group?artist={ALPHA}&inc=artist-credits&limit=100&offset=0"),
        json!({"release-group-count": 1, "release-groups": [
            {"id": "a1", "title": "Listed", "primary-type": "Album", "first-release-date": "2001"}
        ]}),
    );
    fake.serve(
        "/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group=a1",
        json!({"release-count": 1, "releases": [
            {"id": "b1", "title": "Listed", "status": "Official",
             "media": [{"position": 1, "format": "CD", "tracks": [
                 {"id": "c1", "number": "1", "title": "One", "position": 1, "length": 1000,
                  "recording": {"id": "r1"},
                  "artist-credit": [{"artist": {"id": ALPHA, "name": "Alpha Band"}}]}]}]}
        ]}),
    );
}

async fn album_titles(pool: &PgPool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT foreign_album_id, title FROM albums ORDER BY foreign_album_id")
        .fetch_all(pool)
        .await
        .unwrap()
}

fn asked_for_local(fake: &FakeMusicBrainz) -> Vec<String> {
    fake.seen()
        .into_iter()
        .map(|seen| seen.key)
        .filter(|key| key.contains("local-"))
        .collect()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn refreshes_leave_local_albums_alone(pool: PgPool) {
    let fake = FakeMusicBrainz::start().await;
    let client = client(&fake);
    serve_alpha(&fake);
    let alpha = add_artist(&pool, ALPHA, "Alpha Band").await;
    // Two local albums under the MusicBrainz artist: one with a file
    // (which a refresh would look up as kept), one without (which it
    // would delete as one MusicBrainz doesn't list).
    let kept = Album {
        foreign: LOCAL_ALBUM,
        title: "Home Tapes",
        date: Some("2010-01-01"),
        with_file: true,
    };
    let kept = add_album(&pool, alpha, &kept).await;
    let bare = Album {
        foreign: "local-00000000-0000-4000-8000-000000000003",
        title: "Bare Tapes",
        date: None,
        with_file: false,
    };
    add_album(&pool, alpha, &bare).await;

    let report = refresh_artist(&pool, &client, alpha, &AlbumDeleteNotices)
        .await
        .unwrap();
    assert_eq!(
        (report.albums_added, report.albums_removed),
        (1, 0),
        "MusicBrainz's album added, no local one removed"
    );
    assert_eq!(
        album_titles(&pool).await,
        [
            ("a1".to_owned(), "Listed".to_owned()),
            (LOCAL_ALBUM.to_owned(), "Home Tapes".to_owned()),
            (
                "local-00000000-0000-4000-8000-000000000003".to_owned(),
                "Bare Tapes".to_owned()
            ),
        ],
        "the local albums are there as they were"
    );
    assert!(
        asked_for_local(&fake).is_empty(),
        "MusicBrainz isn't asked about local albums: {:?}",
        asked_for_local(&fake)
    );
    let tracks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
         WHERE r.album_id = $1 AND t.track_file_id IS NOT NULL",
    )
    .bind(kept)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(tracks, 1, "the local album keeps its track and file");

    // `RefreshAlbum` of a local album asks nothing.
    let asked = fake.seen().len();
    assert_eq!(
        refresh_album(&pool, &client, kept, &AlbumDeleteNotices)
            .await
            .unwrap(),
        AlbumRefreshOutcome::Local,
        "nothing to refresh"
    );
    assert_eq!(fake.seen().len(), asked, "no request for a local album");

    // A local artist's refresh asks MusicBrainz nothing and changes
    // none of its albums; it counts as refreshed.
    let local = add_local_artist(&pool, "Tape Person").await;
    let own = Album {
        foreign: "local-00000000-0000-4000-8000-000000000004",
        title: "Own Tapes",
        date: None,
        with_file: false,
    };
    add_album(&pool, local, &own).await;
    let report = refresh_artist(&pool, &client, local, &AlbumDeleteNotices)
        .await
        .unwrap();
    assert_eq!(
        (
            report.albums_added,
            report.albums_updated,
            report.albums_removed
        ),
        (0, 0, 0),
        "nothing changes"
    );
    assert_eq!(fake.seen().len(), asked, "no request for a local artist");
    let titles = album_titles(&pool).await;
    assert!(
        titles.contains(&(
            "local-00000000-0000-4000-8000-000000000004".to_owned(),
            "Own Tapes".to_owned()
        )),
        "{titles:?}"
    );
    let synced: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT last_info_sync FROM artists WHERE id = $1")
            .bind(local)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        synced.is_some(),
        "the scheduled refresh won't pick it again at once"
    );
}

fn command(name: &str, body: Value) -> denkeeper_db::commands::Command {
    use denkeeper_db::commands::{Command, CommandResult, Priority, Status, Trigger};
    Command {
        id: 1,
        name: name.to_owned(),
        body,
        priority: Priority::Normal,
        trigger: Trigger::Manual,
        status: Status::Started,
        result: CommandResult::Unknown,
        message: None,
        exception: None,
        requires_disk_access: false,
        is_exclusive: false,
        is_long_running: false,
        send_updates_to_client: true,
        update_scheduled_task: true,
        client_user_agent: None,
        queued_at: chrono::Utc::now(),
        started_at: None,
        ended_at: None,
        state_changed_at: chrono::Utc::now(),
        attempts: 1,
        max_attempts: 1,
        suppress_messages: false,
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn local_albums_are_never_wanted_nor_searched(pool: PgPool) {
    let app = app(&pool);
    let cookie = signed_in(&pool, &app).await;
    let alpha = add_artist(&pool, ALPHA, "Alpha Band").await;
    // Both monitored, released and missing their track's file.
    let known = Album {
        foreign: "a-missing",
        title: "Known Missing",
        date: Some("2001-01-01"),
        with_file: false,
    };
    add_album(&pool, alpha, &known).await;
    let local = Album {
        foreign: LOCAL_ALBUM,
        title: "Local Missing",
        date: Some("2001-01-01"),
        with_file: false,
    };
    let local = add_album(&pool, alpha, &local).await;

    let wanted = page(&app, &cookie, "/wanted/music/missing").await;
    assert!(wanted.contains("Known Missing"), "{wanted}");
    assert!(!wanted.contains("Local Missing"), "not wanted: {wanted}");

    let searched = denkeeper_server::music_search::music_search_commands::missing_album_search(
        &pool,
        &command("MissingAlbumSearch", json!({"artistId": alpha})),
    )
    .await
    .unwrap();
    assert_eq!(
        searched.as_deref(),
        Some("Completed search for 1 albums. 0 reports downloaded."),
        "only MusicBrainz's album is searched for"
    );

    // Its own search finds nothing to ask for either.
    let by_album = denkeeper_server::music_search::music_search_commands::album_search(
        &pool,
        &command("AlbumSearch", json!({"albumIds": [local]})),
    )
    .await
    .unwrap();
    assert_eq!(
        by_album.as_deref(),
        Some("Album search completed. 0 reports downloaded."),
        "nothing grabbed"
    );
    let last_search: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT last_search_time FROM albums WHERE id = $1")
            .bind(local)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(last_search.is_none(), "never searched for");
}

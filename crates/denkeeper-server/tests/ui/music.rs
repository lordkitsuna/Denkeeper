//! The music pages: an artist looked up and added, and Music > Library
//! Import's review.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_server::ui::ui_state::UiState;
use denkeeper_test_support::fixtures::{self, ARTIST, FlacTags};
use denkeeper_test_support::html;
use denkeeper_test_support::page::sign_in;
use serde_json::{Value, json};

use crate::{api_json, app_with_all, setup, signed_in};

fn app_with_musicbrainz(pool: &PgPool, musicbrainz: Arc<MusicBrainzClient>) -> Router {
    app_with_all(
        pool,
        "",
        None,
        UiState::new(pool.clone()),
        None,
        Some(musicbrainz),
    )
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_artist_is_looked_up_and_added_through_the_music_pages(pool: PgPool) {
    setup(&pool).await;
    let fake = FakeMusicBrainz::start().await;
    fake.serve(
        "/artist?limit=25&query=made up band",
        json!({"artists": [{"id": ARTIST, "name": "Made Up Band", "disambiguation": "UK",
                            "type": "Group", "genres": [{"name": "rock", "count": 1}]}]}),
    );
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band", "sort-name": "Band, Made Up"}),
    );
    fake.serve(
        "/release-group?limit=25&query=made up band",
        json!({"release-groups": [{"id": "a5", "title": "Fifth", "primary-type": "Album",
               "first-release-date": "2010",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}]}),
    );
    fake.serve(
        "/release-group/a5?inc=artist-credits",
        json!({"id": "a5", "title": "Fifth", "primary-type": "Album",
               "first-release-date": "2010",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    fake.serve(
        "/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group=a5",
        json!({"release-count": 1, "releases": [{"id": "b5", "title": "Fifth",
               "status": "Official", "media": [{"position": 1, "format": "CD", "tracks": [
                   {"id": "b5-t1", "number": "1", "title": "One", "position": 1,
                    "length": 1000, "recording": {"id": "b5-r1"}}]}]}]}),
    );
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let app = app_with_musicbrainz(&pool, client);
    let cookie = sign_in(&app, false).await;

    // Music sits under Movies in the sidebar.
    let index = signed_in(&app, "GET", "/music", &cookie, None).await;
    assert_eq!(index.status, StatusCode::OK, "{}", index.body);
    assert!(index.body.contains("No artists yet"), "{}", index.body);
    let movies_at = index.body.find(r#"href="/movies""#).unwrap();
    let music_at = index.body.find(r#"href="/music""#).unwrap();
    let calendar_at = index.body.find(r#"href="/calendar""#).unwrap();
    assert!(
        movies_at < music_at && music_at < calendar_at,
        "the menu orders Movies, Music, Calendar: {}",
        index.body
    );

    // Media Management's Music tab holds the music root folders and their
    // defaults (D269).
    let settings = signed_in(&app, "GET", "/settings/mediamanagement", &cookie, None).await;
    assert!(
        html::has_link(&settings.body, "/settings/music"),
        "{}",
        settings.body
    );
    let quality = api_json(&app, "/api/v1/qualityprofile").await[0]["id"].clone();
    let metadata = api_json(&app, "/api/v1/metadataprofile").await[0]["id"].clone();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path().to_str().unwrap().to_owned();
    let encoded = root.replace('/', "%2F");
    let refused = signed_in(
        &app,
        "POST",
        "/settings/music/rootfolder",
        &cookie,
        Some(&format!(
            "name=&path={encoded}&defaultQualityProfileId={quality}&defaultMetadataProfileId={metadata}&defaultMonitorOption=latest&defaultNewItemMonitorOption=new"
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body.contains(&root),
        "the form keeps what was typed"
    );
    let added_root = signed_in(
        &app,
        "POST",
        "/settings/music/rootfolder",
        &cookie,
        Some(&format!(
            "name=Music&path={encoded}&defaultQualityProfileId={quality}&defaultMetadataProfileId={metadata}&defaultMonitorOption=latest&defaultNewItemMonitorOption=new"
        )),
    )
    .await;
    assert_eq!(
        added_root.location.as_deref(),
        Some("/settings/music?notice=added")
    );
    let settings = signed_in(&app, "GET", "/settings/music", &cookie, None).await;
    assert!(settings.body.contains(&root), "{}", settings.body);
    assert!(settings.body.contains("Latest Album"), "{}", settings.body);
    let movies = signed_in(&app, "GET", "/settings/movies", &cookie, None).await;
    assert!(!movies.body.contains(&root), "not a movie root folder");

    // D181: writing audio tags is set on Metadata (D269), as the retag
    // page says.
    let tags_page = signed_in(&app, "GET", "/settings/metadata", &cookie, None).await;
    assert_eq!(
        html::selected_option(&tags_page.body, "writeAudioTags"),
        Some(("no".to_owned(), "Never".to_owned())),
        "{}",
        tags_page.body
    );
    let saved = signed_in(
        &app,
        "POST",
        "/settings/music/tags",
        &cookie,
        Some("writeAudioTags=sync&scrubAudioTags=true"),
    )
    .await;
    assert_eq!(
        saved.location.as_deref(),
        Some("/settings/metadata?notice=music")
    );
    let provider = api_json(&app, "/api/v1/config/metadataprovider").await;
    assert_eq!(provider["writeAudioTags"], "sync");
    assert_eq!(provider["scrubAudioTags"], true);
    assert_eq!(provider["embedCoverArt"], false, "unticked");
    // Back to the defaults, which the retag page below expects.
    signed_in(
        &app,
        "POST",
        "/settings/music/tags",
        &cookie,
        Some("writeAudioTags=no&embedCoverArt=true"),
    )
    .await;
    let provider = api_json(&app, "/api/v1/config/metadataprovider").await;
    assert_eq!(
        (&provider["writeAudioTags"], &provider["embedCoverArt"]),
        (&json!("no"), &json!(true))
    );

    // Look up: the form starts on the root folder's defaults; then add.
    // A link pasted from MusicBrainz looks its artist up (D191).
    let linked = signed_in(
        &app,
        "GET",
        &format!("/music/add?term=https%3A%2F%2Fmusicbrainz.org%2Fartist%2F{ARTIST}"),
        &cookie,
        None,
    )
    .await;
    assert!(
        linked.body.contains("Made Up Band") && linked.body.contains(ARTIST),
        "{}",
        linked.body
    );
    let page = signed_in(&app, "GET", "/music/add?term=made+up+band", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Made Up Band"), "{}", page.body);
    assert_eq!(
        html::selected_option(&page.body, "monitor")
            .map(|(value, _)| value)
            .as_deref(),
        Some("latest"),
        "{}",
        page.body
    );
    assert_eq!(
        html::selected_option(&page.body, "monitorNewItems")
            .map(|(value, _)| value)
            .as_deref(),
        Some("new"),
        "{}",
        page.body
    );
    let form = format!(
        "term=made+up+band&foreignArtistId={ARTIST}&artistName=Made+Up+Band&rootFolderPath={encoded}&monitor=latest&monitorNewItems=new&qualityProfileId={quality}&metadataProfileId={metadata}"
    );
    let added = signed_in(&app, "POST", "/music/add", &cookie, Some(&form)).await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    assert_eq!(
        added.location,
        Some(format!("/music/{ARTIST}?notice=added"))
    );
    let twice = signed_in(&app, "POST", "/music/add", &cookie, Some(&form)).await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST);
    assert!(
        twice.body.contains("This artist has already been added."),
        "{}",
        twice.body
    );
    let stored = api_json(&app, "/api/v1/artist").await;
    assert_eq!(stored[0]["monitorNewItems"], "new");
    assert_eq!(stored[0]["addOptions"]["monitor"], "latest");

    let index = signed_in(&app, "GET", "/music", &cookie, None).await;
    assert!(index.body.contains("Made Up Band"), "{}", index.body);
    assert!(
        html::has_link(&index.body, &format!("/music/{ARTIST}")),
        "{}",
        index.body
    );
    let again = signed_in(&app, "GET", "/music/add?term=made+up+band", &cookie, None).await;
    assert!(
        again.body.contains("Already in your library"),
        "{}",
        again.body
    );
    // The artist's page: no albums until a refresh brings them; one
    // stored here stands in for it.
    let page = signed_in(
        &app,
        "GET",
        &format!("/music/{ARTIST}?notice=added"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Artist added"), "{}", page.body);
    assert!(page.body.contains("No albums yet"), "{}", page.body);
    let album: i32 = denkeeper_db::sqlx::query_scalar(
        "INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title, album_type,
                             release_date, monitored)
         SELECT artist_metadata_id, 'a1', 'Made Up Album', 'madeupalbum', 'EP', '2004-05-06', false
         FROM artists RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let page = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    assert!(page.body.contains("<h2>EP"), "{}", page.body);
    assert!(page.body.contains("Made Up Album"), "{}", page.body);
    assert!(page.body.contains("2004-05-06"), "{}", page.body);
    let monitored = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/album/{album}/monitor"),
        &cookie,
        Some("monitored=true"),
    )
    .await;
    assert_eq!(
        monitored.location,
        Some(format!("/music/{ARTIST}?notice=monitor"))
    );
    let albums = api_json(&app, "/api/v1/album").await;
    assert_eq!(albums[0]["monitored"], true);
    // A whole type at once (D191): the EPs, not the albums.
    denkeeper_db::sqlx::query(
        "INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title, album_type,
                             release_date, monitored)
         SELECT artist_metadata_id, 'a2', 'Other EP', 'otherep', 'EP', DATE '2005-05-06', true
         FROM artists UNION ALL
         SELECT artist_metadata_id, 'a3', 'Long Player', 'longplayer', 'Album', DATE '2006-05-06', true
         FROM artists",
    )
    .execute(&pool)
    .await
    .unwrap();
    let page = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    assert!(
        page.body
            .contains(&format!(r#"action="/music/{ARTIST}/albums/monitor""#))
            && html::input_values(&page.body, "albumType")
                .iter()
                .any(|kind| kind == "EP"),
        "{}",
        page.body
    );
    let unmonitored = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/albums/monitor"),
        &cookie,
        Some("albumType=EP&monitored=false"),
    )
    .await;
    assert_eq!(
        unmonitored.location,
        Some(format!("/music/{ARTIST}?notice=monitor"))
    );
    let monitored_titles: Vec<String> =
        denkeeper_db::sqlx::query_scalar("SELECT title FROM albums WHERE monitored ORDER BY title")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(monitored_titles, ["Long Player"]);
    // The page's simple buttons act in place (D250): an album's toggle
    // and its type's swap that type's albums, the artist's the header,
    // the commands only the messages; the album filter stays on the way
    // back, so the answer is the page acted on.
    let page = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    let eps = crate::inline_region(&page.body, "section", "albums-ep")
        .unwrap_or_else(|| panic!("the EPs are a region: {}", page.body));
    for label in ["Monitor All", "Unmonitor All", "Monitor Made Up Album"] {
        assert_eq!(
            crate::inline_of(eps, label).as_deref(),
            Some(""),
            "{label}: {eps}"
        );
    }
    let header = crate::inline_region(&page.body, "section", "artist-header")
        .unwrap_or_else(|| panic!("the header is a region: {}", page.body));
    assert_eq!(
        crate::inline_of(header, "Unmonitor artist")
            .or_else(|| crate::inline_of(header, "Monitor artist"))
            .as_deref(),
        Some(""),
        "{header}"
    );
    for label in ["Refresh", "Search Monitored"] {
        assert_eq!(
            crate::inline_of(&page.body, label).as_deref(),
            Some("messages"),
            "{label}: {}",
            page.body
        );
    }
    assert!(
        page.body.contains("<div data-inline-messages>"),
        "the messages swapped with the regions: {}",
        page.body
    );
    let filtered = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/albums/monitor"),
        &cookie,
        Some("albumType=EP&monitored=false&albums=withFiles"),
    )
    .await;
    assert_eq!(
        filtered.location,
        Some(format!("/music/{ARTIST}?notice=monitor&albums=withFiles"))
    );
    denkeeper_db::sqlx::query("DELETE FROM albums WHERE foreign_album_id IN ('a2', 'a3')")
        .execute(&pool)
        .await
        .unwrap();
    denkeeper_db::sqlx::query("UPDATE albums SET monitored = true WHERE foreign_album_id = 'a1'")
        .execute(&pool)
        .await
        .unwrap();
    // The album's page: its releases, the monitored one's tracks.
    denkeeper_db::sqlx::query(
        "WITH r AS (
             INSERT INTO album_releases (album_id, foreign_release_id, title, status, media,
                                         track_count, monitored, countries)
             VALUES ($1, 'b1', 'Made Up Album', 'Official',
                     '[{\"mediumNumber\": 1, \"mediumName\": \"\", \"mediumFormat\": \"CD\"}]', 2,
                     true, '{GB}'),
                    ($1, 'b2', 'Made Up Album', 'Official', '[]', 0, false, '{US}')
             RETURNING id, foreign_release_id)
         INSERT INTO tracks (album_release_id, foreign_track_id, foreign_recording_id,
                             artist_metadata_id, track_number, absolute_track_number, title,
                             duration, medium_number)
         SELECT r.id, 't' || n, 'rec' || n, (SELECT artist_metadata_id FROM artists), n::text, n,
                'Song ' || n, 61000 * n, 1
         FROM r, generate_series(1, 2) n WHERE r.foreign_release_id = 'b1'",
    )
    .bind(album)
    .execute(&pool)
    .await
    .unwrap();
    let page = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    assert!(
        html::has_link(&page.body, "/music/album/a1"),
        "{}",
        page.body
    );
    let page = signed_in(&app, "GET", "/music/album/a1", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(page.body.contains("Disc 1 (CD)"), "{}", page.body);
    assert!(page.body.contains("Song 2"), "{}", page.body);
    assert!(page.body.contains("2:02"), "{}", page.body);
    assert!(
        page.body.contains("(CD, 2 tracks, United Kingdom)"),
        "{}",
        page.body
    );
    assert!(
        html::has_link(&page.body, &format!("/music/{ARTIST}")),
        "{}",
        page.body
    );
    // Its searches, Manual Import on the artist's folder, each track's state.
    assert!(
        html::has_link_text(&page.body, "/music/album/a1/search", "Interactive Search")
            && page.body.contains(r#"href="/music/import?folder="#)
            && html::has_text(&page.body, "span", "episode-state missing", "Missing"),
        "{}",
        page.body
    );
    let search = signed_in(&app, "GET", "/music/album/a1/search?run=1", &cookie, None).await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.body);
    assert!(
        search.body.contains("Back to Album") && search.body.contains("No indexers to search"),
        "{}",
        search.body
    );
    // In the artist's folder under the root, which a delete refuses to
    // touch while it is empty (an unmounted disk).
    let kept_path = disk.path().join("Made Up Band").join("01 Song 1.flac");
    std::fs::create_dir_all(kept_path.parent().unwrap()).unwrap();
    std::fs::write(&kept_path, vec![0_u8; 2048]).unwrap();
    let file_id: i32 = denkeeper_db::sqlx::query_scalar(
        "WITH f AS (INSERT INTO track_files (album_id, path, size, modified, quality_id)
                    VALUES ($1, $2, 2048, now(), 6) RETURNING id),
              t AS (UPDATE tracks SET track_file_id = (SELECT id FROM f)
                    WHERE foreign_track_id = 't1')
         SELECT id FROM f",
    )
    .bind(album)
    .bind(kept_path.to_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    let page = signed_in(&app, "GET", "/music/album/a1", &cookie, None).await;
    assert!(
        html::elements(&page.body, "span")
            .iter()
            .any(|state| state.has_classes("episode-state downloaded"))
            && page.body.contains(kept_path.to_str().unwrap())
            && page
                .body
                .contains(&format!("/music/album/a1/file/{file_id}/delete")),
        "the track's file and its row: {}",
        page.body
    );
    let deleted = signed_in(
        &app,
        "POST",
        &format!("/music/album/a1/file/{file_id}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        deleted.location.as_deref(),
        Some("/music/album/a1?notice=fileDeleted"),
        "{} {}",
        deleted.status,
        deleted.body
    );
    assert_eq!(
        api_json(&app, &format!("/api/v1/trackfile?albumId={album}")).await,
        json!([])
    );
    let other_release: i64 = denkeeper_db::sqlx::query_scalar(
        "SELECT id::int8 FROM album_releases WHERE foreign_release_id = 'b2'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let chosen = signed_in(
        &app,
        "POST",
        "/music/album/a1/release",
        &cookie,
        Some(&format!("releaseId={other_release}")),
    )
    .await;
    assert_eq!(
        chosen.location.as_deref(),
        Some("/music/album/a1?notice=release")
    );
    let stored = api_json(&app, &format!("/api/v1/album/{album}")).await;
    assert_eq!(stored["anyReleaseOk"], false);
    assert_eq!(stored["releases"][1]["monitored"], true);
    assert_eq!(stored["releases"][0]["monitored"], false);
    let page = signed_in(&app, "GET", "/music/album/a1", &cookie, None).await;
    assert!(
        page.body.contains("No tracks"),
        "the chosen release has none"
    );
    let searched = signed_in(&app, "POST", "/music/album/a1/search", &cookie, Some("")).await;
    assert_eq!(
        searched.location.as_deref(),
        Some("/music/album/a1?notice=AlbumSearch")
    );
    let search = api_json(&app, "/api/v1/command").await;
    let search = search
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "AlbumSearch")
        .expect("AlbumSearch queued")
        .clone();
    assert_eq!(search["body"]["albumIds"], json!([album]));
    let flipped = signed_in(&app, "POST", "/music/album/a1/monitor", &cookie, Some("")).await;
    assert_eq!(
        flipped.location.as_deref(),
        Some("/music/album/a1?notice=monitor")
    );
    assert_eq!(
        api_json(&app, &format!("/api/v1/album/{album}")).await["monitored"],
        false
    );
    let missing = signed_in(&app, "GET", "/music/album/nope", &cookie, None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let other = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/album/9999/monitor"),
        &cookie,
        Some("monitored=true"),
    )
    .await;
    assert_eq!(other.status, StatusCode::NOT_FOUND);
    let flipped = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/monitor"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        flipped.location,
        Some(format!("/music/{ARTIST}?notice=monitor"))
    );
    assert_eq!(
        api_json(&app, "/api/v1/artist").await[0]["monitored"],
        false
    );
    let refreshed = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/refresh"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        refreshed.location,
        Some(format!("/music/{ARTIST}?notice=RefreshArtist"))
    );
    let queued: i64 = denkeeper_db::sqlx::query_scalar(
        "SELECT count(*) FROM commands WHERE name = 'RefreshArtist'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued, 2, "the add's and this one");
    let searched = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/search"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        searched.location,
        Some(format!("/music/{ARTIST}?notice=ArtistSearch")),
        "{:?} {}",
        searched.status,
        searched.body
    );
    let search = api_json(&app, "/api/v1/command").await;
    let search = search
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "ArtistSearch")
        .expect("ArtistSearch queued")
        .clone();
    assert_eq!(
        search["body"]["artistId"],
        api_json(&app, "/api/v1/artist").await[0]["id"]
    );

    // Music > Manual Import: a folder's files matched to the album's
    // tracks; Import queues Lidarr's `ManualImport`, refused for a row
    // whose album changed without a Recheck.
    let offered = tempfile::tempdir().unwrap();
    let folder = offered.path().join("Made Up Band - Made Up Album (2004)");
    std::fs::create_dir_all(&folder).unwrap();
    for number in [1, 2] {
        tagged_flac(
            &folder.join(format!("0{number} Song {number}.flac")),
            "Made Up Album",
            &format!("Song {number}"),
            number,
        );
    }
    let encode =
        |text: &str| -> String { url::form_urlencoded::byte_serialize(text.as_bytes()).collect() };
    let folder_text = folder.display().to_string();
    let listed = signed_in(
        &app,
        "GET",
        &format!("/music/import?folder={}", encode(&folder_text)),
        &cookie,
        None,
    )
    .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
    assert!(
        html::has_link(&listed.body, "/music/import"),
        "in the sidebar"
    );
    assert!(listed.body.contains("01 Song 1"), "{}", listed.body);
    assert!(listed.body.contains("1. Song 1"), "{}", listed.body);
    assert_eq!(
        html::selected_option(&listed.body, "album_0"),
        Some((album.to_string(), "Made Up Album (2004)".to_owned())),
        "{}",
        listed.body
    );
    let (release, track): (i32, i32) = denkeeper_db::sqlx::query_as(
        "SELECT r.id, t.id FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
         WHERE r.foreign_release_id = 'b1' AND t.title = 'Song 1'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let path = encode(&folder.join("01 Song 1.flac").display().to_string());
    let form = |checked_album: i32| {
        format!(
            "folder={}&importMode=copy&action=import&import_0=on&path_0={path}&name_0=01+Song+1&album_0={album}&checkedAlbum_0={checked_album}&release_0={release}&trackIds_0={track}&quality_0=6&revisionVersion_0=1&revisionReal_0=0&releaseGroup_0=",
            encode(&folder_text)
        )
    };
    let unchecked = signed_in(&app, "POST", "/music/import", &cookie, Some(&form(0))).await;
    assert!(
        unchecked
            .body
            .contains("Choose an album and Recheck for: 01 Song 1"),
        "{}",
        unchecked.body
    );
    let imported = signed_in(&app, "POST", "/music/import", &cookie, Some(&form(album))).await;
    assert_eq!(
        imported.location.as_deref(),
        Some("/system/tasks?queued=ManualImport")
    );
    let queued: Value =
        denkeeper_db::sqlx::query_scalar("SELECT body FROM commands WHERE name = 'ManualImport'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queued["files"][0]["albumId"], json!(album));
    assert_eq!(queued["files"][0]["trackIds"], json!([track]));
    assert_eq!(queued["importMode"], "copy");
    assert!(queued["files"][0]["artistId"].is_i64(), "{queued}");

    // Edit, with the API's validation on the form.
    let edit = signed_in(&app, "GET", &format!("/music/{ARTIST}/edit"), &cookie, None).await;
    assert_eq!(
        html::selected_option(&edit.body, "monitorNewItems")
            .map(|(value, _)| value)
            .as_deref(),
        Some("new"),
        "{}",
        edit.body
    );
    let bad = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/edit"),
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=none&qualityProfileId=9999&metadataProfileId={metadata}&path={encoded}%2FMade+Up+Band"
        )),
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(
        bad.body.contains("Quality Profile does not exist"),
        "{}",
        bad.body
    );
    let saved = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/edit"),
        &cookie,
        Some(&format!(
            "monitored=on&monitorNewItems=none&qualityProfileId={quality}&metadataProfileId={metadata}&path={encoded}%2FElsewhere"
        )),
    )
    .await;
    assert_eq!(
        saved.location,
        Some(format!("/music/{ARTIST}?notice=saved"))
    );
    let stored = api_json(&app, "/api/v1/artist").await;
    assert_eq!(stored[0]["monitorNewItems"], "none");
    assert_eq!(stored[0]["monitored"], true);
    assert_eq!(stored[0]["path"], format!("{root}/Elsewhere"));

    // Delete.
    let confirm = signed_in(
        &app,
        "GET",
        &format!("/music/{ARTIST}/delete"),
        &cookie,
        None,
    )
    .await;
    assert!(
        confirm.body.contains("Delete Artist Folder"),
        "{}",
        confirm.body
    );
    assert!(
        confirm.body.contains("Add List Exclusion"),
        "the delete confirmation offers to exclude the artist from lists: {}",
        confirm.body
    );
    let again = signed_in(&app, "GET", "/music/add?term=made+up+band", &cookie, None).await;
    // Albums are found too; one for the library's artist is added to it
    // (Lidarr's add album modal).
    assert!(again.body.contains("Fifth"), "{}", again.body);
    let artist_path = api_json(&app, "/api/v1/artist").await[0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        html::input_values(&again.body, "path").contains(&artist_path),
        "{}",
        again.body
    );
    let form = format!(
        "term=made+up+band&foreignAlbumId=a5&foreignArtistId={ARTIST}&artistName=Made+Up+Band&path={}&qualityProfileId={quality}&metadataProfileId={metadata}&monitored=on",
        artist_path.replace('/', "%2F").replace(' ', "+")
    );
    let added = signed_in(&app, "POST", "/music/add/album", &cookie, Some(&form)).await;
    assert_eq!(
        added.location.as_deref(),
        Some("/music/album/a5?notice=added"),
        "{}",
        added.body
    );
    let album = api_json(&app, "/api/v1/album?foreignAlbumId=a5").await;
    assert_eq!(album[0]["monitored"], true, "{album}");
    let twice = signed_in(&app, "POST", "/music/add/album", &cookie, Some(&form)).await;
    assert_eq!(twice.status, StatusCode::BAD_REQUEST);
    assert!(
        twice.body.contains("This album has already been added."),
        "{}",
        twice.body
    );
    let page = signed_in(&app, "GET", "/music/album/a5?notice=added", &cookie, None).await;
    assert!(page.body.contains("Album added."), "{}", page.body);

    // The calendar shows the album on its release day (D177).
    let released = api_json(&app, "/api/v1/album?foreignAlbumId=a5").await[0]["releaseDate"]
        .as_str()
        .unwrap()[..10]
        .to_owned();
    let calendar = signed_in(
        &app,
        "GET",
        &format!("/calendar?view=agenda&date={released}&unmonitored=true"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(calendar.status, StatusCode::OK, "{}", calendar.body);
    assert!(
        html::has_link_text(&calendar.body, "/music/album/a5", "Fifth")
            && calendar
                .body
                .contains("/feed/v1/calendar/lidarr.ics?apikey="),
        "{}",
        calendar.body
    );
    let searched = signed_in(
        &app,
        "POST",
        "/calendar/search",
        &cookie,
        Some(&format!("view=day&date={released}&unmonitored=true")),
    )
    .await;
    assert!(
        searched
            .location
            .as_deref()
            .is_some_and(|to| to.ends_with("notice=searching")),
        "{} {}",
        searched.status,
        searched.body
    );
    let album_id = api_json(&app, "/api/v1/album?foreignAlbumId=a5").await[0]["id"].clone();
    let queued: Value = denkeeper_db::sqlx::query_scalar(
        "SELECT body FROM commands WHERE name = 'AlbumSearch' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued["albumIds"], json!([album_id]));

    // Wanted: the episodes' and movies' lists link the music's.
    let page = signed_in(&app, "GET", "/wanted/missing", &cookie, None).await;
    assert!(
        html::has_link_text(&page.body, "/wanted/music/missing", "Music"),
        "{}",
        page.body
    );
    let page = signed_in(&app, "GET", "/wanted/movies/cutoffunmet", &cookie, None).await;
    assert!(
        html::has_link_text(&page.body, "/wanted/music/cutoffunmet", "Music"),
        "{}",
        page.body
    );
    let page = signed_in(&app, "GET", "/wanted/music/missing", &cookie, None).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert!(
        html::has_link_text(&page.body, "/music/album/a5", "Fifth")
            && html::has_link_text(&page.body, &format!("/music/{ARTIST}"), "Made Up Band"),
        "{}",
        page.body
    );
    let page = signed_in(&app, "GET", "/wanted/music/cutoffunmet", &cookie, None).await;
    assert!(
        page.body.contains("No albums below their cutoff"),
        "{}",
        page.body
    );
    let searched = signed_in(
        &app,
        "POST",
        "/wanted/music/search",
        &cookie,
        Some("from=%2Fwanted%2Fmusic%2Fmissing&monitored=true"),
    )
    .await;
    assert_eq!(
        searched.location.as_deref(),
        Some("/wanted/music/missing?monitored=true&notice=MissingAlbumSearch")
    );
    let unmonitored = signed_in(
        &app,
        "POST",
        "/wanted/music/selected",
        &cookie,
        Some(&format!(
            "back=%2Fwanted%2Fmusic%2Fmissing%3Fmonitored%3Dtrue&action=unmonitor&ids={album_id}"
        )),
    )
    .await;
    assert_eq!(
        unmonitored.location.as_deref(),
        Some("/wanted/music/missing?monitored=true&notice=unmonitored")
    );
    assert_eq!(
        api_json(&app, "/api/v1/album?foreignAlbumId=a5").await[0]["monitored"],
        false
    );

    // Preview Rename and Preview Retag on the artist's page (no files
    // here), each queuing its command for the checked files.
    let page = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    assert!(
        html::has_link_text(
            &page.body,
            &format!("/music/{ARTIST}/retag"),
            "Preview Retag"
        ),
        "{}",
        page.body
    );
    let retag = signed_in(
        &app,
        "GET",
        &format!("/music/{ARTIST}/retag"),
        &cookie,
        None,
    )
    .await;
    assert_eq!(retag.status, StatusCode::OK, "{}", retag.body);
    assert!(
        retag.body.contains("Writing audio tags is off")
            && retag
                .body
                .contains("Every file's tags already match the library."),
        "{}",
        retag.body
    );
    let rename = signed_in(
        &app,
        "GET",
        &format!("/music/{ARTIST}/rename"),
        &cookie,
        None,
    )
    .await;
    assert!(
        rename
            .body
            .contains("Every file is already named as the settings say."),
        "{}",
        rename.body
    );
    let queued = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/retag"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        queued.location,
        Some(format!("/music/{ARTIST}?notice=RetagFiles"))
    );
    let page = signed_in(
        &app,
        "GET",
        &format!("/music/{ARTIST}?notice=RetagFiles"),
        &cookie,
        None,
    )
    .await;
    assert!(page.body.contains("Retag queued."), "{}", page.body);
    let missing = signed_in(&app, "GET", "/music/0000/retag", &cookie, None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let deleted = signed_in(
        &app,
        "POST",
        &format!("/music/{ARTIST}/delete"),
        &cookie,
        Some("addImportListExclusion=on"),
    )
    .await;
    assert_eq!(deleted.location.as_deref(), Some("/music"));
    assert_eq!(api_json(&app, "/api/v1/artist").await, json!([]));
    let excluded = api_json(&app, "/api/v1/importlistexclusion").await;
    assert_eq!(excluded[0]["foreignId"], ARTIST, "excluded as asked");
    let gone = signed_in(&app, "GET", &format!("/music/{ARTIST}"), &cookie, None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);

    let folder = api_json(&app, "/api/v1/rootfolder").await[0]["id"].clone();
    let removed = signed_in(
        &app,
        "POST",
        &format!("/settings/music/rootfolder/{folder}/delete"),
        &cookie,
        Some(""),
    )
    .await;
    assert_eq!(
        removed.location.as_deref(),
        Some("/settings/music?notice=deleted")
    );
}

/// A minimal FLAC file with Vorbis comments, as the music suites write
/// them: one second of silence, tagged for Made Up Band in 2004.
fn tagged_flac(path: &std::path::Path, album: &str, title: &str, track: u32) {
    fixtures::tagged_flac(
        path,
        Duration::from_secs(1),
        &FlacTags {
            title: Some(title),
            artist: Some("Made Up Band"),
            album_artist: Some("Made Up Band"),
            album: Some(album),
            track: Some(track),
            disc: Some(1),
            date: Some("2004"),
            release_id: None,
        },
    );
}

/// Music > Library Import (D198): a music root folder's albums listed
/// with the release each is taken for, filtered by status and paged; a
/// confirmation, a pick not offered refused, a local album, a search, an
/// album left out and back, and the bulk confirmations written at once;
/// Add queues the confirmed albums' add, and an added album says so.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_music_library_import_page_reviews_albums_before_adding(pool: PgPool) {
    use denkeeper_db::music::{self, FolderAlbumIdentification, FoundFolderAlbum};
    const RELEASE: &str = "21111111-2222-3333-4444-555555555555";
    setup(&pool).await;
    let fake = FakeMusicBrainz::start().await;
    let client =
        Arc::new(MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO).unwrap());
    let app = app_with_musicbrainz(&pool, client);
    let cookie = sign_in(&app, false).await;
    let settings = music::MusicRootFolderSettings {
        name: "Music".to_owned(),
        default_metadata_profile_id: music::music_metadata_profiles(&pool).await.unwrap()[0].id,
        default_quality_profile_id: music::music_quality_profiles(&pool).await.unwrap()[0].id,
        default_monitor_option: "all".to_owned(),
        default_new_item_monitor_option: "all".to_owned(),
        default_tags: Vec::new(),
    };
    let root_id = music::insert_music_root_folder(&pool, "/music", &settings)
        .await
        .unwrap()
        .id;

    // The sidebar and the music index lead to the page, which lists the
    // music root folders.
    let index = signed_in(&app, "GET", "/music/libraryimport", &cookie, None).await;
    assert_eq!(index.status, StatusCode::OK, "{}", index.body);
    assert!(
        html::has_link(&index.body, "/music/libraryimport")
            && html::has_link(&index.body, &format!("/music/libraryimport?root={root_id}")),
        "{}",
        index.body
    );
    let music_index = signed_in(&app, "GET", "/music", &cookie, None).await;
    assert!(
        html::elements(&music_index.body, "a").iter().any(|link| {
            link.has_classes("tool-button")
                && link.attribute("href") == Some("/music/libraryimport")
        }),
        "{}",
        music_index.body
    );

    // Looking at the folders queues their walk and identification.
    let looked = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some(&format!("root={root_id}&action=identify")),
    )
    .await;
    assert_eq!(looked.status, StatusCode::SEE_OTHER, "{}", looked.body);
    assert!(
        looked
            .location
            .as_deref()
            .is_some_and(|to| to.starts_with(&format!("/music/libraryimport?root={root_id}&"))),
        "{:?}",
        looked.location
    );
    let queued: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM commands
         WHERE name = 'IdentifyMusicFolders'
           AND body = jsonb_build_object('rootFolderId', $1::integer)",
    )
    .bind(root_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(queued, 1, "the identification is queued");

    // The stub registry runs nothing: 55 albums are listed here, four of
    // them identified as a match, one to check, a local album and a
    // failed lookup.
    let found: Vec<FoundFolderAlbum> = (1..=55)
        .map(|n| FoundFolderAlbum {
            folder: format!("/music/Album {n:02}"),
            name: format!("Album {n:02}"),
            group_key: String::new(),
            files: vec![format!("/music/Album {n:02}/01.flac")],
            tag_album: Some(format!("Album {n:02}")),
            tag_artist: Some("Made Up Band".to_owned()),
            tag_year: Some(2001),
        })
        .collect();
    music::sync_folder_albums(&pool, root_id, &found, &[])
        .await
        .unwrap();
    let rows = music::folder_albums(&pool, root_id, &[], 0, 100)
        .await
        .unwrap();
    assert_eq!(rows.len(), 55, "all listed");
    let id = |n: usize| rows[n - 1].id;
    let candidates = json!([{
        "foreignReleaseId": RELEASE, "foreignAlbumId": "31111111-2222-3333-4444-555555555555",
        "title": "First", "artistName": "Made Up Band",
        "foreignArtistId": "11111111-2222-3333-4444-555555555555", "year": 2001,
        "trackCount": 1, "matched": 1, "distance": 0.02, "worstTrack": 0.0, "existing": false,
        "format": "CD", "country": ""
    }]);
    for (n, status, chosen, offered, message) in [
        (1, "proposed", Some(RELEASE), true, None),
        (2, "guessed", Some(RELEASE), true, Some("Not a sure match")),
        (
            3,
            "local",
            Some("local"),
            false,
            Some("MusicBrainz has nothing like it"),
        ),
        (
            4,
            "error",
            None,
            false,
            Some("MusicBrainz failed (made up)"),
        ),
    ] {
        let identification = FolderAlbumIdentification {
            status: status.to_owned(),
            basis: (status != "error").then(|| "tags".to_owned()),
            term: Some(format!("Album {n:02} by Made Up Band")),
            candidates: if offered {
                candidates.clone()
            } else {
                json!([])
            },
            chosen: chosen.map(str::to_owned),
            message: message.map(str::to_owned),
        };
        assert!(
            music::write_folder_album_identification(
                &pool,
                id(n),
                &rows[n - 1].files,
                rows[n - 1].updated_at,
                &identification
            )
            .await
            .unwrap(),
            "album {n} identified"
        );
    }
    let here = format!("/music/libraryimport?root={root_id}");
    let shown = signed_in(&app, "GET", &here, &cookie, None).await;
    assert_eq!(shown.status, StatusCode::OK, "{}", shown.body);
    for expected in [
        r#"data-live="musicfolders" data-live-every="10""#,
        "4 of 55 albums identified",
        "All (55)",
        "Match (1)",
        "Check (1)",
        "Local (1)",
        "Needs you (1)",
        "First - Made Up Band (2001) CD, 1 of 1 tracks, 98% match",
        "Local album: Album 03 by Made Up Band",
        "1 file, FLAC",
        "Confirm the 1 sure matches",
        "Confirm the 1 local albums",
        "Page 1 of 2",
        "Album 50",
    ] {
        assert!(shown.body.contains(expected), "{expected}: {}", shown.body);
    }
    assert!(
        !shown.body.contains("Album 51"),
        "50 a page: {}",
        shown.body
    );
    // An album's buttons act in place; the root folder's reload (D247).
    let buttons = html::elements(&shown.body, "button");
    let inline = |value: &str| {
        buttons
            .iter()
            .find(|button| button.attribute("value") == Some(value))
            .map(|button| button.has_attribute("data-inline"))
    };
    for (value, expected) in [
        (format!("confirm:{}", id(2)), true),
        (format!("local:{}", id(2)), true),
        (format!("skip:{}", id(2)), true),
        (format!("search:{}", id(2)), true),
        ("search".to_owned(), true),
        ("confirmSure".to_owned(), false),
        ("identify".to_owned(), false),
    ] {
        assert_eq!(inline(&value), Some(expected), "{value}: {}", shown.body);
    }
    assert!(
        shown.body.contains("<div data-inline-messages>"),
        "the messages swapped with the section: {}",
        shown.body
    );
    let second = signed_in(
        &app,
        "GET",
        &format!("{here}&show=all&page=2"),
        &cookie,
        None,
    )
    .await;
    assert!(
        second.body.contains("Album 51")
            && second.body.contains("Page 2 of 2")
            && !second.body.contains("Album 50"),
        "{}",
        second.body
    );
    let matches = signed_in(&app, "GET", &format!("{here}&show=match"), &cookie, None).await;
    assert!(
        matches.body.contains("Album 01") && !matches.body.contains("Album 02"),
        "{}",
        matches.body
    );

    // A pick that wasn't offered is refused; each choice is written at
    // once, back on the same filter.
    let refused = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some(&format!(
            "root={root_id}&show=check&page=1&action=confirm%3A{id}&choice_{id}=nope",
            id = id(2)
        )),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert!(
        refused.body.contains("Pick one of the releases offered"),
        "{}",
        refused.body
    );
    let confirmed = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some(&format!(
            "root={root_id}&show=check&page=1&action=confirm%3A{id}&choice_{id}={RELEASE}",
            id = id(2)
        )),
    )
    .await;
    assert_eq!(
        confirmed.status,
        StatusCode::SEE_OTHER,
        "{}",
        confirmed.body
    );
    assert!(
        confirmed.location.as_deref().is_some_and(|to| to
            .contains("show=check&page=1&notice=confirmed")
            && to.ends_with("#albums")),
        "the first row's action comes back to the table: {:?}",
        confirmed.location
    );
    // A later row's comes back to the row above it, which stays listed.
    let listed = html::elements(&shown.body, "input");
    let previous = listed
        .iter()
        .find(|input| input.attribute("name") == Some(&format!("previous_{}", id(5))))
        .and_then(|input| input.attribute("value"))
        .map(str::to_owned);
    let above = previous
        .as_deref()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value > 0);
    assert!(above.is_some(), "album 5 has a row above: {previous:?}");
    let above = above.unwrap_or_default();
    assert!(
        shown.body.contains(&format!(r#"<tr id="album-{above}">"#)),
        "the row above has its anchor: {}",
        shown.body
    );
    let skipped = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some(&format!(
            "root={root_id}&action=skip%3A{id}&previous_{id}={above}",
            id = id(5)
        )),
    )
    .await;
    assert!(
        skipped
            .location
            .as_deref()
            .is_some_and(|to| to.ends_with(&format!("#album-{above}"))),
        "{:?}",
        skipped.location
    );
    let included = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some(&format!("root={root_id}&action=include%3A{}", id(5))),
    )
    .await;
    assert_eq!(included.status, StatusCode::SEE_OTHER, "{}", included.body);
    for form in [
        format!("root={root_id}&action=local%3A{}", id(5)),
        format!("root={root_id}&action=skip%3A{}", id(6)),
        format!("root={root_id}&action=skip%3A{}", id(7)),
        format!("root={root_id}&action=include%3A{}", id(7)),
        format!("root={root_id}&action=confirmLocal"),
        format!("root={root_id}&action=confirmSure"),
        format!(
            "root={root_id}&action=search%3A{id}&term_{id}=First",
            id = id(3)
        ),
        // Enter in a search field searches for that album.
        format!(
            "root={root_id}&action=search&term_{}=&term_{}=Second",
            id(8),
            id(9)
        ),
    ] {
        let done = signed_in(&app, "POST", "/music/libraryimport", &cookie, Some(&form)).await;
        assert_eq!(done.status, StatusCode::SEE_OTHER, "{form}: {}", done.body);
    }
    let state = |n: usize| {
        let pool = pool.clone();
        let id = id(n);
        async move {
            let row = music::folder_album(&pool, id).await.unwrap().unwrap();
            (row.status, row.chosen, row.basis, row.term)
        }
    };
    let search = || Some("search".to_owned());
    assert_eq!(
        (state(1).await.0, state(2).await.0),
        ("confirmed".to_owned(), "confirmed".to_owned()),
        "the sure match and the checked one confirmed"
    );
    assert_eq!(
        state(5).await,
        ("confirmed".to_owned(), Some("local".to_owned()), None, None),
        "a waiting album confirmed as a local album"
    );
    assert_eq!(state(6).await.0, "skipped", "left out");
    assert_eq!(state(7).await.0, "pending", "back, never identified");
    assert_eq!(
        state(3).await,
        (
            "pending".to_owned(),
            Some("local".to_owned()),
            search(),
            Some("First".to_owned())
        ),
        "confirmed as local, then searched: pending with the search"
    );
    assert_eq!(
        (state(8).await.2, state(9).await.3),
        (None, Some("Second".to_owned())),
        "Enter searches for the album whose field has text"
    );
    let any_artist: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM artists)")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!any_artist, "nothing is added before Add");

    // Add queues the confirmed albums' add.
    let added = signed_in(
        &app,
        "POST",
        "/music/libraryimport",
        &cookie,
        Some(&format!("root={root_id}&action=add")),
    )
    .await;
    assert_eq!(added.status, StatusCode::SEE_OTHER, "{}", added.body);
    assert!(
        added
            .location
            .as_deref()
            .is_some_and(|to| to.contains("notice=adding&count=3")),
        "{:?}",
        added.location
    );
    let adds: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'AddMusicFolders'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(adds, 1, "the add is queued");
    let waiting = signed_in(&app, "GET", &here, &cookie, None).await;
    assert!(
        waiting
            .body
            .contains("Adding the confirmed albums: 3 to go"),
        "{}",
        waiting.body
    );

    // An album the add finished says what it did.
    music::finish_folder_album(&pool, id(1), "added", Some("Added with its 1 file"), None)
        .await
        .unwrap();
    let after = signed_in(&app, "GET", &format!("{here}&show=added"), &cookie, None).await;
    assert!(
        after.body.contains("Added with its 1 file") && after.body.contains(">Added<"),
        "{}",
        after.body
    );
}

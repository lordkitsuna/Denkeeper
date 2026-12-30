//! Music > Library Import's add (D198, steps 23b to 23e) against
//! PostgreSQL (`db-tests`): confirmed album folders added from a fake
//! MusicBrainz, or as local albums, their files moved, renamed and
//! tagged, their other files carried, a copy left for Activity > Cleanup
//! only where the library has its tracks, and removed from there to the
//! recycle bin, and a stop picked up again.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test music_library_add
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// helper functions.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_db::music::{self, MusicRootFolderSettings};
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_metadata::cover_art::CoverArtClient;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_organizer::track_file_name_builder::MusicNamingConfig;
use denkeeper_server::downloads::cleanup;
use denkeeper_server::folders::Folders;
use denkeeper_server::music_library_import::add_job;
use denkeeper_test_support::app::TestFolders;
use denkeeper_test_support::fixtures::{ARTIST, FlacTags, tagged_flac};
use serde_json::{Value, json};
use sqlx::PgPool;

/// The smallest JPEG header lofty takes for a picture, and its end.
const FOLDER_JPEG: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 0xFF, 0xD9,
];

/// The Cover Art Archive's front, told apart from the folder's.
fn archive_jpeg() -> Vec<u8> {
    let mut bytes = FOLDER_JPEG.to_vec();
    bytes.extend(b"archive");
    bytes
}

/// The album `First` by Made Up Band as tagged files in `folder`.
fn first_album(folder: &Path, extension: &str) -> Vec<PathBuf> {
    album_files(folder, extension, &[(1, "One"), (2, "Two")])
}

/// `tracks` (number, title) of `First` as files in `folder`: tagged
/// FLAC, or Opus files a reader can make nothing of.
fn album_files(folder: &Path, extension: &str, tracks: &[(u32, &str)]) -> Vec<PathBuf> {
    tracks
        .iter()
        .map(|&(track, title)| {
            let path = folder.join(format!("{track:02}.{extension}"));
            if extension == "flac" {
                tagged_flac(
                    &path,
                    Duration::from_secs(1),
                    &FlacTags {
                        title: Some(title),
                        track: Some(track),
                        album: Some("First"),
                        artist: Some("Made Up Band"),
                        album_artist: Some("Made Up Band"),
                        ..FlacTags::default()
                    },
                );
            } else {
                // Not audio a reader can make anything of.
                std::fs::create_dir_all(folder).unwrap();
                std::fs::write(&path, b"OggS not really").unwrap();
            }
            path
        })
        .collect()
}

/// MusicBrainz's side: the artist, and its album `a1` with release
/// `b1` of two tracks of a second each.
fn serve_first(fake: &FakeMusicBrainz) {
    fake.serve(
        &format!("/artist/{ARTIST}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": ARTIST, "name": "Made Up Band", "sort-name": "Band, Made Up",
               "type": "Group", "life-span": {"ended": false}}),
    );
    fake.serve(
        "/release-group/a1?inc=artist-credits",
        json!({"id": "a1", "title": "First", "primary-type": "Album",
               "first-release-date": "2001",
               "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]}),
    );
    fake.serve(
        "/release?inc=media+recordings+artist-credits+labels&limit=100&offset=0&release-group=a1",
        json!({"release-count": 1, "releases": [{"id": "b1", "title": "First",
        "status": "Official", "country": "GB", "cover-art-archive": {"front": true},
        "media": [{"position": 1, "format": "CD", "tracks": [
            {"id": "b1-t1", "number": "1", "title": "One", "position": 1,
             "length": 1000, "recording": {"id": "b1-r1"}},
            {"id": "b1-t2", "number": "2", "title": "Two", "position": 2,
             "length": 1000, "recording": {"id": "b1-r2"}}
        ]}]}]}),
    );
    fake.serve_bytes("/caa/release-group/a1/front-500?", &archive_jpeg());
}

/// The candidates identification gives `First`, release `b1` chosen.
fn first_candidates() -> Value {
    json!([{"foreignReleaseId": "b1", "foreignAlbumId": "a1", "title": "First",
            "artistName": "Made Up Band", "foreignArtistId": ARTIST, "year": 2001,
            "trackCount": 2, "matched": 2, "distance": 0.02, "existing": false}])
}

fn clients(fake: &FakeMusicBrainz) -> (MusicBrainzClient, CoverArtClient) {
    let musicbrainz = MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO)
        .expect("the client is set up");
    let root = fake.root_url();
    let covers = CoverArtClient::with_bases(format!("{root}/caa"), format!("{root}/fanart"), None)
        .expect("the cover client is set up");
    (musicbrainz, covers)
}

/// A music root folder at `path` with the first metadata profile as its
/// default, files renamed by Lidarr's standard formats; its id.
async fn music_root(pool: &PgPool, path: &Path) -> i32 {
    let quality = music::music_quality_profiles(pool).await.unwrap()[0].id;
    let metadata = music::music_metadata_profiles(pool).await.unwrap()[0].id;
    let settings = MusicRootFolderSettings {
        name: "Music".to_owned(),
        default_metadata_profile_id: metadata,
        default_quality_profile_id: quality,
        default_monitor_option: "all".to_owned(),
        default_new_item_monitor_option: "all".to_owned(),
        default_tags: Vec::new(),
    };
    let root = music::insert_music_root_folder(pool, path.to_str().unwrap(), &settings)
        .await
        .unwrap();
    music::save_music_naming_config(
        pool,
        &MusicNamingConfig {
            rename_tracks: true,
            ..MusicNamingConfig::default()
        },
    )
    .await
    .unwrap();
    root.id
}

/// A group as the review leaves it.
struct Group<'a> {
    folder: &'a Path,
    group_key: &'a str,
    files: &'a [PathBuf],
    album: Option<&'a str>,
    artist: Option<&'a str>,
    year: Option<i32>,
    status: &'a str,
    candidates: Value,
    chosen: &'a str,
}

async fn insert_group(pool: &PgPool, root_id: i32, root: &Path, group: Group<'_>) -> i64 {
    let files: Vec<String> = group
        .files
        .iter()
        .map(|file| file.to_string_lossy().into_owned())
        .collect();
    let name = group
        .folder
        .strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    sqlx::query_scalar(
        "INSERT INTO music_folder_albums (root_folder_id, folder, name, group_key, files,
             tag_album, tag_artist, tag_year, status, basis, candidates, chosen)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'tags', $10, $11)
         RETURNING id",
    )
    .bind(root_id)
    .bind(group.folder.to_string_lossy().into_owned())
    .bind(name)
    .bind(group.group_key)
    .bind(files)
    .bind(group.album)
    .bind(group.artist)
    .bind(group.year)
    .bind(group.status)
    .bind(group.candidates)
    .bind(group.chosen)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// A group's status, message and album.
async fn outcome(pool: &PgPool, id: i64) -> (String, Option<String>, Option<i32>) {
    sqlx::query_as("SELECT status, message, album_id FROM music_folder_albums WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn track_file_paths(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar("SELECT path FROM track_files ORDER BY path")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// A MusicBrainz album under a new artist: the artist with the
/// Everything profile, monitoring nothing new, in a folder by the naming
/// settings; the album and its chosen release monitored; the files moved,
/// renamed and tagged with the cover; the folder's images and log
/// carried, a `cover.jpg` left; the old folder, holding only a playlist
/// and a thumbnail cache, removed with the folder above it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_musicbrainz_album_comes_with_its_artist_files_and_cover(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let old = root.join("rips").join("First");
    let files = first_album(&old, "flac");
    std::fs::write(old.join("front.jpg"), FOLDER_JPEG).unwrap();
    std::fs::write(old.join("rip.log"), b"log").unwrap();
    std::fs::write(old.join("First.m3u"), b"01.flac\n02.flac\n").unwrap();
    std::fs::write(old.join("Thumbs.db"), b"x").unwrap();
    let fake = FakeMusicBrainz::start().await;
    serve_first(&fake);
    let (musicbrainz, covers) = clients(&fake);
    let root_id = music_root(&pool, root).await;
    let id = insert_group(
        &pool,
        root_id,
        root,
        Group {
            folder: &old,
            group_key: "",
            files: &files,
            album: Some("First"),
            artist: Some("Made Up Band"),
            year: Some(2001),
            status: "queued",
            candidates: first_candidates(),
            chosen: "b1",
        },
    )
    .await;

    let summary = add_job::add_queued_with(&pool, &folders, Some(&musicbrainz), Some(&covers))
        .await
        .unwrap();
    assert!(summary.contains("Added 1 albums"), "{summary}");

    let (status, message, album_id) = outcome(&pool, id).await;
    assert_eq!(status, "added", "{message:?}");
    let album_id = album_id.expect("the group names its album");
    let artist = music::artist_views(&pool, None)
        .await
        .unwrap()
        .pop()
        .unwrap();
    let artist_path = root.join("Made Up Band");
    assert_eq!(
        artist.path,
        artist_path.to_string_lossy(),
        "by the naming settings"
    );
    let everything: i32 =
        sqlx::query_scalar("SELECT id FROM music_metadata_profiles WHERE name = 'Everything'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        artist.metadata_profile_id, everything,
        "every album type shows"
    );
    assert_eq!(artist.monitor_new_items, "none", "Lidarr's AddAlbum");
    let (album_monitored,): (bool,) = sqlx::query_as("SELECT monitored FROM albums WHERE id = $1")
        .bind(album_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(album_monitored, "the album added is monitored");
    let (release_monitored,): (bool,) =
        sqlx::query_as("SELECT monitored FROM album_releases WHERE foreign_release_id = 'b1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(release_monitored, "the chosen release is the album's");

    let album_folder = artist_path.join("First (2001)");
    let expected: Vec<String> = ["01 - One", "02 - Two"]
        .iter()
        .map(|track| {
            album_folder
                .join(format!("Made Up Band - First - {track}.flac"))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(track_file_paths(&pool).await, expected, "moved and renamed");
    {
        use lofty::prelude::{Accessor, TaggedFileExt};
        let tagged = lofty::read_from_path(&expected[0]).unwrap();
        let tag = tagged.primary_tag().expect("the file is tagged");
        assert_eq!(tag.album().as_deref(), Some("First"), "tags written");
        assert!(!tag.pictures().is_empty(), "the cover embedded");
    }
    for carried in ["front.jpg", "rip.log"] {
        assert!(
            album_folder.join(carried).is_file(),
            "{carried} goes with the album"
        );
    }
    assert_eq!(
        std::fs::read(album_folder.join("cover.jpg")).unwrap(),
        archive_jpeg(),
        "the archive's cover beside the files"
    );
    assert!(
        !album_folder.join("First.m3u").exists(),
        "a playlist names the old files"
    );
    assert!(
        !root.join("rips").exists(),
        "the old folder and the folder it emptied are gone"
    );
    assert!(root.is_dir(), "the root folder stays");
}

/// Files the daily disk scan kept as track files of no track (D224) are
/// added like any others: their records become the album's, none left at
/// the old paths.
/// A busy MusicBrainz pauses adding instead of failing the album (D242):
/// past its client's retries the same album is tried again after a
/// pause, and past the last pause it stays queued for the next run.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_busy_musicbrainz_pauses_adding_instead_of_failing_it(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let old = root.join("rips").join("First");
    let files = first_album(&old, "flac");
    let fake = FakeMusicBrainz::start().await;
    serve_first(&fake);
    let (musicbrainz, covers) = clients(&fake);
    let root_id = music_root(&pool, root).await;
    let id = insert_group(
        &pool,
        root_id,
        root,
        Group {
            folder: &old,
            group_key: "",
            files: &files,
            album: Some("First"),
            artist: Some("Made Up Band"),
            year: Some(2001),
            status: "queued",
            candidates: first_candidates(),
            chosen: "b1",
        },
    )
    .await;
    let pause = [Duration::from_millis(10)];

    // Busy through one request's every retry, and past the one pause.
    fake.fail_next(&[StatusCode::SERVICE_UNAVAILABLE; 8]);
    let summary =
        add_job::add_queued_pausing(&pool, &folders, Some(&musicbrainz), Some(&covers), &pause)
            .await
            .unwrap();
    assert!(summary.contains("still queued"), "{summary}");
    let (status, message, album_id) = outcome(&pool, id).await;
    assert_eq!(
        (status.as_str(), album_id),
        ("queued", None),
        "not failed, not added: {message:?}"
    );
    assert!(old.join("01.flac").exists(), "no file moved");

    // Busy through one request's every retry only: added after the pause.
    fake.fail_next(&[StatusCode::SERVICE_UNAVAILABLE; 4]);
    let summary =
        add_job::add_queued_pausing(&pool, &folders, Some(&musicbrainz), Some(&covers), &pause)
            .await
            .unwrap();
    assert!(summary.contains("Added 1 albums"), "{summary}");
    let (status, message, album_id) = outcome(&pool, id).await;
    assert_eq!(status, "added", "{message:?}");
    assert!(album_id.is_some(), "the group names its album");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn files_a_disk_scan_left_unmapped_are_added(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let old = root.join("rips").join("First");
    let files = first_album(&old, "flac");
    for file in &files {
        sqlx::query(
            "INSERT INTO track_files (path, size, modified, quality_id)
             VALUES ($1, 0, now(), (SELECT quality FROM music_quality_definitions ORDER BY quality LIMIT 1))",
        )
        .bind(file.to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();
    }
    let fake = FakeMusicBrainz::start().await;
    serve_first(&fake);
    let (musicbrainz, covers) = clients(&fake);
    let root_id = music_root(&pool, root).await;
    let id = insert_group(
        &pool,
        root_id,
        root,
        Group {
            folder: &old,
            group_key: "",
            files: &files,
            album: Some("First"),
            artist: Some("Made Up Band"),
            year: Some(2001),
            status: "queued",
            candidates: first_candidates(),
            chosen: "b1",
        },
    )
    .await;

    add_job::add_queued_with(&pool, &folders, Some(&musicbrainz), Some(&covers))
        .await
        .unwrap();

    let (status, message, album_id) = outcome(&pool, id).await;
    assert_eq!(status, "added", "{message:?}");
    let album_id = album_id.expect("the group names its album");
    let album_folder = root.join("Made Up Band").join("First (2001)");
    let expected: Vec<String> = ["01 - One", "02 - Two"]
        .iter()
        .map(|track| {
            album_folder
                .join(format!("Made Up Band - First - {track}.flac"))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        track_file_paths(&pool).await,
        expected,
        "the files' records are the album's, none left behind"
    );
    let unmapped: i64 =
        sqlx::query_scalar("SELECT count(*) FROM track_files WHERE album_id IS DISTINCT FROM $1")
            .bind(album_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(unmapped, 0, "no file of no track is left");
}

/// An album already organized at its names, as a library reset (D217)
/// leaves the albums it forgets: added in place, nothing moved, each file
/// recorded at its own path, tagged with the album.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_album_already_at_its_names_is_added_in_place(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let album_folder = root.join("Made Up Band").join("First (2001)");
    let files: Vec<PathBuf> = [(1, "One"), (2, "Two")]
        .iter()
        .map(|&(track, title)| {
            let path =
                album_folder.join(format!("Made Up Band - First - {track:02} - {title}.flac"));
            tagged_flac(
                &path,
                Duration::from_secs(1),
                &FlacTags {
                    title: Some(title),
                    track: Some(track),
                    album: Some("First"),
                    artist: Some("Made Up Band"),
                    album_artist: Some("Made Up Band"),
                    ..FlacTags::default()
                },
            );
            path
        })
        .collect();
    let fake = FakeMusicBrainz::start().await;
    serve_first(&fake);
    let (musicbrainz, covers) = clients(&fake);
    let root_id = music_root(&pool, root).await;
    let id = insert_group(
        &pool,
        root_id,
        root,
        Group {
            folder: &album_folder,
            group_key: "",
            files: &files,
            album: Some("First"),
            artist: Some("Made Up Band"),
            year: Some(2001),
            status: "queued",
            candidates: first_candidates(),
            chosen: "b1",
        },
    )
    .await;

    add_job::add_queued_with(&pool, &folders, Some(&musicbrainz), Some(&covers))
        .await
        .unwrap();

    let (status, message, album_id) = outcome(&pool, id).await;
    assert_eq!(status, "added", "{message:?}");
    let album_id = album_id.expect("the group names its album");
    let expected: Vec<String> = files
        .iter()
        .map(|file| file.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        track_file_paths(&pool).await,
        expected,
        "each file recorded where it is"
    );
    assert!(
        files.iter().all(|file| file.is_file()),
        "the files stay at their names"
    );
    let of_album: i64 = sqlx::query_scalar("SELECT count(*) FROM track_files WHERE album_id = $1")
        .bind(album_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(of_album, 2, "both files are the album's");
    {
        use lofty::prelude::TaggedFileExt;
        let tagged = lofty::read_from_path(&files[0]).unwrap();
        let tag = tagged.primary_tag().expect("the file is tagged");
        assert!(!tag.pictures().is_empty(), "tagged with the album's cover");
    }
}

/// A local album from tags and names: its artist a new local one in a
/// folder by the naming settings, its titles and numbers from the file
/// names where the tags have none, its length from the files.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_local_album_is_made_from_its_tags_and_names(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let old = root.join("Odd Band - Demos");
    let tags = FlacTags {
        album: Some("Demos"),
        album_artist: Some("Odd Band"),
        ..FlacTags::default()
    };
    let files = vec![
        old.join("01 - Odd Band - Intro.flac"),
        old.join("02. Outro.flac"),
    ];
    for file in &files {
        tagged_flac(file, Duration::from_secs(1), &tags);
    }
    std::fs::write(old.join("folder.jpg"), FOLDER_JPEG).unwrap();
    let root_id = music_root(&pool, root).await;
    let id = insert_group(
        &pool,
        root_id,
        root,
        Group {
            folder: &old,
            group_key: "",
            files: &files,
            album: Some("Demos"),
            artist: Some("Odd Band"),
            year: Some(1999),
            status: "queued",
            candidates: json!([]),
            chosen: "local",
        },
    )
    .await;

    add_job::add_queued_with(&pool, &folders, None, None)
        .await
        .unwrap();

    let (status, message, album_id) = outcome(&pool, id).await;
    assert_eq!(status, "added", "{message:?}");
    let album_id = album_id.unwrap();
    let (album_local, artist_local, album_foreign, artist_foreign): (bool, bool, String, String) =
        sqlx::query_as(
            "SELECT al.local, m.local, al.foreign_album_id, m.foreign_artist_id
             FROM albums al JOIN artist_metadata m ON m.id = al.artist_metadata_id
             WHERE al.id = $1",
        )
        .bind(album_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        album_local && artist_local,
        "a local album of a local artist"
    );
    assert!(
        album_foreign.starts_with("local-") && artist_foreign.starts_with("local-"),
        "{album_foreign} {artist_foreign}"
    );
    let tracks: Vec<(String, String, i32, i32, i64)> = sqlx::query_as(
        "SELECT t.title, t.track_number, t.absolute_track_number, t.medium_number, t.duration
         FROM tracks t JOIN album_releases r ON r.id = t.album_release_id
         WHERE r.album_id = $1 ORDER BY t.absolute_track_number",
    )
    .bind(album_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        tracks,
        [
            ("Intro".to_owned(), "1".to_owned(), 1, 1, 1000),
            ("Outro".to_owned(), "2".to_owned(), 2, 1, 1000),
        ],
        "titles and numbers from the names, lengths from the files"
    );
    let album_folder = root.join("Odd Band").join("Demos (1999)");
    assert_eq!(
        track_file_paths(&pool).await,
        [
            album_folder
                .join("Odd Band - Demos - 01 - Intro.flac")
                .to_string_lossy()
                .into_owned(),
            album_folder
                .join("Odd Band - Demos - 02 - Outro.flac")
                .to_string_lossy()
                .into_owned(),
        ]
    );
    assert!(
        album_folder.join("folder.jpg").is_file() && !album_folder.join("cover.jpg").exists(),
        "its own cover goes with it; a folder cover is enough"
    );
    assert!(!old.exists(), "the old folder is gone");
}

/// A folder holding the album as FLAC and as Opus: the FLAC copy is
/// imported, the Opus files stay where they are, listed for Activity >
/// Cleanup, and so does the folder that holds them.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_better_copy_is_imported_and_the_other_listed(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let old = root.join("First");
    let lossless = first_album(&old.join("FLAC"), "flac");
    let lossy = first_album(&old.join("Opus"), "opus");
    let fake = FakeMusicBrainz::start().await;
    serve_first(&fake);
    let (musicbrainz, covers) = clients(&fake);
    let root_id = music_root(&pool, root).await;
    // The Opus copy first: the better copy wins wherever it is listed.
    let opus = insert_group(
        &pool,
        root_id,
        root,
        Group {
            folder: &old,
            group_key: "opus",
            files: &lossy,
            album: Some("First"),
            artist: Some("Made Up Band"),
            year: Some(2001),
            status: "queued",
            candidates: first_candidates(),
            chosen: "b1",
        },
    )
    .await;
    let flac_group = insert_group(
        &pool,
        root_id,
        root,
        Group {
            folder: &old,
            group_key: "flac",
            files: &lossless,
            album: Some("First"),
            artist: Some("Made Up Band"),
            year: Some(2001),
            status: "queued",
            candidates: first_candidates(),
            chosen: "b1",
        },
    )
    .await;

    add_job::add_queued_with(&pool, &folders, Some(&musicbrainz), Some(&covers))
        .await
        .unwrap();

    let (flac_status, flac_message, album_id) = outcome(&pool, flac_group).await;
    assert_eq!(flac_status, "added", "{flac_message:?}");
    let (opus_status, opus_message, opus_album) = outcome(&pool, opus).await;
    assert_eq!(opus_status, "added", "{opus_message:?}");
    assert_eq!(opus_album, album_id, "the copy names the album it copies");
    let paths = track_file_paths(&pool).await;
    assert!(
        paths.len() == 2 && paths.iter().all(|path| path.ends_with(".flac")),
        "{paths:?}"
    );
    for file in &lossy {
        assert!(file.is_file(), "{} stays", file.display());
    }
    let leftovers = music::music_leftovers(&pool).await.unwrap();
    let listed: Vec<(String, String, Option<i32>)> = leftovers
        .into_iter()
        .map(|leftover| (leftover.path, leftover.reason, leftover.album_id))
        .collect();
    let expected: Vec<(String, String, Option<i32>)> = lossy
        .iter()
        .map(|file| {
            (
                file.to_string_lossy().into_owned(),
                "A better copy is in the library".to_owned(),
                album_id,
            )
        })
        .collect();
    assert_eq!(listed, expected);
    assert!(old.is_dir(), "the folder holding the copy stays");
    assert!(!old.join("FLAC").exists(), "the emptied copy's folder goes");
}

/// Two copies of `First` in the folder `First` added: a FLAC one lacking
/// track 2 (the better copy all the same) and an Opus one with both
/// tracks. The Opus files and the Opus group's id.
async fn add_uneven_copies(
    pool: &PgPool,
    folders: &Folders,
    root: &Path,
    fake: &FakeMusicBrainz,
) -> (Vec<PathBuf>, i64) {
    let old = root.join("First");
    let lossless = album_files(&old.join("FLAC"), "flac", &[(1, "One")]);
    let lossy = first_album(&old.join("Opus"), "opus");
    serve_first(fake);
    let (musicbrainz, covers) = clients(fake);
    let root_id = music_root(pool, root).await;
    let mut ids = Vec::new();
    for (group_key, files) in [("opus", &lossy), ("flac", &lossless)] {
        ids.push(
            insert_group(
                pool,
                root_id,
                root,
                Group {
                    folder: &old,
                    group_key,
                    files,
                    album: Some("First"),
                    artist: Some("Made Up Band"),
                    year: Some(2001),
                    status: "queued",
                    candidates: first_candidates(),
                    chosen: "b1",
                },
            )
            .await,
        );
    }
    add_job::add_queued_with(pool, folders, Some(&musicbrainz), Some(&covers))
        .await
        .unwrap();
    (lossy, ids[0])
}

/// The Library Import leftovers on Activity > Cleanup's list.
async fn listed_leftovers(pool: &PgPool) -> Vec<cleanup::CleanupItem> {
    cleanup::cleanup_list(pool)
        .await
        .unwrap()
        .items
        .into_iter()
        .filter(|item| item.leftover_id.is_some())
        .collect()
}

/// The better copy lacking a track the other copy has: that copy's file
/// of it is the only one there is, so it isn't listed; its file of the
/// track the library has is.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_track_the_better_copy_lacks_is_not_listed(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let fake = FakeMusicBrainz::start().await;
    let (lossy, opus) = add_uneven_copies(&pool, &folders, root, &fake).await;

    let paths = track_file_paths(&pool).await;
    assert!(
        paths.len() == 1 && paths[0].ends_with("01 - One.flac"),
        "the FLAC copy is imported: {paths:?}"
    );
    let listed: Vec<(String, String)> = music::music_leftovers(&pool)
        .await
        .unwrap()
        .into_iter()
        .map(|leftover| (leftover.path, leftover.reason))
        .collect();
    assert_eq!(
        listed,
        [(
            lossy[0].to_string_lossy().into_owned(),
            "A better copy is in the library".to_owned()
        )],
        "only the copy of the track the library has"
    );
    assert!(
        lossy.iter().all(|file| file.is_file()),
        "both Opus files stay"
    );
    let (status, message, _) = outcome(&pool, opus).await;
    assert_eq!(status, "added", "{message:?}");
    assert!(
        message
            .as_deref()
            .is_some_and(|text| text.contains("1 of them on Activity > Cleanup")),
        "the copy's message says what was listed: {message:?}"
    );
    assert_eq!(
        listed_leftovers(&pool).await.len(),
        1,
        "Cleanup lists the one"
    );
}

/// A second folder of an album the library has: its files are kept
/// back, as an import never replaces a track's file, and Activity >
/// Cleanup says the library already has their tracks, not that a better
/// copy is there.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_kept_back_file_is_not_called_a_better_copy(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let fake = FakeMusicBrainz::start().await;
    serve_first(&fake);
    let (musicbrainz, covers) = clients(&fake);
    let root_id = music_root(&pool, root).await;
    let mut second = 0;
    for name in ["First", "First Again"] {
        let folder = root.join(name);
        let files = first_album(&folder, "flac");
        second = insert_group(
            &pool,
            root_id,
            root,
            Group {
                folder: &folder,
                group_key: "",
                files: &files,
                album: Some("First"),
                artist: Some("Made Up Band"),
                year: Some(2001),
                status: "queued",
                candidates: first_candidates(),
                chosen: "b1",
            },
        )
        .await;
        add_job::add_queued_with(&pool, &folders, Some(&musicbrainz), Some(&covers))
            .await
            .unwrap();
    }

    let (status, message, _) = outcome(&pool, second).await;
    assert_eq!(status, "added", "{message:?}");
    assert_eq!(track_file_paths(&pool).await.len(), 2, "the first folder's");
    let reasons: Vec<String> = music::music_leftovers(&pool)
        .await
        .unwrap()
        .into_iter()
        .map(|leftover| leftover.reason)
        .collect();
    assert_eq!(
        reasons, ["The library already has this track"; 2],
        "the second folder's files are kept back"
    );
    let items = listed_leftovers(&pool).await;
    assert!(
        items.len() == 2
            && items.iter().all(|item| {
                item.reason == cleanup::CleanupReason::AlreadyInLibrary
                    && item.reason.label() == "The library already has this track"
            }),
        "not a better copy: {items:?}"
    );
}

/// A listed copy that became a library file (a rescan recorded it in
/// place) is no longer listed, and a removal naming it leaves it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_leftover_that_became_a_library_file_stays(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let fake = FakeMusicBrainz::start().await;
    let (lossy, _) = add_uneven_copies(&pool, &folders, root, &fake).await;
    let id = music::music_leftovers(&pool).await.unwrap()[0].id;
    sqlx::query("UPDATE track_files SET path = $1")
        .bind(lossy[0].to_string_lossy().into_owned())
        .execute(&pool)
        .await
        .unwrap();

    assert!(
        listed_leftovers(&pool).await.is_empty(),
        "a library file isn't a leftover"
    );
    let report = cleanup::remove_items(&pool, &[format!("m:{id}")])
        .await
        .unwrap();
    assert!(
        report.removed.is_empty() && report.skipped == 1,
        "nothing removed: {report:?}"
    );
    assert!(lossy[0].is_file(), "the library's file stays");
    assert!(
        music::music_leftovers(&pool).await.unwrap().is_empty(),
        "its row is dropped"
    );
}

/// Showing the cleanup list drops no leftover's row: a copy behind a
/// broken link (a disk offline) keeps its row through the list and a
/// removal; once nothing is at its path, a removal drops the row, the
/// list still doesn't.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_cleanup_list_drops_no_leftover_and_a_removal_only_a_gone_one(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let fake = FakeMusicBrainz::start().await;
    let (lossy, _) = add_uneven_copies(&pool, &folders, root, &fake).await;
    let rows = || async { music::music_leftovers(&pool).await.unwrap().len() };
    assert_eq!(rows().await, 1, "the copy of track 1");
    std::fs::remove_file(&lossy[0]).unwrap();
    std::os::unix::fs::symlink(root.join("Offline").join("01.opus"), &lossy[0]).unwrap();

    assert!(
        listed_leftovers(&pool).await.is_empty(),
        "a copy out of reach isn't listed"
    );
    assert_eq!(rows().await, 1, "showing the list keeps its row");
    let report = cleanup::remove_items(&pool, &[]).await.unwrap();
    assert!(report.removed.is_empty(), "{report:?}");
    assert_eq!(
        rows().await,
        1,
        "a removal keeps the row of one out of reach"
    );

    std::fs::remove_file(&lossy[0]).unwrap();
    assert!(listed_leftovers(&pool).await.is_empty(), "gone");
    assert_eq!(rows().await, 1, "showing the list drops nothing");
    cleanup::remove_items(&pool, &[]).await.unwrap();
    assert_eq!(rows().await, 0, "a removal drops the gone copy's row");
}

/// Removing a listed copy with a recycle bin set moves it there, under
/// its folder in the root folder; the copy's unlisted file stays, and
/// the folder holding it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_removed_leftover_goes_to_the_recycle_bin(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let fake = FakeMusicBrainz::start().await;
    let (lossy, _) = add_uneven_copies(&pool, &folders, root, &fake).await;
    let bin = tempfile::tempdir().unwrap();
    denkeeper_db::client_settings::save_media_management_settings(
        &pool,
        &json!({"recycleBin": bin.path().to_string_lossy()}),
    )
    .await
    .unwrap();
    let keys: Vec<String> = listed_leftovers(&pool)
        .await
        .iter()
        .map(cleanup::CleanupItem::key)
        .collect();
    assert_eq!(keys.len(), 1, "the copy of track 1: {keys:?}");

    let report = cleanup::remove_items(&pool, &keys).await.unwrap();
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert!(!lossy[0].exists(), "gone from its folder");
    assert!(
        bin.path()
            .join("First")
            .join("Opus")
            .join("01.opus")
            .is_file(),
        "in the recycle bin, under its folder"
    );
    assert!(lossy[1].is_file(), "the unlisted file stays");
    assert!(
        music::music_leftovers(&pool).await.unwrap().is_empty(),
        "its row goes"
    );
}

/// One group failing doesn't stop the next: it alone ends failed, with
/// why.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failure_marks_only_its_group(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let root_id = music_root(&pool, root).await;
    let broken_folder = root.join("Broken");
    let broken_files = first_album(&broken_folder, "flac");
    let broken = insert_group(
        &pool,
        root_id,
        root,
        Group {
            folder: &broken_folder,
            group_key: "",
            files: &broken_files,
            album: Some("First"),
            artist: Some("Made Up Band"),
            year: None,
            status: "queued",
            // The chosen release isn't among them.
            candidates: json!([]),
            chosen: "b9",
        },
    )
    .await;
    let fine_folder = root.join("Fine");
    let fine_files = vec![fine_folder.join("01 - Song.flac")];
    tagged_flac(
        &fine_files[0],
        Duration::from_secs(1),
        &FlacTags {
            album_artist: Some("Odd Band"),
            ..FlacTags::default()
        },
    );
    let fine = insert_group(
        &pool,
        root_id,
        root,
        Group {
            folder: &fine_folder,
            group_key: "",
            files: &fine_files,
            album: Some("Fine"),
            artist: Some("Odd Band"),
            year: None,
            status: "queued",
            candidates: json!([]),
            chosen: "local",
        },
    )
    .await;

    let summary = add_job::add_queued_with(&pool, &folders, None, None)
        .await
        .unwrap();
    assert!(summary.contains("1 failed"), "{summary}");

    let (status, message, album) = outcome(&pool, broken).await;
    assert_eq!(status, "failed");
    assert!(
        message
            .as_deref()
            .is_some_and(|text| text.contains("candidates")),
        "{message:?}"
    );
    assert_eq!(album, None, "nothing was added for it");
    assert!(
        broken_files.iter().all(|file| file.is_file()),
        "its files stay"
    );
    let (status, message, _) = outcome(&pool, fine).await;
    assert_eq!(status, "added", "{message:?}");
}

/// A stop while adding: at start the group is queued again with the
/// command, and the next run adds it; then there is nothing to resume.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_interrupted_add_is_picked_up_again(pool: PgPool) {
    let folders = TestFolders::new();
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let root_id = music_root(&pool, root).await;
    let folder = root.join("Interrupted");
    let files = vec![folder.join("01 - Song.flac")];
    tagged_flac(
        &files[0],
        Duration::from_secs(1),
        &FlacTags {
            album_artist: Some("Odd Band"),
            ..FlacTags::default()
        },
    );
    let id = insert_group(
        &pool,
        root_id,
        root,
        Group {
            folder: &folder,
            group_key: "",
            files: &files,
            album: Some("Interrupted"),
            artist: Some("Odd Band"),
            year: None,
            status: "adding",
            candidates: json!([]),
            chosen: "local",
        },
    )
    .await;

    assert!(
        add_job::resume(&pool).await.unwrap(),
        "the add is queued again"
    );
    let queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM commands WHERE name = 'AddMusicFolders'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(queued, 1, "one command");
    let (status, _, _) = outcome(&pool, id).await;
    assert_eq!(status, "queued", "the group waits again");

    add_job::add_queued_with(&pool, &folders, None, None)
        .await
        .unwrap();
    let (status, message, _) = outcome(&pool, id).await;
    assert_eq!(status, "added", "{message:?}");
    assert!(
        !add_job::resume(&pool).await.unwrap(),
        "nothing is left to add"
    );
}

//! Music > Library Import's add (D198, steps 23b to 23e) against
//! PostgreSQL (`db-tests`): confirmed album folders added from a fake
//! MusicBrainz, or as local albums, their files moved, renamed and
//! tagged, their other files carried, a copy left for Activity > Cleanup,
//! and a stop picked up again.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test music_library_add
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// the shared fake MusicBrainz.
#![allow(clippy::unwrap_used)]

#[path = "../../denkeeper-metadata/tests/support/music_brainz.rs"]
mod music_brainz;

use std::path::{Path, PathBuf};
use std::time::Duration;

use denkeeper_db::music::{self, MusicRootFolderSettings};
use denkeeper_metadata::cover_art::CoverArtClient;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_organizer::track_file_name_builder::MusicNamingConfig;
use denkeeper_server::music_library_import::add_job;
use music_brainz::FakeMusicBrainz;
use serde_json::{Value, json};
use sqlx::PgPool;

/// A made-up artist; nothing here is real MusicBrainz data.
const ARTIST: &str = "11111111-2222-3333-4444-555555555555";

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

/// What a test FLAC file's tags say.
#[derive(Default)]
struct Tags<'a> {
    title: Option<&'a str>,
    track: Option<u32>,
    album: Option<&'a str>,
    artist: Option<&'a str>,
    album_artist: Option<&'a str>,
}

/// A minimal FLAC file (the marker and a STREAMINFO block of one second
/// at 44.1 kHz) with Vorbis comments.
fn flac(path: &Path, tags: &Tags<'_>) {
    use lofty::config::WriteOptions;
    use lofty::prelude::{Accessor, ItemKey, TagExt};
    use lofty::tag::{Tag, TagType};
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut bytes = b"fLaC".to_vec();
    bytes.extend([0x80, 0, 0, 34]);
    bytes.extend(4096u16.to_be_bytes());
    bytes.extend(4096u16.to_be_bytes());
    bytes.extend([0; 6]);
    let packed: u64 = (44_100 << 44) | (1 << 41) | (15 << 36) | 44_100;
    bytes.extend(packed.to_be_bytes());
    bytes.extend([0; 16]);
    std::fs::write(path, bytes).expect("the test file is written");
    let mut tag = Tag::new(TagType::VorbisComments);
    if let Some(title) = tags.title {
        tag.set_title(title.to_owned());
    }
    if let Some(track) = tags.track {
        tag.set_track(track);
    }
    if let Some(album) = tags.album {
        tag.set_album(album.to_owned());
    }
    if let Some(artist) = tags.artist {
        tag.set_artist(artist.to_owned());
    }
    if let Some(album_artist) = tags.album_artist {
        tag.insert_text(ItemKey::AlbumArtist, album_artist.to_owned());
    }
    tag.save_to_path(path, WriteOptions::default())
        .expect("the test file is tagged");
}

/// The album `First` by Made Up Band as tagged files in `folder`.
fn first_album(folder: &Path, extension: &str) -> Vec<PathBuf> {
    [(1, "One"), (2, "Two")]
        .into_iter()
        .map(|(track, title)| {
            let path = folder.join(format!("{track:02}.{extension}"));
            if extension == "flac" {
                flac(
                    &path,
                    &Tags {
                        title: Some(title),
                        track: Some(track),
                        album: Some("First"),
                        artist: Some("Made Up Band"),
                        album_artist: Some("Made Up Band"),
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

/// Covers kept in a folder of this binary's own; album ids start at
/// `first_album_id` so tests sharing it don't share covers.
async fn isolate_covers(pool: &PgPool, first_album_id: i32) {
    denkeeper_server::media_cover::use_root(tempfile::tempdir().unwrap().keep());
    sqlx::query("SELECT setval(pg_get_serial_sequence('albums', 'id'), $1, false)")
        .bind(i64::from(first_album_id))
        .execute(pool)
        .await
        .unwrap();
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
    isolate_covers(&pool, 1000).await;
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

    let summary = add_job::add_queued_with(&pool, Some(&musicbrainz), Some(&covers))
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

/// A local album from tags and names: its artist a new local one in a
/// folder by the naming settings, its titles and numbers from the file
/// names where the tags have none, its length from the files.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_local_album_is_made_from_its_tags_and_names(pool: PgPool) {
    isolate_covers(&pool, 2000).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let old = root.join("Odd Band - Demos");
    let tags = Tags {
        album: Some("Demos"),
        album_artist: Some("Odd Band"),
        ..Tags::default()
    };
    let files = vec![
        old.join("01 - Odd Band - Intro.flac"),
        old.join("02. Outro.flac"),
    ];
    for file in &files {
        flac(file, &tags);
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

    add_job::add_queued_with(&pool, None, None).await.unwrap();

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
    isolate_covers(&pool, 3000).await;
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

    add_job::add_queued_with(&pool, Some(&musicbrainz), Some(&covers))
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

/// One group failing doesn't stop the next: it alone ends failed, with
/// why.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failure_marks_only_its_group(pool: PgPool) {
    isolate_covers(&pool, 4000).await;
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
    flac(
        &fine_files[0],
        &Tags {
            album_artist: Some("Odd Band"),
            ..Tags::default()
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

    let summary = add_job::add_queued_with(&pool, None, None).await.unwrap();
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
    isolate_covers(&pool, 5000).await;
    let disk = tempfile::tempdir().unwrap();
    let root = disk.path();
    let root_id = music_root(&pool, root).await;
    let folder = root.join("Interrupted");
    let files = vec![folder.join("01 - Song.flac")];
    flac(
        &files[0],
        &Tags {
            album_artist: Some("Odd Band"),
            ..Tags::default()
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

    add_job::add_queued_with(&pool, None, None).await.unwrap();
    let (status, message, _) = outcome(&pool, id).await;
    assert_eq!(status, "added", "{message:?}");
    assert!(
        !add_job::resume(&pool).await.unwrap(),
        "nothing is left to add"
    );
}

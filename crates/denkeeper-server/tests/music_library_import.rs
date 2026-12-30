//! Music > Library Import's identification (D198, step 23) against
//! PostgreSQL (`db-tests`): a music root folder's album folders walked,
//! each group of files identified on a fake MusicBrainz as a release
//! (by the tags' id, by a search ranked by Lidarr's distance, by the
//! user's search) or left a local album; looking again keeps the user's
//! choices; queued groups claimed with their copies.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test music_library_import
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// helper functions.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_db::music::{self, FoundFolderAlbum, MusicFolderAlbum, MusicRootFolderSettings};
use denkeeper_fakes::music_brainz::FakeMusicBrainz;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_server::music_library_import::album_identity::candidates_of;
use denkeeper_server::music_library_import::identify_job;
use denkeeper_test_support::fixtures::{ARTIST, FlacTags, tagged_flac};
use serde_json::{Value, json};
use sqlx::PgPool;

const TAGGED_RELEASE: &str = "21111111-2222-3333-4444-555555555555";
const TAGGED_GROUP: &str = "31111111-2222-3333-4444-555555555555";
const SECOND_RELEASE: &str = "22222222-2222-3333-4444-555555555555";
const SECOND_GROUP: &str = "32222222-2222-3333-4444-555555555555";
const FAR_RELEASE: &str = "23333333-2222-3333-4444-555555555555";
const FAR_GROUP: &str = "33333333-2222-3333-4444-555555555555";

/// An album's tracks, tagged, in `folder` under the root.
fn album(root: &Path, folder: &str, album: &str, titles: &[&str], release_id: Option<&str>) {
    for (at, title) in titles.iter().enumerate() {
        let track = u32::try_from(at + 1).unwrap();
        tagged_flac(
            &root.join(folder).join(format!("{track:02} - {title}.flac")),
            Duration::from_secs(200),
            &FlacTags {
                album: Some(album),
                artist: Some("Made Up Band"),
                album_artist: Some("Made Up Band"),
                title: Some(title),
                track: Some(track),
                disc: Some(1),
                release_id,
                ..FlacTags::default()
            },
        );
    }
}

fn group_json(id: &str, title: &str) -> Value {
    json!({
        "id": id, "title": title, "primary-type": "Album", "first-release-date": "2001",
        "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]
    })
}

/// A release of 200-second tracks named `titles`.
fn release_json(id: &str, title: &str, titles: &[&str]) -> Value {
    let tracks: Vec<Value> = titles
        .iter()
        .enumerate()
        .map(|(at, track)| {
            json!({
                "id": format!("{id}-t{}", at + 1), "number": (at + 1).to_string(),
                "title": track, "position": at + 1, "length": 200_000,
                "recording": {"id": format!("{id}-rec{}", at + 1)},
                "artist-credit": [{"artist": {"id": ARTIST, "name": "Made Up Band"}}]
            })
        })
        .collect();
    json!({
        "id": id, "title": title, "status": "Official", "date": "2001", "country": "GB",
        "media": [{"position": 1, "format": "CD", "tracks": tracks}]
    })
}

fn client(fake: &FakeMusicBrainz) -> MusicBrainzClient {
    MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO)
        .expect("the client is set up")
}

/// A music root folder at `path`; its id.
async fn music_root(pool: &PgPool, path: &str) -> i32 {
    let settings = MusicRootFolderSettings {
        name: "Music".to_owned(),
        default_metadata_profile_id: music::music_metadata_profiles(pool)
            .await
            .expect("metadata profiles")[0]
            .id,
        default_quality_profile_id: music::music_quality_profiles(pool)
            .await
            .expect("quality profiles")[0]
            .id,
        default_monitor_option: "all".to_owned(),
        default_new_item_monitor_option: "all".to_owned(),
        default_tags: Vec::new(),
    };
    music::insert_music_root_folder(pool, path, &settings)
        .await
        .expect("the root folder is added")
        .id
}

async fn rows(pool: &PgPool, root_id: i32) -> Vec<MusicFolderAlbum> {
    music::folder_albums(pool, root_id, &[], 0, 100)
        .await
        .expect("the albums")
}

/// A track file at `path`: one of an album the library has, or (not
/// `mapped`) one a disk scan kept as of no track.
async fn track_file(pool: &PgPool, path: &Path, mapped: bool) {
    let album_id: Option<i32> = if mapped {
        let quality = music::music_quality_profiles(pool).await.unwrap()[0].id;
        let metadata = music::music_metadata_profiles(pool).await.unwrap()[0].id;
        let album: i32 = sqlx::query_scalar(
            "WITH m AS (INSERT INTO artist_metadata (foreign_artist_id, name, sort_name)
                        VALUES ('owned-artist', 'Owner', 'Owner') RETURNING id),
                  a AS (INSERT INTO artists (artist_metadata_id, clean_name, sort_name, path,
                                             quality_profile_id, metadata_profile_id)
                        SELECT m.id, 'owner', 'Owner', '/elsewhere/Owner', $1, $2 FROM m)
             INSERT INTO albums (artist_metadata_id, foreign_album_id, title, clean_title, album_type)
             SELECT m.id, 'owned-album', 'Owned', 'owned', 'Album' FROM m
             RETURNING id",
        )
        .bind(quality)
        .bind(metadata)
        .fetch_one(pool)
        .await
        .expect("the library's album");
        Some(album)
    } else {
        None
    };
    sqlx::query(
        "INSERT INTO track_files (album_id, path, size, modified, quality_id)
         VALUES ($1, $2, 0, now(), (SELECT quality FROM music_quality_definitions ORDER BY quality LIMIT 1))",
    )
    .bind(album_id)
    .bind(path.to_str().unwrap())
    .execute(pool)
    .await
    .expect("the track file");
}

fn by_name<'a>(rows: &'a [MusicFolderAlbum], name: &str) -> &'a MusicFolderAlbum {
    rows.iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("{name} is listed: {rows:?}"))
}

/// The tags' release id is looked up; tags without one are searched for
/// and the releases ranked by distance; a group MusicBrainz knows nothing
/// like becomes a local album; files the library has are left out.
/// Looking again keeps the user's choices and asks MusicBrainz nothing
/// more; the user's search re-identifies its album; a MusicBrainz
/// failure marks the album and stops, and the next look goes on.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn album_folders_are_identified_as_releases(pool: PgPool) {
    let disk = tempfile::tempdir().expect("a temporary folder");
    let base = disk.path();
    let root = base.to_str().expect("a UTF-8 path").to_owned();
    album(
        base,
        "Made Up Band/First (2001)",
        "First",
        &["One", "Two"],
        Some(TAGGED_RELEASE),
    );
    album(base, "Second Album", "Second", &["Uno", "Dos"], None);
    album(base, "Mystery", "Unknown Thing", &["Something"], None);
    album(base, "Owned Album", "Owned", &["Mine"], None);
    let owned: PathBuf = base.join("Owned Album/01 - Mine.flac");
    track_file(&pool, &owned, true).await;

    let fake = FakeMusicBrainz::start().await;
    let mut tagged = release_json(TAGGED_RELEASE, "First", &["One", "Two"]);
    tagged["release-group"] = group_json(TAGGED_GROUP, "First");
    fake.serve_release(tagged);
    fake.serve_release_group_search(
        "releasegroup:(second) AND artist:(made up band)",
        vec![
            group_json(FAR_GROUP, "Second Coming"),
            group_json(SECOND_GROUP, "Second"),
        ],
    );
    fake.serve_release_group(
        group_json(FAR_GROUP, "Second Coming"),
        vec![release_json(
            FAR_RELEASE,
            "Second Coming",
            &["A", "B", "C", "D", "E"],
        )],
    );
    fake.serve_release_group(
        group_json(SECOND_GROUP, "Second"),
        vec![release_json(SECOND_RELEASE, "Second", &["Uno", "Dos"])],
    );
    fake.serve_release_group_search(
        "releasegroup:(unknown thing) AND artist:(made up band)",
        Vec::new(),
    );
    fake.serve_release_group_search("unknown thing", Vec::new());
    let client = client(&fake);
    let root_id = music_root(&pool, &root).await;

    let summary = identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("the albums are identified");
    assert!(summary.starts_with("Identified 3 albums"), "{summary}");
    let listed = rows(&pool, root_id).await;
    let names: Vec<&str> = listed.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(
        names,
        ["Made Up Band/First (2001)", "Mystery", "Second Album"],
        "the library's files left out; by name, case ignored"
    );

    let by_id = by_name(&listed, "Made Up Band/First (2001)");
    assert_eq!(
        (
            by_id.status.as_str(),
            by_id.basis.as_deref(),
            by_id.chosen.as_deref(),
            by_id.term.as_deref()
        ),
        (
            "proposed",
            Some("tag-id"),
            Some(TAGGED_RELEASE),
            Some(TAGGED_RELEASE)
        ),
        "{by_id:?}"
    );
    assert_eq!(
        (
            by_id.folder.clone(),
            by_id.files.len(),
            by_id.group_key.as_str(),
            by_id.tag_album.as_deref(),
            by_id.tag_artist.as_deref()
        ),
        (
            format!("{root}/Made Up Band/First (2001)"),
            2,
            "",
            Some("First"),
            Some("Made Up Band")
        ),
        "the folder, its files and what its tags say"
    );
    let candidates = candidates_of(&by_id.candidates);
    assert_eq!(
        (
            candidates[0].foreign_album_id.as_str(),
            candidates[0].matched,
            candidates[0].track_count
        ),
        (TAGGED_GROUP, 2, 2),
        "{candidates:?}"
    );

    let searched = by_name(&listed, "Second Album");
    assert_eq!(
        (
            searched.status.as_str(),
            searched.basis.as_deref(),
            searched.chosen.as_deref(),
            searched.term.as_deref()
        ),
        (
            "proposed",
            Some("tags"),
            Some(SECOND_RELEASE),
            Some("Second by Made Up Band")
        ),
        "{searched:?}"
    );
    let ranked: Vec<String> = candidates_of(&searched.candidates)
        .into_iter()
        .map(|candidate| candidate.foreign_release_id)
        .collect();
    assert_eq!(
        ranked,
        [SECOND_RELEASE, FAR_RELEASE],
        "the closest first, though MusicBrainz listed it second"
    );

    let local = by_name(&listed, "Mystery");
    assert_eq!(
        (
            local.status.as_str(),
            local.chosen.as_deref(),
            local.candidates.as_array().map(Vec::len)
        ),
        ("local", Some("local"), Some(0)),
        "{local:?}"
    );
    assert!(
        local
            .message
            .as_deref()
            .is_some_and(|message| message.contains("local album")),
        "{local:?}"
    );

    // The user's choices stay, a folder gone from disk goes, and nothing
    // more is asked of MusicBrainz.
    assert!(
        music::confirm_folder_album(&pool, searched.id, FAR_RELEASE)
            .await
            .expect("confirmed"),
        "an identified album takes the user's choice"
    );
    assert!(
        music::skip_folder_album(&pool, local.id)
            .await
            .expect("skipped"),
        "left out"
    );
    std::fs::remove_dir_all(base.join("Made Up Band")).expect("the folder is removed");
    let asked = fake.seen().len();
    identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("identified again");
    assert_eq!(fake.seen().len(), asked, "nothing new to ask MusicBrainz");
    let again = rows(&pool, root_id).await;
    let statuses: Vec<(&str, &str, Option<&str>)> = again
        .iter()
        .map(|row| {
            (
                row.name.as_str(),
                row.status.as_str(),
                row.chosen.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        statuses,
        [
            ("Mystery", "skipped", Some("local")),
            ("Second Album", "confirmed", Some(FAR_RELEASE))
        ],
        "the user's choices kept, the gone folder gone"
    );
    assert_eq!(
        identify_job::resume(&pool).await.expect("resumed"),
        0,
        "nothing pending to go on with"
    );

    // The user's search re-identifies the album; what it finds is to
    // check, however close.
    assert!(
        music::search_folder_album(&pool, searched.id, "Second")
            .await
            .expect("searched"),
        "the search is written"
    );
    fake.serve_release_group_search("second", vec![group_json(SECOND_GROUP, "Second")]);
    identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("the search runs");
    let found = music::folder_album(&pool, searched.id)
        .await
        .expect("the album")
        .expect("still listed");
    assert_eq!(
        (
            found.status.as_str(),
            found.basis.as_deref(),
            found.term.as_deref(),
            found.chosen.as_deref()
        ),
        (
            "guessed",
            Some("search"),
            Some("Second"),
            Some(SECOND_RELEASE)
        ),
        "{found:?}"
    );

    // MusicBrainz failing marks the album it was on and stops; looking
    // again tries it once more.
    album(base, "Zed Album", "Zed", &["Last"], None);
    fake.fail_next(&[StatusCode::BAD_REQUEST]);
    let failed = identify_job::identify_root(&pool, Some(&client), root_id).await;
    assert!(
        matches!(failed, Err(identify_job::IdentifyError::MusicBrainz(_))),
        "{failed:?}"
    );
    let zed = by_name(&rows(&pool, root_id).await, "Zed Album").clone();
    assert_eq!(zed.status, "error", "{zed:?}");
    assert!(
        zed.message
            .as_deref()
            .is_some_and(|message| message.starts_with("MusicBrainz failed")),
        "{zed:?}"
    );
    fake.serve_release_group_search("releasegroup:(zed) AND artist:(made up band)", Vec::new());
    fake.serve_release_group_search("zed", Vec::new());
    identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("identified at last");
    let zed = music::folder_album(&pool, zed.id)
        .await
        .expect("the album")
        .expect("still listed");
    assert_eq!(zed.status, "local", "{zed:?}");
}

/// D218: MusicBrainz busy past its client's retries pauses the run and
/// tries the same album again, instead of stopping it; still busy after
/// the last pause, it stops as before, the album marked.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_busy_musicbrainz_pauses_identifying_instead_of_stopping_it(pool: PgPool) {
    let disk = tempfile::tempdir().expect("a temporary folder");
    let base = disk.path().join("Music");
    let root = base.to_str().expect("a UTF-8 path").to_owned();
    album(&base, "Mystery", "Unknown Thing", &["Something"], None);
    let fake = FakeMusicBrainz::start().await;
    fake.serve_release_group_search(
        "releasegroup:(unknown thing) AND artist:(made up band)",
        Vec::new(),
    );
    fake.serve_release_group_search("unknown thing", Vec::new());
    let client = client(&fake);
    let root_id = music_root(&pool, &root).await;
    let pause = [Duration::from_millis(10)];

    // Busy through one request's every retry: still identified.
    fake.fail_next(&[StatusCode::SERVICE_UNAVAILABLE; 4]);
    identify_job::identify_root_pausing(&pool, Some(&client), root_id, &pause)
        .await
        .expect("identified after the pause");
    let mystery = by_name(&rows(&pool, root_id).await, "Mystery").clone();
    assert_eq!(mystery.status, "local", "{mystery:?}");

    // Busy past the last pause: stopped, the album marked.
    album(&base, "Second", "Other Thing", &["Else"], None);
    fake.fail_next(&[StatusCode::SERVICE_UNAVAILABLE; 8]);
    let failed = identify_job::identify_root_pausing(&pool, Some(&client), root_id, &pause).await;
    assert!(
        matches!(failed, Err(identify_job::IdentifyError::MusicBrainz(_))),
        "{failed:?}"
    );
    let second = by_name(&rows(&pool, root_id).await, "Second").clone();
    assert_eq!(second.status, "error", "{second:?}");
}

/// A search the user starts while identifying waits out a busy
/// MusicBrainz is what the album is identified by: the retry after the
/// pause reads the album again, and an older read is never written over
/// a newer one.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_search_during_a_busy_pause_is_not_overwritten(pool: PgPool) {
    let disk = tempfile::tempdir().expect("a temporary folder");
    let base = disk.path().join("Music");
    let root = base.to_str().expect("a UTF-8 path").to_owned();
    album(&base, "Mystery", "Unknown Thing", &["Something"], None);
    let fake = FakeMusicBrainz::start().await;
    fake.serve_release_group_search(
        "releasegroup:(unknown thing) AND artist:(made up band)",
        Vec::new(),
    );
    fake.serve_release_group_search("unknown thing", Vec::new());
    fake.serve_release_group_search("my search", Vec::new());
    let client = client(&fake);
    let root_id = music_root(&pool, &root).await;
    let pause = [Duration::from_secs(2)];

    // Busy through the first request's every retry; the user searches
    // during the pause that follows.
    fake.fail_next(&[StatusCode::SERVICE_UNAVAILABLE; 4]);
    let identifying = identify_job::identify_root_pausing(&pool, Some(&client), root_id, &pause);
    let searching = async {
        tokio::time::timeout(Duration::from_secs(60), async {
            while fake.seen().len() < 4 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the busy requests are made");
        let mystery = by_name(&rows(&pool, root_id).await, "Mystery").clone();
        assert_eq!(mystery.status, "pending", "not identified yet: {mystery:?}");
        music::search_folder_album(&pool, mystery.id, "My Search")
            .await
            .expect("searched")
    };
    let (identified, searched) = tokio::join!(identifying, searching);
    identified.expect("identified after the pause");
    assert!(searched, "the search is written");
    let mystery = by_name(&rows(&pool, root_id).await, "Mystery").clone();
    assert_eq!(
        (mystery.basis.as_deref(), mystery.term.as_deref()),
        (Some("search"), Some("My Search")),
        "identified by the user's search, not the older read: {mystery:?}"
    );
    assert_ne!(mystery.status, "pending", "{mystery:?}");
}

/// A folder that can't be read is no proof its albums are gone: the
/// albums listed under it, and the user's choices, stay, and the folder
/// is named for the page.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn albums_under_an_unreadable_folder_stay_listed(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;
    let disk = tempfile::tempdir().expect("a temporary folder");
    let base = disk.path().join("Music");
    let root = base.to_str().expect("a UTF-8 path").to_owned();
    album(
        &base,
        "Locked/Mystery",
        "Unknown Thing",
        &["Something"],
        None,
    );
    album(&base, "Open", "Zed", &["Last"], None);
    let fake = FakeMusicBrainz::start().await;
    for query in [
        "releasegroup:(unknown thing) AND artist:(made up band)",
        "unknown thing",
        "releasegroup:(zed) AND artist:(made up band)",
        "zed",
    ] {
        fake.serve_release_group_search(query, Vec::new());
    }
    let client = client(&fake);
    let root_id = music_root(&pool, &root).await;
    identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("the albums are identified");
    let mystery = by_name(&rows(&pool, root_id).await, "Locked/Mystery").clone();
    assert!(
        music::skip_folder_album(&pool, mystery.id)
            .await
            .expect("skipped"),
        "left out"
    );

    let locked = base.join("Locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))
        .expect("the folder is locked");
    if std::fs::read_dir(&locked).is_ok() {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        eprintln!("skipped: running with rights that read a folder of mode 000");
        return;
    }
    let summary = identify_job::identify_root(&pool, Some(&client), root_id).await;
    let unreadable = music::music_root_unreadable_folders(&pool, root_id)
        .await
        .expect("the unreadable folders");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))
        .expect("the folder is unlocked");
    let summary = summary.expect("looked again");
    assert!(
        summary.contains("1 folders couldn't be read"),
        "the summary says so: {summary}"
    );
    assert_eq!(
        unreadable,
        [locked.to_string_lossy().into_owned()],
        "the folder is named"
    );
    let kept: Vec<(String, String)> = rows(&pool, root_id)
        .await
        .into_iter()
        .map(|row| (row.name, row.status))
        .collect();
    assert!(
        kept.contains(&("Locked/Mystery".to_owned(), "skipped".to_owned())),
        "the album under the locked folder stays, still left out: {kept:?}"
    );
    assert!(
        kept.iter().any(|(name, _)| name == "Open"),
        "the readable album stays too: {kept:?}"
    );

    // Readable again: nothing is named any more.
    identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("looked again");
    assert!(
        music::music_root_unreadable_folders(&pool, root_id)
            .await
            .expect("the unreadable folders")
            .is_empty(),
        "every folder was read"
    );
}

/// A root folder that is empty (a share not mounted yet at start-up,
/// when the identification resumes) or missing is not walked: the
/// albums listed for it and the user's choices stay.
/// The daily disk scan keeps every file of the root folder it can't
/// match as a track file of no track (D224): those are what Library
/// Import is for, so they are listed; a file of an album the library has
/// is not.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn files_a_disk_scan_left_unmapped_are_listed(pool: PgPool) {
    let disk = tempfile::tempdir().expect("a temporary folder");
    let base = disk.path();
    let root = base.to_str().expect("a UTF-8 path").to_owned();
    album(base, "Mystery", "Unknown Thing", &["Something"], None);
    album(base, "Owned Album", "Owned", &["Mine"], None);
    track_file(&pool, &base.join("Mystery/01 - Something.flac"), false).await;
    track_file(&pool, &base.join("Owned Album/01 - Mine.flac"), true).await;
    let fake = FakeMusicBrainz::start().await;
    fake.serve_release_group_search(
        "releasegroup:(unknown thing) AND artist:(made up band)",
        Vec::new(),
    );
    fake.serve_release_group_search("unknown thing", Vec::new());
    let client = client(&fake);
    let root_id = music_root(&pool, &root).await;

    identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("the album is identified");
    let names: Vec<String> = rows(&pool, root_id)
        .await
        .into_iter()
        .map(|row| row.name)
        .collect();
    assert_eq!(
        names,
        ["Mystery"],
        "the unmapped file's album listed, the library's left out"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_empty_or_missing_root_folder_changes_nothing(pool: PgPool) {
    let disk = tempfile::tempdir().expect("a temporary folder");
    let base = disk.path().join("Share");
    let root = base.to_str().expect("a UTF-8 path").to_owned();
    album(&base, "Mystery", "Unknown Thing", &["Something"], None);
    let fake = FakeMusicBrainz::start().await;
    fake.serve_release_group_search(
        "releasegroup:(unknown thing) AND artist:(made up band)",
        Vec::new(),
    );
    fake.serve_release_group_search("unknown thing", Vec::new());
    let client = client(&fake);
    let root_id = music_root(&pool, &root).await;
    identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("the album is identified");
    let local = by_name(&rows(&pool, root_id).await, "Mystery").clone();
    assert!(
        music::skip_folder_album(&pool, local.id)
            .await
            .expect("skipped"),
        "left out"
    );

    std::fs::remove_dir_all(base.join("Mystery")).expect("the share is emptied");
    let empty = identify_job::identify_root(&pool, Some(&client), root_id).await;
    assert!(
        matches!(empty, Err(identify_job::IdentifyError::EmptyRoot(_))),
        "{empty:?}"
    );
    std::fs::remove_dir(&base).expect("the share is gone");
    let missing = identify_job::identify_root(&pool, Some(&client), root_id).await;
    assert!(
        matches!(missing, Err(identify_job::IdentifyError::EmptyRoot(_))),
        "{missing:?}"
    );
    let kept: Vec<(String, String)> = rows(&pool, root_id)
        .await
        .into_iter()
        .map(|row| (row.name, row.status))
        .collect();
    assert_eq!(
        kept,
        [("Mystery".to_owned(), "skipped".to_owned())],
        "the listed album and the user's choice are kept"
    );
}

fn found(folder: &str, key: &str, album: &str, files: &[&str]) -> FoundFolderAlbum {
    FoundFolderAlbum {
        folder: folder.to_owned(),
        name: folder.trim_start_matches("/music/").to_owned(),
        group_key: key.to_owned(),
        files: files.iter().map(|file| (*file).to_owned()).collect(),
        tag_album: Some(album.to_owned()),
        tag_artist: Some("Made Up Band".to_owned()),
        tag_year: Some(2001),
    }
}

/// Looking again refreshes the files of albums the user hasn't acted on
/// (pending again when they changed) and keeps the others; a queued
/// album is claimed with its copies (a local album's other format in the
/// same folder), the picked one first, and a restart's adds go back to
/// the queue.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn queued_albums_are_claimed_with_their_copies(pool: PgPool) {
    let root_id = music_root(&pool, "/music").await;
    let listed = [
        found("/music/A", "a|flac", "A", &["/music/A/01.flac"]),
        found("/music/A", "a|opus", "A", &["/music/A/01.opus"]),
        found("/music/B", "", "B", &["/music/B/01.flac"]),
        found("/music/C", "", "C", &["/music/C/01.flac"]),
    ];
    assert_eq!(
        music::sync_folder_albums(&pool, root_id, &listed, &[])
            .await
            .expect("listed"),
        4,
        "all pending"
    );
    let all = rows(&pool, root_id).await;
    let id_of = |folder: &str, key: &str| {
        all.iter()
            .find(|row| row.folder == folder && row.group_key == key)
            .map(|row| row.id)
            .unwrap()
    };
    let (flac, opus, b, c) = (
        id_of("/music/A", "a|flac"),
        id_of("/music/A", "a|opus"),
        id_of("/music/B", ""),
        id_of("/music/C", ""),
    );
    for (id, chosen) in [(flac, "local"), (opus, "local"), (b, SECOND_RELEASE)] {
        assert!(
            music::confirm_folder_album(&pool, id, chosen)
                .await
                .expect("confirmed"),
            "{id} confirmed"
        );
    }

    // C's files changed: pending again with them; the confirmed keep
    // theirs.
    let relisted = [
        found(
            "/music/A",
            "a|flac",
            "A",
            &["/music/A/01.flac", "/music/A/02.flac"],
        ),
        listed[1].clone(),
        listed[2].clone(),
        found(
            "/music/C",
            "",
            "C",
            &["/music/C/01.flac", "/music/C/02.flac"],
        ),
    ];
    music::sync_folder_albums(&pool, root_id, &relisted, &[])
        .await
        .expect("listed again");
    let a = music::folder_album(&pool, flac).await.unwrap().unwrap();
    assert_eq!(
        (a.status.as_str(), a.files.len()),
        ("confirmed", 1),
        "the user's row as they set it"
    );
    let changed = music::folder_album(&pool, c).await.unwrap().unwrap();
    assert_eq!(
        (changed.status.as_str(), changed.files.len()),
        ("pending", 2),
        "the others take the files found"
    );

    assert_eq!(
        music::queue_confirmed_folder_albums(&pool, root_id)
            .await
            .expect("queued"),
        3,
        "the confirmed queued"
    );
    assert!(
        music::any_folder_albums_to_add(&pool)
            .await
            .expect("queued"),
        "something to add"
    );
    let claimed: Vec<i64> = music::claim_next_folder_albums(&pool)
        .await
        .expect("claimed")
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(
        claimed,
        [flac, opus],
        "the local album with its copy, the first first"
    );
    let next = music::claim_next_folder_albums(&pool)
        .await
        .expect("claimed");
    assert_eq!(
        next.iter()
            .map(|row| (row.id, row.status.as_str()))
            .collect::<Vec<_>>(),
        [(b, "adding")],
        "the next album, being added"
    );
    assert!(
        music::claim_next_folder_albums(&pool)
            .await
            .expect("claimed")
            .is_empty(),
        "nothing left queued"
    );

    music::finish_folder_album(&pool, flac, "added", Some("Added"), None)
        .await
        .expect("finished");
    music::finish_folder_album(&pool, opus, "failed", Some("A copy"), None)
        .await
        .expect("finished");
    assert_eq!(
        music::requeue_adding_folder_albums(&pool)
            .await
            .expect("requeued"),
        1,
        "the one a stop left being added"
    );
    let again: Vec<i64> = music::claim_next_folder_albums(&pool)
        .await
        .expect("claimed")
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(again, [b], "claimed again after the restart");
    let added = music::folder_album(&pool, flac).await.unwrap().unwrap();
    assert_eq!(
        (added.status.as_str(), added.message.as_deref()),
        ("added", Some("Added")),
        "{added:?}"
    );

    // An added album stays when its files are gone; the rest go.
    music::sync_folder_albums(&pool, root_id, &[], &[])
        .await
        .expect("listed");
    let left: Vec<i64> = rows(&pool, root_id)
        .await
        .iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(left, [flac, b], "the added and the one being added stay");
}

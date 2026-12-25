//! Music > Library Import (D196, 22h) against PostgreSQL (`db-tests`): a
//! music root folder's unmapped folders identified by their tags and
//! names on a fake MusicBrainz, and the confirmed artists added with the
//! root folder's defaults and their folders as their paths.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-server --features db-tests --test music_library_import
#![cfg(feature = "db-tests")]
// Unwrapping is fine in tests; clippy's in-test allowance doesn't reach
// the shared fake MusicBrainz.
#![allow(clippy::unwrap_used)]

#[path = "../../denkeeper-metadata/tests/support/music_brainz.rs"]
mod music_brainz;

use std::path::Path;
use std::time::Duration;

use denkeeper_db::commands::{CommandFlags, NewCommand, Priority, Trigger};
use denkeeper_db::music::{self, MusicFolderMatch, MusicRootFolderSettings};
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_server::music_artists;
use denkeeper_server::music_library_import::folder_identity::VARIOUS_ARTISTS_ID;
use denkeeper_server::music_library_import::{add_job, identify_job};
use music_brainz::FakeMusicBrainz;
use serde_json::{Value, json};
use sqlx::PgPool;

const TAGGED: &str = "11111111-2222-3333-4444-555555555555";
const NAMED: &str = "22222222-2222-3333-4444-555555555555";
const NAMESAKE: &str = "33333333-2222-3333-4444-555555555555";
const KNOWN: &str = "44444444-2222-3333-4444-555555555555";

/// A minimal FLAC file (the marker and a STREAMINFO block) with Vorbis
/// comments: album artist, artist and, as Picard writes it, the album
/// artist's MusicBrainz id.
fn tagged_flac(path: &Path, album_artist: &str, artist: &str, album_artist_id: Option<&str>) {
    use lofty::config::WriteOptions;
    use lofty::prelude::{Accessor, ItemKey, TagExt};
    use lofty::tag::{Tag, TagType};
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
    tag.set_title("One".to_owned());
    tag.set_artist(artist.to_owned());
    tag.insert_text(ItemKey::AlbumArtist, album_artist.to_owned());
    tag.set_album("First".to_owned());
    tag.set_track(1);
    if let Some(id) = album_artist_id {
        tag.insert_text(ItemKey::MusicBrainzReleaseArtistId, id.to_owned());
    }
    tag.save_to_path(path, WriteOptions::default())
        .expect("the test file is tagged");
}

fn folder(root: &Path, name: &str) -> std::path::PathBuf {
    let path = root.join(name);
    std::fs::create_dir_all(&path).expect("the test folder is made");
    path
}

fn serve_artist(fake: &FakeMusicBrainz, id: &str, name: &str) {
    fake.serve(
        &format!("/artist/{id}?inc=aliases+genres+ratings+url-rels"),
        json!({"id": id, "name": name, "sort-name": name, "type": "Group"}),
    );
}

fn serve_search(fake: &FakeMusicBrainz, query: &str, artists: &[(&str, &str)]) {
    let artists: Vec<Value> = artists
        .iter()
        .map(|(id, name)| json!({"id": id, "name": name, "type": "Group"}))
        .collect();
    fake.serve(
        &format!("/artist?limit=25&query={query}"),
        json!({ "artists": artists }),
    );
}

fn client(fake: &FakeMusicBrainz) -> MusicBrainzClient {
    MusicBrainzClient::with_base_url(fake.base_url.clone(), Duration::ZERO)
        .expect("the client is set up")
}

/// A music root folder at `path` monitoring the first album, new albums
/// as they come, tagged `found`; its id and settings.
async fn music_root(pool: &PgPool, path: &str) -> (i32, MusicRootFolderSettings) {
    let quality = music::music_quality_profiles(pool)
        .await
        .expect("quality profiles")[0]
        .id;
    let metadata = music::music_metadata_profiles(pool)
        .await
        .expect("metadata profiles")[0]
        .id;
    let tag = denkeeper_db::library::add_tag(pool, "found")
        .await
        .expect("the tag is added");
    let settings = MusicRootFolderSettings {
        name: "Music".to_owned(),
        default_metadata_profile_id: metadata,
        default_quality_profile_id: quality,
        default_monitor_option: "first".to_owned(),
        default_new_item_monitor_option: "new".to_owned(),
        default_tags: vec![tag],
    };
    let root = music::insert_music_root_folder(pool, path, &settings)
        .await
        .expect("the root folder is added");
    (root.id, settings)
}

fn refresh_command() -> NewCommand {
    NewCommand {
        name: "RefreshArtist".to_owned(),
        body: Value::Null,
        priority: Priority::Normal,
        trigger: Trigger::Unspecified,
        flags: CommandFlags::default(),
        send_updates_to_client: false,
        update_scheduled_task: false,
        client_user_agent: None,
        max_attempts: 2,
        suppress_messages: false,
    }
}

fn by_name<'a>(rows: &'a [MusicFolderMatch], name: &str) -> &'a MusicFolderMatch {
    rows.iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("{name} is listed: {rows:?}"))
}

/// Picard's id finds its artist by lookup; an album artist tag and a
/// folder's name are searched for; a compilation and a folder an artist
/// has aren't guessed at. Identifying again keeps the user's choices,
/// asks MusicBrainz nothing more and forgets folders gone from disk.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn unmapped_folders_are_identified_by_their_tags_and_names(pool: PgPool) {
    let disk = tempfile::tempdir().expect("a temporary folder");
    let root = disk.path().to_str().expect("a UTF-8 path").to_owned();
    let picard = folder(disk.path(), "Made Up Band");
    for track in ["01.flac", "02.flac"] {
        tagged_flac(
            &picard.join(track),
            "Made Up Band",
            "Made Up Band",
            Some(TAGGED),
        );
    }
    let plain = folder(disk.path(), "misc rips");
    tagged_flac(
        &plain.join("01.flac"),
        "Named Band",
        "Named Band feat. Guest",
        None,
    );
    folder(disk.path(), "Twin Name (2004)");
    let compilation = folder(disk.path(), "Hits of the Year");
    tagged_flac(
        &compilation.join("01.flac"),
        "Various Artists",
        "Someone",
        Some(VARIOUS_ARTISTS_ID),
    );
    let known = folder(disk.path(), "Known Band");

    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake, TAGGED, "Made Up Band");
    serve_artist(&fake, KNOWN, "Known Band");
    serve_search(
        &fake,
        "named band",
        &[(NAMED, "Named Band"), (NAMESAKE, "Named Band Tribute")],
    );
    serve_search(
        &fake,
        "twin name",
        &[(NAMED, "Twin Name"), (NAMESAKE, "Twin Name")],
    );
    let client = client(&fake);
    let (root_id, settings) = music_root(&pool, &root).await;
    let known_path = known.to_str().expect("a UTF-8 path");
    music_artists::add_artist(
        &pool,
        &client,
        KNOWN,
        &add_job::add_choices(&settings, known_path),
        refresh_command(),
    )
    .await
    .expect("the known artist is added");

    let summary = identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("the folders are identified");
    assert!(summary.starts_with("Identified 4 folders"), "{summary}");
    let rows = music::music_folder_matches(&pool, root_id)
        .await
        .expect("the folders");
    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Hits of the Year",
            "Made Up Band",
            "misc rips",
            "Twin Name (2004)"
        ],
        "the known artist's folder isn't listed; by name, case ignored"
    );

    let by_id = by_name(&rows, "Made Up Band");
    assert_eq!(
        (
            by_id.status.as_str(),
            by_id.basis.as_deref(),
            by_id.chosen.as_deref(),
            by_id.term.as_deref()
        ),
        ("proposed", Some("tag-id"), Some(TAGGED), Some(TAGGED)),
        "{by_id:?}"
    );
    assert_eq!(by_id.candidates[0]["name"], "Made Up Band", "{by_id:?}");
    assert_eq!(by_id.path, format!("{root}/Made Up Band"), "the full path");

    let by_tags = by_name(&rows, "misc rips");
    assert_eq!(
        (
            by_tags.status.as_str(),
            by_tags.basis.as_deref(),
            by_tags.chosen.as_deref(),
            by_tags.term.as_deref()
        ),
        ("proposed", Some("tags"), Some(NAMED), Some("Named Band")),
        "the album artist, not the track's credit: {by_tags:?}"
    );
    assert_eq!(
        by_tags.candidates.as_array().map(Vec::len),
        Some(2),
        "the alternatives kept: {by_tags:?}"
    );

    let by_folder = by_name(&rows, "Twin Name (2004)");
    assert_eq!(
        (
            by_folder.status.as_str(),
            by_folder.basis.as_deref(),
            by_folder.chosen.as_deref(),
            by_folder.term.as_deref()
        ),
        ("guessed", Some("folder"), Some(NAMED), Some("Twin Name")),
        "two artists of the name: the first chosen, to check: {by_folder:?}"
    );
    assert!(
        by_folder
            .message
            .as_deref()
            .is_some_and(|message| message.contains("Several artists")),
        "{by_folder:?}"
    );

    let various = by_name(&rows, "Hits of the Year");
    assert_eq!(
        (various.status.as_str(), various.chosen.as_deref()),
        ("unmatched", None),
        "{various:?}"
    );
    assert!(
        various
            .message
            .as_deref()
            .is_some_and(|message| message.starts_with("Various artists")),
        "{various:?}"
    );
    let seen: Vec<String> = fake.seen().into_iter().map(|seen| seen.key).collect();
    assert!(
        seen.contains(&format!(
            "/artist/{TAGGED}?inc=aliases+genres+ratings+url-rels"
        )),
        "looked up by id: {seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|key| key.contains("hits") || key.contains("various")),
        "the compilation isn't searched for: {seen:?}"
    );

    // The user's choice stays; only new folders are asked about; a
    // folder gone from disk goes.
    assert!(
        music::confirm_music_folder(&pool, by_tags.id, NAMESAKE)
            .await
            .expect("confirmed"),
        "an identified folder takes the user's choice"
    );
    std::fs::remove_dir(disk.path().join("Twin Name (2004)")).expect("the folder is removed");
    let asked = fake.seen().len();
    identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("identified again");
    assert_eq!(fake.seen().len(), asked, "nothing new to ask MusicBrainz");
    let again = music::music_folder_matches(&pool, root_id)
        .await
        .expect("the folders");
    let names: Vec<&str> = again.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(
        names,
        ["Hits of the Year", "Made Up Band", "misc rips"],
        "the gone one goes"
    );
    let kept = by_name(&again, "misc rips");
    assert_eq!(
        (kept.status.as_str(), kept.chosen.as_deref()),
        ("confirmed", Some(NAMESAKE)),
        "the user's choice stays"
    );
    assert_eq!(
        identify_job::resume(&pool).await.expect("resumed"),
        0,
        "nothing pending to go on with"
    );
}

/// Confirmed folders are added one after another, each with the root
/// folder's defaults and its folder as its path, its refresh queued; one
/// gone from disk meanwhile fails with why, and the rest go on.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn confirmed_folders_are_added_with_the_root_folders_defaults(pool: PgPool) {
    let disk = tempfile::tempdir().expect("a temporary folder");
    let root = disk.path().to_str().expect("a UTF-8 path").to_owned();
    let band = folder(disk.path(), "Made Up Band");
    tagged_flac(
        &band.join("01.flac"),
        "Made Up Band",
        "Made Up Band",
        Some(TAGGED),
    );
    let gone = folder(disk.path(), "Gone Band");
    let fake = FakeMusicBrainz::start().await;
    serve_artist(&fake, TAGGED, "Made Up Band");
    serve_artist(&fake, NAMED, "Gone Band");
    serve_search(&fake, "gone band", &[(NAMED, "Gone Band")]);
    let client = client(&fake);
    let (root_id, settings) = music_root(&pool, &root).await;
    identify_job::identify_root(&pool, Some(&client), root_id)
        .await
        .expect("the folders are identified");

    assert_eq!(
        music::confirm_proposed_music_folders(&pool, root_id)
            .await
            .expect("confirmed"),
        2,
        "both were sure"
    );
    assert_eq!(
        music::queue_confirmed_music_folders(&pool, root_id)
            .await
            .expect("queued"),
        2,
        "both queued"
    );
    assert!(
        add_job::resume(&pool).await.expect("resumed"),
        "queued folders are added after a restart"
    );
    std::fs::remove_dir(&gone).expect("the folder is removed");

    let summary = add_job::add_queued(&pool, &client)
        .await
        .expect("the artists are added");
    assert!(
        summary.contains("Added 1 artists") && summary.contains("1 failed"),
        "{summary}"
    );
    let artists = music::artist_views(&pool, None).await.expect("artists");
    assert_eq!(artists.len(), 1, "only the folder still there: {artists:?}");
    let artist = &artists[0];
    assert_eq!(artist.foreign_artist_id, TAGGED, "{artist:?}");
    assert_eq!(
        artist.path,
        format!("{root}/Made Up Band"),
        "its folder as it is"
    );
    assert_eq!(
        (
            artist.quality_profile_id,
            artist.metadata_profile_id,
            artist.monitored,
            artist.monitor_new_items.as_str(),
            artist.tags.clone()
        ),
        (
            settings.default_quality_profile_id,
            settings.default_metadata_profile_id,
            true,
            "new",
            settings.default_tags.clone()
        ),
        "the root folder's defaults"
    );
    let options = artist.add_options.clone().unwrap_or_default();
    assert_eq!(
        (&options["monitor"], &options["searchForMissingAlbums"]),
        (&json!("first"), &json!(false)),
        "monitored as the root folder says, nothing searched: {options}"
    );
    let refresh: Vec<Value> =
        sqlx::query_scalar("SELECT body FROM commands WHERE name = 'RefreshArtist'")
            .fetch_all(&pool)
            .await
            .expect("the commands");
    assert_eq!(
        refresh,
        [json!({"artistIds": [artist.id], "isNewArtist": true})],
        "its refresh, which scans its folder, is queued"
    );

    let rows = music::music_folder_matches(&pool, root_id)
        .await
        .expect("the folders");
    let added = by_name(&rows, "Made Up Band");
    assert_eq!(
        (added.status.as_str(), added.artist_id),
        ("added", Some(artist.id)),
        "{added:?}"
    );
    let failed = by_name(&rows, "Gone Band");
    assert_eq!(failed.status, "failed", "{failed:?}");
    assert!(
        failed
            .message
            .as_deref()
            .is_some_and(|message| message.contains("no longer on disk")),
        "{failed:?}"
    );
    assert!(
        !music::music_folders_queued(&pool).await.expect("queued"),
        "nothing left to add"
    );
}

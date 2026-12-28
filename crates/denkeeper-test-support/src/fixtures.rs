//! Fixtures several server suites use: made-up ids, a TMDB client of the
//! fake, a command as the worker hands it out, a new series' add choices
//! applied, and tagged FLAC files.
//! Nothing here is real TMDB or MusicBrainz data.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use denkeeper_db::Secret;
use denkeeper_db::commands::{Command, CommandResult, Priority, Status, Trigger};
use denkeeper_db::sqlx::PgPool;
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_metadata::tmdb::TmdbClient;
use serde_json::Value;

/// A fictional show's TMDB id (Possible Agents in the suites).
pub const SHOW: i64 = 900_001;
/// A fictional movie's TMDB id (Possible Heist in the suites).
pub const MOVIE: i64 = 910_001;
/// A made-up MusicBrainz artist id (Made Up Band in the music suites).
pub const ARTIST: &str = "11111111-2222-3333-4444-555555555555";

/// A TMDB client of `fake`, unpaced; covers come from the fake too, so no
/// test calls TMDB.
///
/// # Panics
///
/// When the client can't be built.
pub fn tmdb_client(fake: &FakeTmdb) -> Arc<TmdbClient> {
    Arc::new(
        TmdbClient::with_base_url(
            Secret::new("test-key".to_owned()),
            fake.base_url.clone(),
            Duration::ZERO,
        )
        .expect("a TMDB client of the fake")
        .with_image_base(format!("{}/t/p", fake.base_url)),
    )
}

/// A new series' add choices applied, as the `RefreshSeries` command does
/// after the first refresh and scan (D18), for tests that refresh with
/// `denkeeper_metadata::refresh_series` alone and have no files on disk.
///
/// # Panics
///
/// On a database error.
pub async fn apply_add_choices(pool: &PgPool, series_id: i32) {
    let mut transaction = pool.begin().await.expect("a transaction");
    denkeeper_db::library::apply_pending_add(
        &mut transaction,
        series_id,
        chrono::Utc::now().date_naive(),
    )
    .await
    .expect("the add choices applied");
    transaction
        .commit()
        .await
        .expect("the add choices committed");
}

/// A command as the worker hands it to a handler: started manually, its
/// first attempt of one, not long-running, updating its scheduled task.
pub fn command(name: &str, body: Value) -> Command {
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

/// What a test FLAC file's Vorbis comments say; `None` leaves a field
/// out.
#[derive(Debug, Clone, Copy, Default)]
pub struct FlacTags<'a> {
    pub title: Option<&'a str>,
    pub artist: Option<&'a str>,
    pub album_artist: Option<&'a str>,
    pub album: Option<&'a str>,
    pub track: Option<u32>,
    pub disc: Option<u32>,
    /// The recording date, a year or a date.
    pub date: Option<&'a str>,
    /// The MusicBrainz Album Id, a release's, as Picard writes it.
    pub release_id: Option<&'a str>,
}

/// A minimal FLAC file at `path`, its folders made: the marker and a
/// STREAMINFO block (44.1 kHz, 16 bits, stereo, `length` long in whole
/// seconds, no frames), with `tags` as Vorbis comments.
///
/// # Panics
///
/// When the file can't be written or tagged.
pub fn tagged_flac(path: &Path, length: Duration, tags: &FlacTags<'_>) {
    use lofty::config::WriteOptions;
    use lofty::prelude::{Accessor, ItemKey, TagExt};
    use lofty::tag::{Tag, TagType};
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).expect("the test folder is made");
    }
    let mut bytes = b"fLaC".to_vec();
    bytes.extend([0x80, 0, 0, 34]);
    bytes.extend(4096u16.to_be_bytes());
    bytes.extend(4096u16.to_be_bytes());
    bytes.extend([0; 6]);
    let samples: u64 = 44_100 * length.as_secs();
    let packed: u64 = (44_100 << 44) | (1 << 41) | (15 << 36) | samples;
    bytes.extend(packed.to_be_bytes());
    bytes.extend([0; 16]);
    std::fs::write(path, bytes).expect("the test file is written");
    let mut tag = Tag::new(TagType::VorbisComments);
    if let Some(title) = tags.title {
        tag.set_title(title.to_owned());
    }
    if let Some(artist) = tags.artist {
        tag.set_artist(artist.to_owned());
    }
    if let Some(album_artist) = tags.album_artist {
        tag.insert_text(ItemKey::AlbumArtist, album_artist.to_owned());
    }
    if let Some(album) = tags.album {
        tag.set_album(album.to_owned());
    }
    if let Some(track) = tags.track {
        tag.set_track(track);
    }
    if let Some(disc) = tags.disc {
        tag.set_disk(disc);
    }
    if let Some(date) = tags.date {
        tag.insert_text(ItemKey::RecordingDate, date.to_owned());
    }
    if let Some(id) = tags.release_id {
        tag.insert_text(ItemKey::MusicBrainzReleaseId, id.to_owned());
    }
    tag.save_to_path(path, WriteOptions::default())
        .expect("the test file is tagged");
}

/// Whether `folder`'s filesystem makes reflinks: a probe file cloned
/// there and removed.
///
/// # Panics
/// When the probe file can't be written or removed.
#[must_use]
pub fn reflinks_in(folder: &Path) -> bool {
    let probe = folder.join("probe");
    let clone = folder.join("probe-clone");
    std::fs::write(&probe, b"probe").expect("the probe is written");
    let made = denkeeper_server::import::reflink::clone_file(&probe, &clone).is_ok();
    let _ = std::fs::remove_file(&clone);
    std::fs::remove_file(&probe).expect("the probe is removed");
    made
}

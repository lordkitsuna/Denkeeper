//! `AddMusicFolders` (D198, steps 23b to 23e): adds the albums the user
//! confirmed on Music > Library Import. Each claim takes one album's
//! folder groups (often one; several when the same album is there twice,
//! as FLAC and Opus): the album is added, from MusicBrainz as Lidarr's
//! `AddAlbum` adds it (its artist, when new, unmonitored but for this
//! album, with the Everything metadata profile and a folder by the
//! naming settings), or as a local album; the best copy's files are
//! imported into it as Lidarr's manual import does when the user names
//! the album and release, moved and renamed, then tagged with the cover
//! embedded; the folder's other files go with them, a `cover.jpg` is
//! left, and the old folder goes once nothing of value is left. The other
//! copies stay where they are; each of their files that is the same track
//! as a file of the best copy now in the library is listed on Activity >
//! Cleanup, and the rest (tracks the best copy lacks) are left alone.
//! Nothing is searched for. Each claim ends added or failed, so a
//! restart goes on from what is still queued.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Command, CommandError, HandlerResult, NewCommand, Registry};
use denkeeper_db::music::{self, MusicFolderAlbum, MusicRootFolder, NewMusicLeftover};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_matching::music_distance::{FileTrackInfo, LocalTrack, VARIOUS_ARTIST_IDS};
use denkeeper_metadata::cover_art::CoverArtClient;
use denkeeper_metadata::musicbrainz::mb_client::{MusicBrainzClient, MusicBrainzError};
use denkeeper_organizer::track_file_name_builder::MusicNamingConfig;
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_quality_parser::MusicQualityModel;
use serde_json::{Value, json};

use crate::folders::Folders;
use crate::import::transfer::Mode;
use crate::music_artists::{self, AlbumAddError, ArtistAddChoices, ArtistAddError, ArtistFolder};
use crate::music_import::audio_tag;
use crate::music_import::identification::{IdentificationConfig, IdentificationOverrides};
use crate::music_import::music_import_approved::{self, ImportOptions, MusicImportResultType};
use crate::music_import::music_import_decision::{self, MusicImportDecision, MusicImportRequest};
use crate::music_import::track_retag::{self, TagSettings};
use crate::music_library_import::album_cover;
use crate::music_library_import::folder_files::{self, KeptFolders};
use crate::music_library_import::folder_walk;
use crate::music_library_import::local_album;

/// The command's name; its body is empty.
pub const COMMAND: &str = "AddMusicFolders";

/// What `chosen` holds for a local album.
const LOCAL: &str = "local";

/// The metadata profile the artists Library Import adds get (migration
/// 131), by name; the root folder's default when the user removed it.
const EVERYTHING: &str = "Everything";

/// The metadata profile that keeps no album by its type (Lidarr's
/// `None`), for Various Artists.
const NONE_PROFILE: &str = "None";

/// Why a copy's files were left where they are.
const BETTER_COPY: &str = "A better copy is in the library";
/// Why a file whose track the library had already was left; Activity >
/// Cleanup tells such files from better copies' by it.
pub const ALREADY_THERE: &str = "The library already has this track";

/// Problems a message names before it counts the rest.
const NAMED_PROBLEMS: usize = 5;

#[must_use]
pub fn command_body() -> Value {
    json!({})
}

/// `AddMusicFolders`, to queue.
#[must_use]
pub fn queued() -> NewCommand {
    crate::command_queue::queued(COMMAND, command_body())
}

/// Registers `AddMusicFolders` without a Cover Art Archive client: a
/// MusicBrainz album gets the folder's own front image as its cover.
pub fn register(
    registry: &mut Registry,
    pool: PgPool,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
    folders: Folders,
) {
    register_with_covers(registry, pool, musicbrainz, None, folders);
}

/// Registers `AddMusicFolders`, long running so exclusive commands wait;
/// `covers` fetches MusicBrainz albums' covers from the Cover Art
/// Archive, kept in `folders`. The disk is held one album at a time, so
/// downloads' imports and other moves go on between albums.
pub fn register_with_covers(
    registry: &mut Registry,
    pool: PgPool,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
    covers: Option<Arc<CoverArtClient>>,
    folders: Folders,
) {
    let flags = commands::CommandFlags {
        is_long_running: true,
        ..commands::CommandFlags::default()
    };
    registry.register(COMMAND, flags, move |command| {
        let pool = pool.clone();
        let musicbrainz = musicbrainz.clone();
        let covers = covers.clone();
        let folders = folders.clone();
        async move {
            handle(
                &pool,
                &folders,
                musicbrainz.as_deref(),
                covers.as_deref(),
                &command,
            )
            .await
        }
    });
}

async fn handle(
    pool: &PgPool,
    folders: &Folders,
    musicbrainz: Option<&MusicBrainzClient>,
    covers: Option<&CoverArtClient>,
    _command: &Command,
) -> HandlerResult {
    let summary = add_queued_with(pool, folders, musicbrainz, covers)
        .await
        .map_err(|error| {
            CommandError::new(format!("Adding the confirmed albums stopped: {error}"))
        })?;
    Ok(Some(summary))
}

/// Queues `AddMusicFolders` when albums are still queued or were being
/// added: at start, for those a stop interrupted. Whether it did.
///
/// # Errors
/// The database's.
pub async fn resume(pool: &PgPool) -> Result<bool, sqlx::Error> {
    music::requeue_adding_folder_albums(pool).await?;
    if !music::any_folder_albums_to_add(pool).await? {
        return Ok(false);
    }
    commands::push(pool, &queued()).await?;
    Ok(true)
}

/// Adds every queued album, one claim after another; each claim's groups
/// end added or failed with why, and one failing doesn't stop the rest.
/// Without `musicbrainz`, MusicBrainz albums fail and local ones are
/// added. The albums' covers are kept in `folders`. A summary for the
/// command's message.
///
/// # Errors
/// The database's while claiming or finishing; what was claimed is
/// queued again by the next run.
pub async fn add_queued_with(
    pool: &PgPool,
    folders: &Folders,
    musicbrainz: Option<&MusicBrainzClient>,
    covers: Option<&CoverArtClient>,
) -> Result<String, sqlx::Error> {
    add_queued_pausing(pool, folders, musicbrainz, covers, &BUSY_PAUSES).await
}

/// [`add_queued_with`] with `pauses` before an album is tried again while
/// MusicBrainz stays busy or unreachable past its client's own retries
/// (D242). Past the last pause the run stops and what is left stays
/// queued, the album it was adding too, for the next run.
///
/// # Errors
/// As [`add_queued_with`].
pub async fn add_queued_pausing(
    pool: &PgPool,
    folders: &Folders,
    musicbrainz: Option<&MusicBrainzClient>,
    covers: Option<&CoverArtClient>,
    pauses: &[Duration],
) -> Result<String, sqlx::Error> {
    music::requeue_adding_folder_albums(pool).await?;
    let clients = Clients {
        musicbrainz,
        covers,
        folders,
    };
    let mut added = 0;
    let mut failed = 0;
    loop {
        let set = music::claim_next_folder_albums(pool).await?;
        let Some(first) = set.first() else {
            break;
        };
        let mut pause = pauses.iter();
        let finished = loop {
            match add_set(pool, clients, &set).await {
                Ok(Added::Finished(finished)) => break Some(finished),
                Ok(Added::Busy(error)) => {
                    let Some(wait) = pause.next() else {
                        break None;
                    };
                    tracing::warn!(
                        folder = %first.folder,
                        %error,
                        retry_in = ?wait,
                        "music library import: MusicBrainz busy; waiting, then the same album again"
                    );
                    tokio::time::sleep(*wait).await;
                }
                Err(error) => {
                    tracing::warn!(folder = %first.folder, %error, "music library import: album not added");
                    break Some(
                        set.iter()
                            .map(|row| {
                                Finished::failed(row.id, format!("Database error: {error}"), None)
                            })
                            .collect(),
                    );
                }
            }
        };
        // Busy past the last pause: this album and the rest stay queued.
        let Some(finished) = finished else {
            music::requeue_adding_folder_albums(pool).await?;
            tracing::warn!(
                added,
                failed,
                "music library import: MusicBrainz stayed busy; the rest stay queued"
            );
            return Ok(format!(
                "Added {added} albums from their folders; {failed} failed. MusicBrainz stayed busy, so the rest are still queued: they're added at the next start, or with Add on Music > Library Import"
            ));
        };
        if finished
            .iter()
            .any(|outcome| outcome.id == first.id && outcome.status == "added")
        {
            added += 1;
        } else {
            failed += 1;
        }
        for outcome in &finished {
            music::finish_folder_album(
                pool,
                outcome.id,
                outcome.status,
                Some(&outcome.message),
                outcome.album_id,
            )
            .await?;
        }
    }
    tracing::info!(
        added,
        failed,
        "music library import: confirmed albums added"
    );
    Ok(match failed {
        0 => format!("Added {added} albums from their folders"),
        _ => format!(
            "Added {added} albums from their folders; {failed} failed (Music > Library Import says why)"
        ),
    })
}

/// The pauses before an album is tried again while MusicBrainz stays
/// busy or unreachable: about 55 minutes in all, past the busy spells
/// MusicBrainz has had (D242).
const BUSY_PAUSES: [Duration; 7] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
    Duration::from_secs(600),
    Duration::from_secs(900),
    Duration::from_secs(1200),
];

/// What adding one claim came to.
enum Added {
    Finished(Vec<Finished>),
    /// MusicBrainz was busy or unreachable before anything was written:
    /// the same claim can be tried again.
    Busy(MusicBrainzError),
}

/// Why an album of MusicBrainz's wasn't added.
enum Refusal {
    /// For good, with why.
    Reason(String),
    /// MusicBrainz was busy or unreachable (D242).
    Busy(MusicBrainzError),
}

impl From<String> for Refusal {
    fn from(reason: String) -> Self {
        Self::Reason(reason)
    }
}

/// `error` as a refusal: busy when MusicBrainz may answer later.
fn refusal_of(error: MusicBrainzError) -> Refusal {
    if error.is_transient() {
        Refusal::Busy(error)
    } else {
        Refusal::Reason(format!("MusicBrainz lookup failed: {error}"))
    }
}

/// The outside services an add may ask.
#[derive(Clone, Copy)]
struct Clients<'a> {
    musicbrainz: Option<&'a MusicBrainzClient>,
    covers: Option<&'a CoverArtClient>,
    /// Where the covers are kept.
    folders: &'a Folders,
}

/// How a claimed group ends.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Finished {
    id: i64,
    /// `added` or `failed`.
    status: &'static str,
    message: String,
    album_id: Option<i32>,
}

impl Finished {
    fn added(id: i64, message: String, album_id: i32) -> Self {
        Self {
            id,
            status: "added",
            message,
            album_id: Some(album_id),
        }
    }

    fn failed(id: i64, message: String, album_id: Option<i32>) -> Self {
        Self {
            id,
            status: "failed",
            message,
            album_id,
        }
    }
}

/// One file's place among copies of an album: lossless above lossy,
/// then the quality definitions' weight, then the bitrate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FileRank {
    pub lossless: bool,
    pub weight: i32,
    /// Kilobits a second.
    pub bitrate: i32,
}

/// Lidarr's lossless qualities.
const LOSSLESS: [MusicQuality; 8] = [
    MusicQuality::FLAC,
    MusicQuality::ALAC,
    MusicQuality::APE,
    MusicQuality::WAVPACK,
    MusicQuality::FLAC_24,
    MusicQuality::ALAC_24,
    MusicQuality::WAV,
    MusicQuality::DSD,
];

/// A file's rank by its quality, `weights` (quality id, the definitions'
/// weight; Lidarr's order for a quality they lack) and bitrate.
#[must_use]
pub fn file_rank(quality: &MusicQualityModel, bitrate: i32, weights: &[(i32, i32)]) -> FileRank {
    let id = quality.quality.id;
    let weight = weights
        .iter()
        .find(|(quality, _)| *quality == id)
        .map(|(_, weight)| *weight)
        .or_else(|| {
            MusicQuality::ALL
                .iter()
                .position(|known| known.id == id)
                .and_then(|place| i32::try_from(place).ok())
        })
        .unwrap_or(0);
    FileRank {
        lossless: LOSSLESS.iter().any(|lossless| lossless.id == id),
        weight,
        bitrate,
    }
}

/// The best of an album's copies, by index: the one whose worst file
/// ranks highest, then the one with more files; the first of equals.
#[must_use]
pub fn best_copy(copies: &[Vec<FileRank>]) -> usize {
    let key = |files: &Vec<FileRank>| (files.iter().min().copied(), files.len());
    let mut best = 0;
    for (at, copy) in copies.iter().enumerate().skip(1) {
        if key(copy) > key(&copies[best]) {
            best = at;
        }
    }
    best
}

/// The claimed groups' best copy, by their files' quality as read.
async fn pick_best(pool: &PgPool, set: &[MusicFolderAlbum]) -> Result<usize, sqlx::Error> {
    if set.len() < 2 {
        return Ok(0);
    }
    let weights: Vec<(i32, i32)> = music::music_quality_definitions(pool)
        .await?
        .into_iter()
        .map(|definition| (definition.quality, definition.weight))
        .collect();
    let files: Vec<Vec<String>> = set.iter().map(|row| row.files.clone()).collect();
    let copies = tokio::task::spawn_blocking(move || {
        files
            .iter()
            .map(|copy| {
                copy.iter()
                    .map(|path| {
                        let tag = audio_tag::read_audio_tag(Path::new(path));
                        file_rank(&tag.quality, tag.media_info.audio_bitrate, &weights)
                    })
                    .collect::<Vec<FileRank>>()
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    Ok(if copies.len() == set.len() {
        best_copy(&copies)
    } else {
        0
    })
}

/// The album a claim's files go into.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    album_id: i32,
    release_id: i32,
    artist_id: i32,
    /// `Artist - Album`, for the messages and plans.
    label: String,
    /// Its MusicBrainz release group; `None` for a local album.
    foreign_album_id: Option<String>,
    /// A local album's tracks by file; `None` to identify the files.
    tracks: Option<Vec<(String, i32)>>,
}

/// The metadata profile new artists get.
async fn everything_profile(pool: &PgPool, root: &MusicRootFolder) -> Result<i32, sqlx::Error> {
    named_profile(pool, root, EVERYTHING).await
}

/// The metadata profile named `name`, else the root folder's default.
async fn named_profile(
    pool: &PgPool,
    root: &MusicRootFolder,
    name: &str,
) -> Result<i32, sqlx::Error> {
    Ok(music::music_metadata_profiles(pool)
        .await?
        .into_iter()
        .find(|profile| profile.name == name)
        .map_or(root.settings.default_metadata_profile_id, |profile| {
            profile.id
        }))
}

/// The release group and title the row's candidates give the chosen
/// release (A's `AlbumCandidate`s, read by their API names).
fn chosen_candidate(candidates: &Value, chosen: &str) -> Option<(String, String)> {
    candidates
        .as_array()?
        .iter()
        .find(|candidate| candidate["foreignReleaseId"].as_str() == Some(chosen))
        .and_then(|candidate| {
            let album = candidate["foreignAlbumId"].as_str()?.to_owned();
            let title = candidate["title"].as_str().unwrap_or_default().to_owned();
            Some((album, title))
        })
}

/// The MusicBrainz album of `row`'s chosen release: the library's when
/// it is there, else added as Lidarr's `AddAlbum` adds one (its artist,
/// when new, monitoring only this album, with the Everything profile
/// and the root folder's quality profile and tags, its folder by the
/// naming settings under the root folder), monitored, the chosen release
/// its monitored one. `Err` with why it wasn't added.
async fn musicbrainz_album(
    pool: &PgPool,
    client: Option<&MusicBrainzClient>,
    row: &MusicFolderAlbum,
    root: &MusicRootFolder,
    metadata_profile_id: i32,
) -> Result<Result<Target, Refusal>, sqlx::Error> {
    let chosen = row.chosen.as_deref().unwrap_or_default();
    let Some((foreign_album_id, title)) = chosen_candidate(&row.candidates, chosen) else {
        return Ok(Err(
            "The chosen release is no longer among its candidates; look it up again"
                .to_owned()
                .into(),
        ));
    };
    if let Some(ids) = music::release_by_foreign_id(pool, chosen).await? {
        return Ok(Ok(target_of(
            pool,
            ids.album_id,
            ids.id,
            ids.artist_id,
            &foreign_album_id,
        )
        .await?));
    }
    if music::album_id_by_foreign(pool, &foreign_album_id)
        .await?
        .is_some()
    {
        return Ok(Err(format!(
            "{title} is in the library without this release; refresh it, then add the folder again"
        )
        .into()));
    }
    let Some(client) = client else {
        return Ok(Err(
            "Adding it needs MusicBrainz, whose client couldn't be set up"
                .to_owned()
                .into(),
        ));
    };
    let found = match music_artists::lookup_album(client, &foreign_album_id).await {
        Ok(found) => found,
        Err(AlbumAddError::Database(error)) => return Err(error),
        Err(AlbumAddError::NotFound) => {
            return Ok(Err(format!("MusicBrainz no longer has {title}").into()));
        }
        Err(
            AlbumAddError::MusicBrainz(error)
            | AlbumAddError::Artist(ArtistAddError::MusicBrainz(error)),
        ) => return Ok(Err(refusal_of(error))),
        Err(error) => return Ok(Err(error.to_string().into())),
    };
    let artist_foreign = found.artist.foreign_artist_id.clone();
    let artist_id = match music::artist_id_by_foreign(pool, &artist_foreign).await? {
        Some(id) => id,
        None => {
            // Various Artists credits most of MusicBrainz's compilations:
            // with the None profile its refresh keeps only the albums
            // added or with files, not every compilation there is.
            let metadata_profile_id = if VARIOUS_ARTIST_IDS.contains(&artist_foreign.as_str()) {
                named_profile(pool, root, NONE_PROFILE).await?
            } else {
                metadata_profile_id
            };
            let choices = ArtistAddChoices {
                folder: ArtistFolder::Root(root.path.clone()),
                monitored: true,
                monitor_new_items: "none".to_owned(),
                quality_profile_id: root.settings.default_quality_profile_id,
                metadata_profile_id,
                tags: root.settings.default_tags.clone(),
                // Lidarr's `AddAlbum` for a new artist: no other album
                // monitored, nothing searched.
                add_options: Some(json!({
                    "monitor": "none",
                    "albumsToMonitor": [foreign_album_id],
                    "searchForMissingAlbums": false,
                })),
            };
            let refresh = crate::command_queue::queued(command_names::REFRESH_ARTIST, Value::Null);
            match music_artists::add_artist(pool, client, &artist_foreign, &choices, refresh).await
            {
                Ok(id) => id,
                Err(ArtistAddError::Database(error)) => return Err(error),
                // Added meanwhile (or under a merged id).
                Err(ArtistAddError::Exists) => {
                    match music::artist_id_by_foreign(pool, &artist_foreign).await? {
                        Some(id) => id,
                        None => {
                            return Ok(Err(format!(
                                "{} is already in the library",
                                found.artist.name
                            )
                            .into()));
                        }
                    }
                }
                Err(ArtistAddError::MusicBrainz(error)) => return Ok(Err(refusal_of(error))),
                Err(error) => return Ok(Err(error.to_string().into())),
            }
        }
    };
    let Some(artist) = music::artist_views(pool, Some(artist_id)).await?.pop() else {
        return Ok(Err("Its artist is no longer in the library"
            .to_owned()
            .into()));
    };
    let album_id =
        music_artists::store_added_album(pool, &found, &artist, true, true, false).await?;
    let Some(ids) = music::release_by_foreign_id(pool, chosen).await? else {
        return Ok(Err(format!(
            "MusicBrainz no longer lists the chosen release of {title}"
        )
        .into()));
    };
    let mut transaction = pool.begin().await?;
    music::set_monitored_release(&mut transaction, ids.id).await?;
    transaction.commit().await?;
    Ok(Ok(target_of(
        pool,
        album_id,
        ids.id,
        artist_id,
        &foreign_album_id,
    )
    .await?))
}

async fn target_of(
    pool: &PgPool,
    album_id: i32,
    release_id: i32,
    artist_id: i32,
    foreign_album_id: &str,
) -> Result<Target, sqlx::Error> {
    let artist = music::artist_views(pool, Some(artist_id))
        .await?
        .pop()
        .map(|artist| artist.name)
        .unwrap_or_default();
    let title = music::album_views(
        pool,
        &music::AlbumSelection {
            album_ids: Some(vec![album_id]),
            ..music::AlbumSelection::default()
        },
    )
    .await?
    .pop()
    .map(|album| album.title)
    .unwrap_or_default();
    Ok(Target {
        album_id,
        release_id,
        artist_id,
        label: format!("{artist} - {title}"),
        foreign_album_id: Some(foreign_album_id.to_owned()),
        tracks: None,
    })
}

/// A file of the best copy whose track has a library file now, by where
/// the file was.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Placed {
    path: String,
    track_id: i32,
}

/// What importing a claim's best copy did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Imported {
    /// The imported files' new paths.
    moved: Vec<PathBuf>,
    /// The imported files, with their tracks.
    imported: Vec<Placed>,
    /// Files left where they are: the library has their tracks.
    kept: Vec<Placed>,
    /// `file: why` for the files not imported.
    problems: Vec<String>,
    /// Dry run mode planned the imports instead.
    planned: bool,
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The release the album's files are on, when it isn't `chosen`: the
/// files go where the library's are.
fn release_with_files(facts: &music::AlbumImportFacts, chosen: i32) -> i32 {
    let mut releases = facts
        .tracks
        .iter()
        .filter(|(_, _, file)| file.is_some())
        .map(|(_, release, _)| *release);
    match releases.next() {
        Some(first) if first != chosen && releases.all(|release| release == first) => first,
        _ => chosen,
    }
}

/// Lidarr's manual import with the album and release named: the files
/// identified against the release, each file mapped to a track taken as
/// the user's match (approved however close), as `ManualImport` builds
/// its decisions.
async fn identified_decisions(
    pool: &PgPool,
    target: &Target,
    release_id: i32,
    files: &[String],
) -> Result<Vec<MusicImportDecision>, sqlx::Error> {
    let request = MusicImportRequest {
        overrides: IdentificationOverrides {
            artist_id: Some(target.artist_id),
            album_id: Some(target.album_id),
            release_id: Some(release_id),
        },
        identification: IdentificationConfig {
            single_release: true,
            include_existing: false,
        },
        new_download: true,
        ..MusicImportRequest::default()
    };
    use chrono::Datelike;
    let settings = crate::music_import::music_import_download::import_settings(pool).await?;
    let paths = files.iter().map(PathBuf::from).collect();
    let decisions = music_import_decision::music_import_decisions(
        pool,
        paths,
        &request,
        &settings,
        chrono::Local::now().year(),
    )
    .await?;
    Ok(decisions
        .into_iter()
        .map(|mut decision| {
            if decision.album_id == Some(target.album_id)
                && decision.release_id == Some(release_id)
                && !decision.track_ids.is_empty()
            {
                decision.rejections.clear();
            }
            decision
        })
        .collect())
}

/// A local album's decisions: each file with the track made from it.
/// A file that can't be read is a problem.
async fn given_decisions(
    target: &Target,
    tracks: &[(String, i32)],
) -> (Vec<MusicImportDecision>, Vec<String>) {
    let paths: Vec<String> = tracks.iter().map(|(path, _)| path.clone()).collect();
    let read = tokio::task::spawn_blocking(move || {
        paths
            .iter()
            .map(|path| music_import_decision::read_music_file(Path::new(path)))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    let mut decisions = Vec::new();
    let mut problems = Vec::new();
    let mut read = read.into_iter();
    for (path, track) in tracks {
        match read.next().flatten() {
            Some(file) => decisions.push(MusicImportDecision {
                file,
                artist_id: Some(target.artist_id),
                album_id: Some(target.album_id),
                release_id: Some(target.release_id),
                track_ids: vec![*track],
                distance: None,
                rejections: Vec::new(),
            }),
            None => problems.push(format!("{}: it can't be read", file_name(path))),
        }
    }
    (decisions, problems)
}

/// The tracks of the album that have a file.
async fn filled_tracks(pool: &PgPool, album_id: i32) -> Result<Vec<i32>, sqlx::Error> {
    Ok(music::album_import_facts(pool, album_id)
        .await?
        .map(|facts| {
            facts
                .tracks
                .iter()
                .filter(|(_, _, file)| file.is_some())
                .map(|(track, _, _)| *track)
                .collect()
        })
        .unwrap_or_default())
}

/// Imports `files` into the target, moved and renamed by the naming
/// settings. A file whose track already has one is left where it is;
/// so is one the import turned down whose track got a file from another;
/// the rest turned down are problems.
async fn import_files(
    pool: &PgPool,
    folders: &Folders,
    target: &Target,
    files: &[String],
) -> Result<Imported, sqlx::Error> {
    let mut imported = Imported::default();
    let Some(facts) = music::album_import_facts(pool, target.album_id).await? else {
        imported
            .problems
            .push("The album is no longer in the library".to_owned());
        return Ok(imported);
    };
    let release_id = release_with_files(&facts, target.release_id);
    let decisions = match &target.tracks {
        Some(tracks) => {
            let (decisions, problems) = given_decisions(target, tracks).await;
            imported.problems.extend(problems);
            decisions
        }
        None => identified_decisions(pool, target, release_id, files).await?,
    };
    let filled = filled_tracks(pool, target.album_id).await?;
    let (there, to_import): (Vec<MusicImportDecision>, Vec<MusicImportDecision>) =
        decisions.into_iter().partition(|decision| {
            decision
                .track_ids
                .iter()
                .any(|track| filled.contains(track))
        });
    imported
        .kept
        .extend(there.into_iter().filter_map(|decision| {
            let track_id = decision
                .track_ids
                .iter()
                .copied()
                .find(|track| filled.contains(track))?;
            Some(Placed {
                path: decision.file.path,
                track_id,
            })
        }));
    let options = ImportOptions {
        replace_existing: false,
        download: None,
        mode: Mode::Move,
        folder: None,
        cut_tracks: &[],
        always_rename: true,
        folders,
    };
    let results = music_import_approved::import_approved_tracks(pool, to_import, &options).await?;
    let filled = filled_tracks(pool, target.album_id).await?;
    let mut file_ids = Vec::new();
    for result in results {
        if result.result_type() == MusicImportResultType::Imported {
            file_ids.extend(result.track_file_id);
            if let Some(track_id) = result.decision.track_ids.first().copied() {
                imported.imported.push(Placed {
                    path: result.decision.file.path,
                    track_id,
                });
            }
            continue;
        }
        let decision = &result.decision;
        if result
            .errors
            .iter()
            .any(|error| error.starts_with(crate::dry_run::NOT_DONE))
        {
            imported.planned = true;
        }
        let all_filled = decision
            .track_ids
            .iter()
            .all(|track| filled.contains(track));
        if let Some(track_id) = decision.track_ids.first().copied()
            && all_filled
            && !imported.planned
        {
            imported.kept.push(Placed {
                path: decision.file.path.clone(),
                track_id,
            });
        } else {
            imported.problems.push(format!(
                "{}: {}",
                file_name(&decision.file.path),
                result.errors.join("; ")
            ));
        }
    }
    if !file_ids.is_empty() {
        imported.moved = music::track_files(pool, &music::TrackFileSelection::Ids(file_ids))
            .await?
            .into_iter()
            .map(|file| PathBuf::from(file.path))
            .collect();
    }
    Ok(imported)
}

/// Writes every file of the album's tags whatever the tag-writing
/// setting says, with the cover embedded.
async fn tag_album(pool: &PgPool, folders: &Folders, album_id: i32) -> Result<(), sqlx::Error> {
    let settings = TagSettings {
        embed_cover: true,
        ..track_retag::tag_settings(pool).await?
    };
    let files =
        music::track_files(pool, &music::TrackFileSelection::Albums(vec![album_id])).await?;
    for file in &files {
        track_retag::write_tags(pool, folders, file, true, true, settings).await?;
    }
    Ok(())
}

/// The album's folder under the artist's, from where its files went: as
/// deep as the standard track format's folders (Library Import always
/// renames). `None` when the files go straight into the artist's folder
/// (a format without a folder): the album then has no folder of its own
/// to fill.
fn album_folder(
    artist_path: &Path,
    moved: &[PathBuf],
    config: &MusicNamingConfig,
) -> Option<PathBuf> {
    let depth = config.standard_track_format.matches(['/', '\\']).count();
    if depth == 0 {
        return None;
    }
    let relative = moved.first()?.strip_prefix(artist_path).ok()?;
    let parts: Vec<_> = relative.components().collect();
    (parts.len() > depth).then(|| {
        parts[..depth]
            .iter()
            .fold(artist_path.to_path_buf(), |path, part| path.join(part))
    })
}

/// The best copy's folder's other files moved to the album's new folder
/// (unless another album's audio is still in it, whose files they may
/// be), then a `cover.jpg` left there. Then the old folder and its disc
/// folders, and their containers, removed once only files that don't go
/// are left.
async fn finish_folders(
    pool: &PgPool,
    folders: &Folders,
    target: &Target,
    best: &MusicFolderAlbum,
    set: &[MusicFolderAlbum],
    moved: &[PathBuf],
) -> Result<(), sqlx::Error> {
    let Some(artist) = music::artist_views(pool, Some(target.artist_id))
        .await?
        .pop()
    else {
        return Ok(());
    };
    let config = music::music_naming_config(pool).await?;
    let old = PathBuf::from(&best.folder);
    let discs = folder_files::disc_folders(&old, &best.files);
    if let Some(new) = album_folder(Path::new(&artist.path), moved, &config)
        && new != old
    {
        let claimed: Vec<PathBuf> = set
            .iter()
            .flat_map(|row| row.files.iter().map(PathBuf::from))
            .collect();
        let (from, to) = (old.clone(), new.clone());
        let listed = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
            let files: Vec<folder_files::ListedFile> = folder_files::list_folder(&from)?
                .into_iter()
                .filter(|file| !from.join(&file.relative).starts_with(&to))
                .collect();
            let taken: Vec<String> = match folder_files::list_folder(&to) {
                Ok(listed) => listed
                    .into_iter()
                    .map(|file| file.relative.to_string_lossy().into_owned())
                    .collect(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(error) => return Err(error),
            };
            Ok((files, taken))
        })
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)));
        if let Err(error) = &listed {
            tracing::warn!(from = %old.display(), to = %new.display(), %error, "music library import: a folder can't be read whole; the album's other files stay");
        }
        if let Ok((files, taken)) = listed {
            let others = files.iter().any(|file| {
                folder_files::fate_of(&file.relative.to_string_lossy())
                    == folder_files::FileFate::Audio
                    && !claimed.contains(&old.join(&file.relative))
            });
            if others {
                tracing::info!(folder = %old.display(), "music library import: another album's files are there; its other files stay");
            } else {
                let plan = folder_files::carry_plan(&files, &discs, &taken);
                folder_files::carry_files(pool, &target.label, &old, &new, &plan).await;
            }
        }
        album_cover::leave_folder_cover(pool, folders, &target.label, &new, target.album_id).await;
    }
    let kept = KeptFolders::of_library(pool).await?;
    let mut starts: Vec<PathBuf> = discs.iter().map(|disc| old.join(disc)).collect();
    starts.sort_by_key(|folder| std::cmp::Reverse(folder.components().count()));
    starts.push(old);
    for start in starts {
        folder_files::remove_if_spent(pool, &start, &kept).await;
    }
    Ok(())
}

/// Bytes of each file still on disk, as leftovers of `album_id`, each
/// copying its track's library file.
async fn leftovers(files: Vec<Placed>, album_id: i32, reason: &str) -> Vec<NewMusicLeftover> {
    let reason = reason.to_owned();
    tokio::task::spawn_blocking(move || {
        files
            .into_iter()
            .filter_map(|file| {
                let metadata = std::fs::metadata(&file.path)
                    .ok()
                    .filter(std::fs::Metadata::is_file)?;
                Some(NewMusicLeftover {
                    size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
                    path: file.path,
                    album_id: Some(album_id),
                    track_id: file.track_id,
                    reason: reason.clone(),
                })
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// A copy's audio file as copies are told apart: its tags as
/// identification reads them, and its disc folder's place.
#[derive(Debug, Clone, PartialEq)]
struct CopyFile {
    track: LocalTrack,
    folder_disc: Option<u32>,
}

/// Blocking: the row's files as [`CopyFile`]s.
fn read_copy(row: &MusicFolderAlbum) -> Vec<CopyFile> {
    let folder = Path::new(&row.folder);
    let discs = local_album::disc_order(&folder_files::disc_folders(folder, &row.files));
    folder_walk::read_tracks(&row.files)
        .into_iter()
        .map(|track| {
            let folder_disc = Path::new(&track.path)
                .strip_prefix(folder)
                .ok()
                .and_then(Path::parent)
                .and_then(|relative| discs.iter().find(|(disc, _)| disc == relative))
                .map(|(_, place)| *place);
            CopyFile { track, folder_disc }
        })
        .collect()
}

/// Whether both say the same.
fn both_same<T: PartialEq>(one: Option<T>, other: Option<T>) -> bool {
    one.is_some() && one == other
}

/// Whether both say something, and not the same.
fn differ<T: PartialEq>(one: Option<T>, other: Option<T>) -> bool {
    matches!((one, other), (Some(one), Some(other)) if one != other)
}

/// Whether `other`, a file of another copy, holds the same track as
/// `kept`, a file of the best copy: the same number (on the same disc),
/// the same title, or the same name but for its extension, with nothing
/// either says differing (the number, disc or title in the tags, or the
/// disc folder). Stricter than the walk's split: a file taken for the
/// wrong track could be removed as a copy of one the library has.
fn same_track_as(kept: &CopyFile, other: &CopyFile) -> bool {
    let number = |info: &FileTrackInfo| {
        info.track_numbers
            .first()
            .copied()
            .filter(|number| *number > 0)
    };
    let disc = |info: &FileTrackInfo| Some(info.disc_number).filter(|disc| *disc > 0);
    let title = |info: &FileTrackInfo| {
        info.title
            .as_deref()
            .map(|title| title.trim().to_lowercase())
            .filter(|title| !title.is_empty())
    };
    let stem = |file: &CopyFile| {
        Path::new(&file.track.path)
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase())
    };
    let (one, two) = (&kept.track.info, &other.track.info);
    if differ(number(one), number(two))
        || differ(disc(one), disc(two))
        || differ(title(one), title(two))
        || differ(kept.folder_disc, other.folder_disc)
    {
        return false;
    }
    both_same(number(one), number(two))
        || both_same(title(one), title(two))
        || both_same(stem(kept), stem(other))
}

/// The files of `copy` that hold a track of `placed` (the best copy's
/// files whose tracks the library now has, read as `best`), each with
/// that track. A file like none of them, or like files of different
/// tracks, isn't one.
fn copies_of_placed(best: &[CopyFile], placed: &[Placed], copy: &[CopyFile]) -> Vec<Placed> {
    let held: Vec<(&CopyFile, i32)> = best
        .iter()
        .filter_map(|file| {
            let track_id = placed
                .iter()
                .find(|placed| placed.path == file.track.path)?
                .track_id;
            Some((file, track_id))
        })
        .collect();
    copy.iter()
        .filter_map(|file| {
            let mut tracks = held
                .iter()
                .filter(|(kept, _)| same_track_as(kept, file))
                .map(|(_, track_id)| *track_id);
            let track_id = tracks.next()?;
            tracks.all(|other| other == track_id).then(|| Placed {
                path: file.track.path.clone(),
                track_id,
            })
        })
        .collect()
}

/// `a.flac: why; b.flac: why`, the first few, then how many more.
fn problems_text(problems: &[String]) -> String {
    let mut text = problems
        .iter()
        .take(NAMED_PROBLEMS)
        .cloned()
        .collect::<Vec<_>>()
        .join("; ");
    if problems.len() > NAMED_PROBLEMS {
        text.push_str(&format!("; and {} more", problems.len() - NAMED_PROBLEMS));
    }
    text
}

/// Adds one claim: the album, the best copy's import, its folder's
/// files, the other copies listed. How each group ends.
async fn add_set(
    pool: &PgPool,
    clients: Clients<'_>,
    set: &[MusicFolderAlbum],
) -> Result<Added, sqlx::Error> {
    let all_failed = |message: String, album_id: Option<i32>| -> Vec<Finished> {
        set.iter()
            .map(|row| Finished::failed(row.id, message.clone(), album_id))
            .collect()
    };
    let Some(root) = music::music_root_folder(pool, set[0].root_folder_id).await? else {
        return Ok(Added::Finished(all_failed(
            "Its music root folder is gone".to_owned(),
            None,
        )));
    };
    let best_at = pick_best(pool, set).await?;
    let best = &set[best_at];
    let metadata_profile_id = everything_profile(pool, &root).await?;
    let target = if best.chosen.as_deref() == Some(LOCAL) {
        match local_album::add_local_album(pool, best, &best.files, &root, metadata_profile_id)
            .await?
        {
            Ok(added) => Target {
                album_id: added.stored.album_id,
                release_id: added.stored.release_id,
                artist_id: added.stored.artist_id,
                label: format!("{} - {}", added.artist_name, added.title),
                foreign_album_id: None,
                tracks: Some(added.tracks),
            },
            Err(message) => return Ok(Added::Finished(all_failed(message, None))),
        }
    } else {
        match musicbrainz_album(pool, clients.musicbrainz, best, &root, metadata_profile_id).await?
        {
            Ok(target) => target,
            Err(Refusal::Reason(message)) => return Ok(Added::Finished(all_failed(message, None))),
            Err(Refusal::Busy(error)) => return Ok(Added::Busy(error)),
        }
    };

    // One album at a time on the disk: downloads' imports, renames and
    // moves wait between albums, not for the whole run.
    let disk = commands::DISK_ACCESS.lock().await;
    let folder = PathBuf::from(&best.folder);
    let discs = folder_files::disc_folders(&folder, &best.files);
    let front = {
        let folder = folder.clone();
        tokio::task::spawn_blocking(move || {
            let files = folder_files::list_folder(&folder).unwrap_or_else(|error| {
                tracing::warn!(folder = %folder.display(), %error, "music library import: folder can't be read whole; no front image taken from it");
                Vec::new()
            });
            folder_files::front_image(&files, &discs).map(|relative| folder.join(relative))
        })
        .await
        .ok()
        .flatten()
    };
    album_cover::keep_album_cover(
        pool,
        clients.folders,
        target.album_id,
        target.foreign_album_id.as_deref(),
        clients.covers,
        front.as_deref(),
    )
    .await?;
    // The copies as they are before the best one's files move: which of
    // the others' files hold its tracks is read from them.
    let copies: Vec<Vec<CopyFile>> = if set.len() > 1 && !crate::dry_run::active() {
        let rows = set.to_vec();
        tokio::task::spawn_blocking(move || rows.iter().map(read_copy).collect::<Vec<_>>())
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let imported = import_files(pool, clients.folders, &target, &best.files).await?;
    if !imported.moved.is_empty() {
        tag_album(pool, clients.folders, target.album_id).await?;
        finish_folders(pool, clients.folders, &target, best, set, &imported.moved).await?;
    }
    let done = !imported.moved.is_empty() || !imported.kept.is_empty();
    let mut listed = Vec::new();
    // By copy: how many of its files were listed.
    let mut copies_listed = vec![0; set.len()];
    if done && !crate::dry_run::active() {
        listed.extend(leftovers(imported.kept.clone(), target.album_id, ALREADY_THERE).await);
        // Another copy's file is listed only as a copy of a track the
        // library now has from the best copy: a track the best copy
        // lacks keeps the only file there is of it, unlisted.
        let placed: Vec<Placed> = imported
            .imported
            .iter()
            .chain(&imported.kept)
            .cloned()
            .collect();
        let best_files = copies.get(best_at).map_or(&[][..], Vec::as_slice);
        for (at, copy) in copies.iter().enumerate() {
            if at == best_at {
                continue;
            }
            let found = leftovers(
                copies_of_placed(best_files, &placed, copy),
                target.album_id,
                BETTER_COPY,
            )
            .await;
            if let Some(count) = copies_listed.get_mut(at) {
                *count = found.len();
            }
            listed.extend(found);
        }
        music::add_music_leftovers(pool, &listed).await?;
    }
    drop(disk);

    tracing::info!(
        album_id = target.album_id,
        album = %target.label,
        moved = imported.moved.len(),
        kept = imported.kept.len(),
        problems = imported.problems.len(),
        copies = set.len() - 1,
        listed = listed.len(),
        "music library import: album added"
    );
    let album_id = Some(target.album_id);
    if imported.planned {
        return Ok(Added::Finished(all_failed(
            format!(
                "Added {}; dry run: its files weren't moved (System > Dry Run lists what would be)",
                target.label
            ),
            album_id,
        )));
    }
    if !done {
        return Ok(Added::Finished(all_failed(
            format!(
                "Added {}, but none of its files were imported: {}",
                target.label,
                problems_text(&imported.problems)
            ),
            album_id,
        )));
    }
    let mut message = format!(
        "Added as {}: {} file(s) moved",
        target.label,
        imported.moved.len()
    );
    if !imported.kept.is_empty() {
        message.push_str(&format!(
            "; {} left where they were, on Activity > Cleanup: the library already has those tracks",
            imported.kept.len()
        ));
    }
    if !imported.problems.is_empty() {
        message.push_str(&format!(
            "; not imported: {}",
            problems_text(&imported.problems)
        ));
    }
    Ok(Added::Finished(set
        .iter()
        .enumerate()
        .map(|(at, row)| {
            if at == best_at {
                Finished::added(row.id, message.clone(), target.album_id)
            } else {
                let listed = copies_listed.get(at).copied().unwrap_or(0);
                let message = if listed == row.files.len() {
                    format!(
                        "A better copy was added as {}; this copy's {} file(s) stay where they are, on Activity > Cleanup",
                        target.label,
                        row.files.len()
                    )
                } else {
                    format!(
                        "A better copy was added as {}; this copy's {} file(s) stay where they are, {listed} of them on Activity > Cleanup; the library has no other copy of the rest",
                        target.label,
                        row.files.len()
                    )
                };
                Finished::added(row.id, message, target.album_id)
            }
        })
        .collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank(lossless: bool, weight: i32, bitrate: i32) -> FileRank {
        FileRank {
            lossless,
            weight,
            bitrate,
        }
    }

    #[test]
    fn copies_rank_lossless_then_weight_then_bitrate() {
        let quality = |quality: MusicQuality| MusicQualityModel {
            quality,
            ..MusicQualityModel::default()
        };
        let weights = [(MusicQuality::FLAC.id, 31), (MusicQuality::MP3_320.id, 18)];
        let flac = file_rank(&quality(MusicQuality::FLAC), 900, &weights);
        let mp3 = file_rank(&quality(MusicQuality::MP3_320), 320, &weights);
        let unknown = file_rank(&quality(MusicQuality::UNKNOWN), 160, &weights);
        assert!(flac.lossless && !mp3.lossless, "{flac:?} {mp3:?}");
        assert!(flac > mp3 && mp3 > unknown, "{flac:?} {mp3:?} {unknown:?}");
        assert_eq!(
            file_rank(&quality(MusicQuality::WAV), 1411, &[]).weight,
            37,
            "Lidarr's order without definitions"
        );
        assert_eq!(
            best_copy(&[vec![unknown, unknown], vec![flac, flac]]),
            1,
            "the FLAC copy over an Opus one Lidarr can't name"
        );
        assert_eq!(
            best_copy(&[vec![flac, mp3], vec![mp3, mp3, mp3]]),
            1,
            "by the worst file, then more files"
        );
        assert_eq!(
            best_copy(&[vec![rank(false, 18, 320)], vec![rank(false, 18, 256)]]),
            0,
            "the higher bitrate"
        );
        assert_eq!(
            best_copy(&[vec![flac], vec![flac]]),
            0,
            "the first of equals"
        );
    }

    #[test]
    fn the_album_folder_is_as_deep_as_the_track_formats_folders() {
        let config = MusicNamingConfig::default();
        let artist = Path::new("/music/Band");
        let moved = [PathBuf::from(
            "/music/Band/First (2001)/CD 01/Band - First - 01 - One.flac",
        )];
        assert_eq!(
            album_folder(artist, &moved, &config),
            Some(PathBuf::from("/music/Band/First (2001)")),
            "above its disc folders"
        );
        let flat = MusicNamingConfig {
            standard_track_format: "{track:00} {Track Title}".to_owned(),
            ..MusicNamingConfig::default()
        };
        assert_eq!(
            album_folder(artist, &[PathBuf::from("/music/Band/01 One.flac")], &flat),
            None,
            "a format without a folder: straight into the artist's folder"
        );
    }

    #[test]
    fn the_chosen_release_names_its_album() {
        let candidates = json!([
            {"foreignReleaseId": "r1", "foreignAlbumId": "g1", "title": "First"},
            {"foreignReleaseId": "r2", "foreignAlbumId": "g2", "title": "Second"},
        ]);
        assert_eq!(
            chosen_candidate(&candidates, "r2"),
            Some(("g2".to_owned(), "Second".to_owned()))
        );
        assert_eq!(chosen_candidate(&candidates, "r3"), None);
    }

    #[test]
    fn problems_name_a_few_then_count() {
        let problems: Vec<String> = (1..=7).map(|n| format!("{n}.flac: no")).collect();
        assert_eq!(
            problems_text(&problems),
            "1.flac: no; 2.flac: no; 3.flac: no; 4.flac: no; 5.flac: no; and 2 more"
        );
    }

    fn copy_file(
        path: &str,
        number: i32,
        title: Option<&str>,
        folder_disc: Option<u32>,
    ) -> CopyFile {
        CopyFile {
            track: LocalTrack {
                path: path.to_owned(),
                info: FileTrackInfo {
                    title: title.map(str::to_owned),
                    track_numbers: if number > 0 { vec![number] } else { Vec::new() },
                    ..FileTrackInfo::default()
                },
                acoust_id_results: None,
            },
            folder_disc,
        }
    }

    fn placed(path: &str, track_id: i32) -> Placed {
        Placed {
            path: path.to_owned(),
            track_id,
        }
    }

    #[test]
    fn another_copys_file_is_listed_only_for_a_track_the_library_has() {
        let best = [
            copy_file("/m/A/FLAC/01.flac", 1, Some("One"), Some(1)),
            copy_file("/m/A/FLAC/02.flac", 2, Some("Two"), Some(1)),
        ];
        // Track 2's file wasn't imported; track 3 isn't in the best copy.
        let in_library = [placed("/m/A/FLAC/01.flac", 11)];
        let opus = [
            copy_file("/m/A/Opus/01.opus", 1, Some("One"), Some(1)),
            copy_file("/m/A/Opus/02.opus", 2, Some("Two"), Some(1)),
            copy_file("/m/A/Opus/03.opus", 3, Some("Three"), Some(1)),
        ];
        assert_eq!(
            copies_of_placed(&best, &in_library, &opus),
            [placed("/m/A/Opus/01.opus", 11)],
            "only the copy of the track the library has"
        );
        let untagged = [
            copy_file("/m/A/Opus/01.opus", 0, None, Some(1)),
            copy_file("/m/A/Opus/Intro.opus", 0, None, Some(1)),
        ];
        assert_eq!(
            copies_of_placed(&best, &in_library, &untagged),
            [placed("/m/A/Opus/01.opus", 11)],
            "an untagged file by its name but for the extension"
        );
        let retitled = [copy_file("/m/A/Opus/01.opus", 1, Some("Intro"), Some(1))];
        assert!(
            copies_of_placed(&best, &in_library, &retitled).is_empty(),
            "the same number with another title is another track"
        );
        let second_disc = [copy_file("/m/A/Opus/CD2/01.opus", 1, Some("One"), Some(2))];
        assert!(
            copies_of_placed(&best, &in_library, &second_disc).is_empty(),
            "the same number in another disc folder is another track"
        );
    }
}

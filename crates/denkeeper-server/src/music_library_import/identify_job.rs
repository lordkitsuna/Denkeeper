//! `IdentifyMusicFolders` (D196, 22h): a music root folder's folders no
//! artist has, listed for Music > Library Import, then identified one
//! after another (a few files' tags read, MusicBrainz asked under its
//! client's pace), each folder's candidates written as it goes. The page
//! shows them as they come, and a restart goes on from the folders still
//! pending. Nothing is added here.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use denkeeper_db::commands::{self, Command, CommandError, HandlerResult, NewCommand, Registry};
use denkeeper_db::music::{self, FolderIdentification, FoundFolder};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_metadata::musicbrainz::mb_client::{MusicBrainzClient, MusicBrainzError};
use serde_json::{Value, json};

use crate::disk;
use crate::import::media_files;
use crate::music_import::audio_tag::{self, AudioTag};
use crate::music_library_import::folder_identity::{
    self, ArtistHit, Basis, FolderCandidate, FolderIdentity, Verdict,
};

/// The command's name; its body is `{"rootFolderId": <id>}`.
pub const COMMAND: &str = "IdentifyMusicFolders";

/// How long listing the root folder may take before it counts as
/// unreadable.
const LISTING_LIMIT: Duration = Duration::from_secs(120);

/// Why a various artists folder waits for the user.
const VARIOUS: &str = "Various artists: pick the artist, search for one, or leave the folder out";

/// Why identifying a root folder stopped.
#[derive(Debug, thiserror::Error)]
pub enum IdentifyError {
    #[error("the music root folder {0} can't be read")]
    Unreadable(String),
    #[error("MusicBrainz's client couldn't be set up, so the folders can't be identified")]
    NoMusicBrainz,
    #[error("MusicBrainz failed: {0}")]
    MusicBrainz(MusicBrainzError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

#[must_use]
pub fn command_body(root_folder_id: i32) -> Value {
    json!({ "rootFolderId": root_folder_id })
}

/// `IdentifyMusicFolders` for the root folder, to queue.
#[must_use]
pub fn queued(root_folder_id: i32) -> NewCommand {
    crate::movie_collections::queued(COMMAND, command_body(root_folder_id))
}

/// Registers `IdentifyMusicFolders`: long running, so exclusive commands
/// wait.
pub fn register(
    registry: &mut Registry,
    pool: PgPool,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
) {
    let flags = commands::CommandFlags {
        is_long_running: true,
        ..commands::CommandFlags::default()
    };
    registry.register(COMMAND, flags, move |command| {
        let pool = pool.clone();
        let musicbrainz = musicbrainz.clone();
        async move { handle(&pool, musicbrainz.as_deref(), &command).await }
    });
}

async fn handle(
    pool: &PgPool,
    client: Option<&MusicBrainzClient>,
    command: &Command,
) -> HandlerResult {
    let root_folder_id = command.body["rootFolderId"]
        .as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .ok_or_else(|| CommandError::new(format!("{COMMAND} needs a rootFolderId")))?;
    let summary = identify_root(pool, client, root_folder_id)
        .await
        .map_err(|error| CommandError::new(format!("Identifying the folders stopped: {error}")))?;
    Ok(Some(summary))
}

/// Queues the identification again for root folders with folders still
/// pending: at start, for those a stop interrupted. How many.
///
/// # Errors
/// The database's.
pub async fn resume(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let roots = music::music_roots_identifying(pool).await?;
    for root_folder_id in &roots {
        commands::push(pool, &queued(*root_folder_id)).await?;
    }
    Ok(roots.len())
}

/// Lists the root folder's folders no artist has (new ones pending, the
/// user's choices kept) and identifies those pending, one after another.
/// A summary for the command's message.
///
/// # Errors
/// The root folder unreadable, MusicBrainz missing or failing (the
/// folder it was on says so, and the rest stay pending for the next
/// try), or the database's.
pub async fn identify_root(
    pool: &PgPool,
    client: Option<&MusicBrainzClient>,
    root_folder_id: i32,
) -> Result<String, IdentifyError> {
    let Some(root) = music::music_root_folder(pool, root_folder_id).await? else {
        return Ok(format!(
            "Music root folder {root_folder_id} is gone; nothing to identify"
        ));
    };
    let artist_paths = music::artist_paths(pool).await?;
    let details =
        disk::folder_details_within(root.path.clone(), artist_paths, Some(LISTING_LIMIT)).await;
    if !details.accessible {
        return Err(IdentifyError::Unreadable(root.path));
    }
    let found: Vec<FoundFolder> = details
        .unmapped
        .iter()
        .map(|name| FoundFolder {
            name: name.clone(),
            path: disk::clean_path(&format!("{}/{name}", root.path)),
        })
        .collect();
    let pending = music::sync_music_folders(pool, root_folder_id, &found).await?;
    tracing::info!(root = %root.path, folders = found.len(), pending, "music library import: folders listed");
    let Some(client) = client else {
        return Err(IdentifyError::NoMusicBrainz);
    };
    let library: HashSet<String> = music::artist_views(pool, None)
        .await?
        .into_iter()
        .map(|artist| artist.foreign_artist_id)
        .collect();
    let mut seen = HashSet::new();
    let mut identified = 0;
    while let Some(folder) = music::next_pending_folder(pool, root_folder_id).await? {
        // Written once already yet still pending: never loop on it.
        if !seen.insert(folder.id) {
            break;
        }
        match identify_folder(client, &folder.path, &folder.name, &library).await {
            Ok(found) => {
                music::write_folder_identification(pool, folder.id, &found).await?;
                identified += 1;
            }
            Err(error) => {
                let failed = FolderIdentification {
                    status: "error".to_owned(),
                    basis: None,
                    term: None,
                    candidates: Value::Array(Vec::new()),
                    chosen: None,
                    message: Some(format!(
                        "MusicBrainz failed ({error}); identifying again tries it once more"
                    )),
                };
                music::write_folder_identification(pool, folder.id, &failed).await?;
                return Err(IdentifyError::MusicBrainz(error));
            }
        }
    }
    tracing::info!(root = %root.path, identified, "music library import: folders identified");
    Ok(format!(
        "Identified {identified} folders of {}; Music > Library Import shows them",
        root.path
    ))
}

/// Identifies one folder (`name` under its root, at `path`): its files'
/// tags, then MusicBrainz, the candidates ranked and the best proposed.
/// `library` holds the MusicBrainz ids of the artists in the library.
///
/// # Errors
/// MusicBrainz's, besides not knowing an id.
pub async fn identify_folder(
    client: &MusicBrainzClient,
    path: &str,
    name: &str,
    library: &HashSet<String>,
) -> Result<FolderIdentification, MusicBrainzError> {
    let tags = sample_tags(path).await;
    let (basis, term, candidates, note) = match folder_identity::folder_identity(name, &tags) {
        FolderIdentity::Various { basis } => {
            return Ok(FolderIdentification {
                status: Verdict::Unmatched.as_str().to_owned(),
                basis: Some(basis.as_str().to_owned()),
                term: None,
                candidates: Value::Array(Vec::new()),
                chosen: None,
                message: Some(VARIOUS.to_owned()),
            });
        }
        FolderIdentity::Id { id, name: tagged } => {
            let looked_up = client.artist(&id).await;
            match looked_up {
                Ok(artist) => {
                    let hit = ArtistHit::from_artist(&denkeeper_metadata::map_artist(&artist));
                    let mut candidates = folder_identity::rank_candidates(
                        &hit.name,
                        std::slice::from_ref(&hit),
                        library,
                    );
                    for candidate in &mut candidates {
                        candidate.exact = true;
                    }
                    (Basis::TagId, id, candidates, None)
                }
                Err(MusicBrainzError::NotFound(_)) => {
                    let (term, basis) = match tagged {
                        Some(tagged) => (tagged, Basis::Tags),
                        None => (folder_identity::folder_search_name(name), Basis::Folder),
                    };
                    let candidates = search(client, &term, library).await?;
                    (
                        basis,
                        term,
                        candidates,
                        Some(
                            "MusicBrainz no longer knows the artist id in the tags; found by name",
                        ),
                    )
                }
                Err(error) => return Err(error),
            }
        }
        FolderIdentity::Name { name: term, basis } => {
            let candidates = search(client, &term, library).await?;
            (basis, term, candidates, None)
        }
    };
    let proposal = folder_identity::propose(basis, &candidates);
    Ok(FolderIdentification {
        status: proposal.verdict.as_str().to_owned(),
        basis: Some(basis.as_str().to_owned()),
        term: Some(term),
        candidates: folder_identity::candidates_value(&candidates),
        chosen: proposal.chosen,
        message: proposal.message.or_else(|| note.map(str::to_owned)),
    })
}

/// MusicBrainz's artists for `term`, ranked.
async fn search(
    client: &MusicBrainzClient,
    term: &str,
    library: &HashSet<String>,
) -> Result<Vec<FolderCandidate>, MusicBrainzError> {
    let found = denkeeper_metadata::search_artists(client, term).await?;
    let hits: Vec<ArtistHit> = found.iter().map(ArtistHit::from_artist).collect();
    Ok(folder_identity::rank_candidates(term, &hits, library))
}

/// The tags of up to [`folder_identity::SAMPLE_FILES`] audio files of
/// the folder, spread over it; none when it can't be read. On the
/// blocking pool.
async fn sample_tags(path: &str) -> Vec<AudioTag> {
    let folder = PathBuf::from(path);
    let read = tokio::task::spawn_blocking(move || {
        let files = match media_files::list_audio_files(&folder) {
            Ok(files) => files,
            Err(error) => {
                tracing::warn!(folder = %folder.display(), %error, "music library import: folder unreadable");
                return Vec::new();
            }
        };
        folder_identity::sample_indices(files.len(), folder_identity::SAMPLE_FILES)
            .into_iter()
            .filter_map(|index| files.get(index))
            .map(|file| audio_tag::read_audio_tag(&file.path))
            .collect()
    });
    read.await.unwrap_or_else(|error| {
        tracing::error!(%error, "music library import: reading tags stopped");
        Vec::new()
    })
}

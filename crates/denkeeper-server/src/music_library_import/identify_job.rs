//! `IdentifyMusicFolders` (D198, step 23, in D196's shape): a music root
//! folder walked for its albums (`folder_walk`, off the runtime), each
//! group of files listed for Music > Library Import, then identified one
//! after another as a MusicBrainz release, under the client's pace, each
//! written as it goes. In order: the release (or release group) id in
//! the tags; a search by the album and artist the tags give, else by the
//! folder's name; the files' fingerprints when AcoustID is set up and
//! nothing fits. The page shows the groups as they come, and a restart
//! goes on from those still pending. Nothing is added here.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::Datelike;
use denkeeper_db::commands::{self, Command, CommandError, HandlerResult, NewCommand, Registry};
use denkeeper_db::music::{self, FolderAlbumIdentification, MusicFolderAlbum};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_matching::music_distance::LocalTrack;
use denkeeper_matching::music_filename::aggregate_filename_info;
use denkeeper_metadata::acoustid::{AcoustIdClient, FingerprintQuery};
use denkeeper_metadata::musicbrainz::mb_client::{MusicBrainzClient, MusicBrainzError};
use serde_json::{Value, json};

use crate::music_import::fingerprint::{AllowFingerprinting, acoustid_client, fingerprint_file};
use crate::music_library_import::album_identity::{
    self, AlbumCandidate, Basis, OfferedRelease, Verdict,
};
use crate::music_library_import::folder_names::VARIOUS_ARTISTS;
use crate::music_library_import::folder_walk::{self, GroupTags};

/// The command's name; its body is `{"rootFolderId": <id>}`.
pub const COMMAND: &str = "IdentifyMusicFolders";

/// Lidarr's score an AcoustID result must pass for its recordings to
/// count (the import's).
const ACOUSTID_THRESHOLD: f64 = 0.5;

/// Files fingerprinted per group, spread over it, and recordings looked
/// up on MusicBrainz from them.
const FINGERPRINTED_FILES: usize = 5;
const FINGERPRINT_RECORDINGS: usize = 3;

/// The pauses before an album is tried again while MusicBrainz stays
/// busy or unreachable past its client's own retries: about 18 minutes
/// in all before identifying stops (D218). A big library meets
/// MusicBrainz's busy spells, which used to stop the run at each one.
const BUSY_PAUSES: [Duration; 5] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
    Duration::from_secs(600),
];

/// Why identifying a root folder stopped.
#[derive(Debug, thiserror::Error)]
pub enum IdentifyError {
    #[error("the music root folder {0} can't be read")]
    Unreadable(String),
    /// As the disk scans refuse it (D93): likely a share not mounted, so
    /// the albums listed for it, and the user's choices, are kept.
    #[error("the music root folder {0} is empty or missing (not mounted?); nothing was changed")]
    EmptyRoot(String),
    #[error("MusicBrainz's client couldn't be set up, so the albums can't be identified")]
    NoMusicBrainz,
    #[error("MusicBrainz failed: {0}")]
    MusicBrainz(MusicBrainzError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

impl From<MusicBrainzError> for IdentifyError {
    fn from(error: MusicBrainzError) -> Self {
        Self::MusicBrainz(error)
    }
}

#[must_use]
pub fn command_body(root_folder_id: i32) -> Value {
    json!({ "rootFolderId": root_folder_id })
}

/// `IdentifyMusicFolders` for the root folder, to queue.
#[must_use]
pub fn queued(root_folder_id: i32) -> NewCommand {
    crate::command_queue::queued(COMMAND, command_body(root_folder_id))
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
        .map_err(|error| CommandError::new(format!("Identifying the albums stopped: {error}")))?;
    Ok(Some(summary))
}

/// Queues the identification again for root folders with groups still
/// pending: at start, for those a stop interrupted. How many.
///
/// # Errors
/// The database's.
pub async fn resume(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let roots = music::folder_album_roots_identifying(pool).await?;
    for root_folder_id in &roots {
        commands::push(pool, &queued(*root_folder_id)).await?;
    }
    Ok(roots.len())
}

/// Walks the root folder for its albums (new groups pending, the user's
/// choices kept) and identifies those pending, one after another. A
/// summary for the command's message.
///
/// # Errors
/// The root folder unreadable, empty or missing (nothing is changed
/// then: the disk may not be mounted), MusicBrainz missing or failing (the
/// group it was on says so, and the rest stay pending for the next
/// try), or the database's.
pub async fn identify_root(
    pool: &PgPool,
    client: Option<&MusicBrainzClient>,
    root_folder_id: i32,
) -> Result<String, IdentifyError> {
    identify_root_pausing(pool, client, root_folder_id, &BUSY_PAUSES).await
}

/// [`identify_root`] with `pauses` before an album is tried again while
/// MusicBrainz is busy (tests pass short ones).
///
/// # Errors
/// As [`identify_root`]'s.
pub async fn identify_root_pausing(
    pool: &PgPool,
    client: Option<&MusicBrainzClient>,
    root_folder_id: i32,
    pauses: &[Duration],
) -> Result<String, IdentifyError> {
    let Some(root) = music::music_root_folder(pool, root_folder_id).await? else {
        return Ok(format!(
            "Music root folder {root_folder_id} is gone; nothing to identify"
        ));
    };
    let owned: HashSet<String> = music::track_file_paths_under(pool, &root.path)
        .await?
        .into_iter()
        .collect();
    let path = PathBuf::from(&root.path);
    let walked = tokio::task::spawn_blocking(move || {
        let empty = std::fs::read_dir(&path).is_ok_and(|mut entries| entries.next().is_none());
        if !path.is_dir() || empty {
            return None;
        }
        Some(folder_walk::walk_root(&path, &owned))
    })
    .await;
    let walk = match walked {
        Ok(None) => {
            tracing::warn!(root = %root.path, "music library import: root folder empty or missing; nothing changed");
            return Err(IdentifyError::EmptyRoot(root.path));
        }
        Ok(Some(Ok(walk))) => walk,
        Ok(Some(Err(error))) => {
            tracing::warn!(root = %root.path, %error, "music library import: root folder unreadable");
            return Err(IdentifyError::Unreadable(root.path));
        }
        Err(error) => {
            tracing::error!(root = %root.path, %error, "music library import: the walk stopped");
            return Err(IdentifyError::Unreadable(root.path));
        }
    };
    if !walk.unreadable.is_empty() {
        tracing::warn!(
            root = %root.path,
            folders = ?walk.unreadable,
            "music library import: folders couldn't be read; the albums listed under them are kept as they were"
        );
    }
    let pending =
        music::sync_folder_albums(pool, root_folder_id, &walk.found, &walk.unreadable).await?;
    tracing::info!(root = %root.path, albums = walk.found.len(), pending, "music library import: albums listed");
    let unreadable = walk.unreadable.len();
    let Some(client) = client else {
        return Err(IdentifyError::NoMusicBrainz);
    };
    let acoustid = fingerprinting(pool).await?;
    let current_year = chrono::Utc::now().year();
    // A row met again unchanged was written once already yet is still
    // pending: never loop on it. One the user searched for meanwhile is
    // newer, and identified again.
    let mut seen = HashSet::new();
    let mut identified = 0;
    while let Some(mut row) = music::next_pending_folder_album(pool, root_folder_id).await? {
        if !seen.insert((row.id, row.updated_at)) {
            break;
        }
        let mut pause = pauses.iter();
        let outcome = loop {
            match identify_album(pool, client, acoustid.as_deref(), &row, current_year).await {
                Err(IdentifyError::MusicBrainz(error)) if error.is_transient() => {
                    let Some(wait) = pause.next() else {
                        break Some(Err(IdentifyError::MusicBrainz(error)));
                    };
                    tracing::warn!(
                        folder = %row.folder,
                        %error,
                        retry_in = ?wait,
                        "music library import: MusicBrainz busy; waiting, then the same album again"
                    );
                    tokio::time::sleep(*wait).await;
                    // Read again: the user may have searched for it, left
                    // it out or confirmed it during the pause.
                    match music::folder_album(pool, row.id).await? {
                        Some(fresh) if fresh.status == "pending" => row = fresh,
                        _ => break None,
                    }
                }
                outcome => break Some(outcome),
            }
        };
        // No longer pending after a pause: nothing to write.
        let Some(outcome) = outcome else {
            continue;
        };
        // Each write is refused when the row changed since it was read.
        match outcome {
            Ok(found) => {
                let written = music::write_folder_album_identification(
                    pool,
                    row.id,
                    &row.files,
                    row.updated_at,
                    &found,
                )
                .await?;
                if written {
                    identified += 1;
                }
            }
            Err(IdentifyError::MusicBrainz(error)) => {
                let failed = FolderAlbumIdentification {
                    status: "error".to_owned(),
                    basis: row
                        .basis
                        .clone()
                        .filter(|basis| basis == Basis::Search.as_str()),
                    term: row.term.clone(),
                    candidates: Value::Array(Vec::new()),
                    chosen: None,
                    message: Some(format!(
                        "MusicBrainz failed ({error}); looking again tries it once more"
                    )),
                };
                music::write_folder_album_identification(
                    pool,
                    row.id,
                    &row.files,
                    row.updated_at,
                    &failed,
                )
                .await?;
                return Err(IdentifyError::MusicBrainz(error));
            }
            Err(error) => return Err(error),
        }
    }
    tracing::info!(root = %root.path, identified, "music library import: albums identified");
    let summary = format!(
        "Identified {identified} albums of {}; Music > Library Import shows them",
        root.path
    );
    Ok(if unreadable == 0 {
        summary
    } else {
        format!(
            "{summary}. {unreadable} folders couldn't be read; the albums listed under them were kept as they were"
        )
    })
}

/// AcoustID's client when the user gave a key and fingerprinting is
/// allowed for new files (a library import's files are new to it).
async fn fingerprinting(pool: &PgPool) -> Result<Option<Arc<AcoustIdClient>>, sqlx::Error> {
    let Some(client) = acoustid_client() else {
        return Ok(None);
    };
    let stored = denkeeper_db::client_settings::media_management_settings(pool).await?;
    let allow = AllowFingerprinting::from_stored(
        stored
            .get("allowFingerprinting")
            .and_then(serde_json::Value::as_str),
    );
    Ok(allow.allows(true).then_some(client))
}

/// What a search or lookup offered for a group.
struct Offered {
    basis: Basis,
    term: Option<String>,
    releases: Vec<OfferedRelease>,
    /// Why the tags' id wasn't used, when it wasn't.
    note: Option<String>,
}

/// Identifies one pending group: its files' tags read (off the runtime),
/// MusicBrainz asked (the user's search when the row holds one), the
/// releases ranked by distance, the verdict and choice made. `acoustid`
/// is fingerprinting's client when allowed.
///
/// # Errors
/// MusicBrainz's, besides not knowing an id; the database's.
pub async fn identify_album(
    pool: &PgPool,
    client: &MusicBrainzClient,
    acoustid: Option<&AcoustIdClient>,
    row: &MusicFolderAlbum,
    current_year: i32,
) -> Result<FolderAlbumIdentification, IdentifyError> {
    let files = row.files.clone();
    let mut tracks = tokio::task::spawn_blocking(move || folder_walk::read_tracks(&files))
        .await
        .unwrap_or_else(|error| {
            tracing::error!(%error, "music library import: reading tags stopped");
            Vec::new()
        });
    aggregate_filename_info(&mut tracks);
    let tags = folder_walk::group_tags(&tracks);
    fill_from_names(&mut tracks, row);
    let user_term = row
        .term
        .as_deref()
        .filter(|_| row.basis.as_deref() == Some(Basis::Search.as_str()))
        .map(str::trim)
        .filter(|term| !term.is_empty());
    let mut offered = match user_term {
        Some(term) => Offered {
            basis: Basis::Search,
            term: Some(term.to_owned()),
            releases: user_search(client, term, &tracks, current_year).await?,
            note: None,
        },
        None => automatic(client, &tags, row, &tracks, current_year).await?,
    };
    let mut candidates = album_identity::rank(&tracks, &offered.releases, current_year);
    if user_term.is_none()
        && let Some(acoustid) = acoustid
        && album_identity::verdict(candidates.first(), tracks.len()) == Verdict::Local
    {
        let printed = fingerprint_releases(client, acoustid, &tracks).await?;
        if !printed.is_empty() {
            let before = candidates.first().map(|best| best.distance);
            offered.releases.extend(printed);
            candidates = album_identity::rank(&tracks, &offered.releases, current_year);
            if candidates.first().map(|best| best.distance) != before {
                offered.basis = Basis::Fingerprint;
            }
        }
    }
    mark_existing(pool, &mut candidates).await?;
    let mut verdict = album_identity::verdict(candidates.first(), tracks.len());
    // The user confirms what their search found, however close.
    if offered.basis == Basis::Search && verdict == Verdict::Proposed {
        verdict = Verdict::Guessed;
    }
    let (chosen, message) = album_identity::proposal(verdict, &candidates);
    Ok(FolderAlbumIdentification {
        status: verdict.as_str().to_owned(),
        basis: Some(offered.basis.as_str().to_owned()),
        term: offered.term,
        candidates: album_identity::candidates_value(&candidates),
        chosen: Some(chosen),
        message: message.or(offered.note),
    })
}

/// Files whose tags say no album or artist take the group's (from its
/// folders' names), so a group without tags (WMA) is still compared by
/// what its names say.
fn fill_from_names(tracks: &mut [LocalTrack], row: &MusicFolderAlbum) {
    let blank = |text: Option<&str>| text.is_none_or(|text| text.trim().is_empty());
    for track in tracks {
        if blank(track.info.album_title.as_deref()) {
            track.info.album_title.clone_from(&row.tag_album);
        }
        if blank(track.info.artist_title.as_deref()) {
            track.info.artist_title.clone_from(&row.tag_artist);
        }
    }
}

/// The candidates whose album the library has, marked.
async fn mark_existing(
    pool: &PgPool,
    candidates: &mut [AlbumCandidate],
) -> Result<(), sqlx::Error> {
    let ids: Vec<String> = candidates
        .iter()
        .map(|candidate| candidate.foreign_album_id.clone())
        .collect();
    let owned: HashSet<String> = music::albums_in_library(pool, &ids)
        .await?
        .into_iter()
        .collect();
    for candidate in candidates {
        candidate.existing = owned.contains(&candidate.foreign_album_id);
    }
    Ok(())
}

/// The tags' release id looked up, else their release group's; else a
/// search by the tags' album and artist, else by the folder's.
async fn automatic(
    client: &MusicBrainzClient,
    tags: &GroupTags,
    row: &MusicFolderAlbum,
    tracks: &[LocalTrack],
    current_year: i32,
) -> Result<Offered, MusicBrainzError> {
    let mut note = None;
    if let Some(id) = tags.release_ids.first() {
        match client.release(id).await {
            Ok(release) => {
                if let Some(details) = album_identity::looked_up_release(&release) {
                    return Ok(Offered {
                        basis: Basis::TagId,
                        term: Some(id.clone()),
                        releases: album_identity::offered_releases(&details),
                        note: None,
                    });
                }
            }
            Err(MusicBrainzError::NotFound(_)) => {
                note = Some(
                    "MusicBrainz no longer knows the release id in the tags; found by name"
                        .to_owned(),
                );
            }
            Err(error) => return Err(error),
        }
    }
    if let Some(id) = tags.release_group_ids.first() {
        let releases =
            group_releases(client, std::slice::from_ref(id), tracks, current_year).await?;
        if !releases.is_empty() {
            return Ok(Offered {
                basis: Basis::TagId,
                term: Some(id.clone()),
                releases,
                note: None,
            });
        }
    }
    let (basis, album, artist) = match (&tags.album, &row.tag_album) {
        (Some(album), _) => (
            Basis::Tags,
            album.clone(),
            tags.artist.clone().or_else(|| row.tag_artist.clone()),
        ),
        (None, Some(album)) => (Basis::Folder, album.clone(), row.tag_artist.clone()),
        (None, None) => {
            return Ok(Offered {
                basis: Basis::None,
                term: None,
                releases: Vec::new(),
                note,
            });
        }
    };
    // Compilations are searched for by their title alone.
    let artist = artist.filter(|artist| !artist.eq_ignore_ascii_case(VARIOUS_ARTISTS));
    let term = match &artist {
        Some(artist) => format!("{album} by {artist}"),
        None => album.clone(),
    };
    let mut hits = denkeeper_metadata::search_albums_by(client, &album, artist.as_deref()).await?;
    if hits.is_empty() && artist.is_some() {
        hits = denkeeper_metadata::search_albums_by(client, &album, None).await?;
    }
    let ids: Vec<String> = hits
        .into_iter()
        .map(|hit| hit.album.foreign_album_id)
        .collect();
    Ok(Offered {
        basis,
        term: Some(term),
        releases: group_releases(client, &ids, tracks, current_year).await?,
        note,
    })
}

/// The user's search: a release's id or MusicBrainz link looked up
/// (a bare id that is no release's tried as a release group's), any
/// other text searched for as an album (a release group's link or
/// `mbid:` included, as Add New's album search takes them).
async fn user_search(
    client: &MusicBrainzClient,
    term: &str,
    tracks: &[LocalTrack],
    current_year: i32,
) -> Result<Vec<OfferedRelease>, MusicBrainzError> {
    if let Some((id, bare)) = release_id_in(term) {
        return match client.release(&id).await {
            Ok(release) => Ok(album_identity::looked_up_release(&release)
                .map(|details| album_identity::offered_releases(&details))
                .unwrap_or_default()),
            Err(MusicBrainzError::NotFound(_)) if bare => {
                group_releases(client, &[id], tracks, current_year).await
            }
            Err(MusicBrainzError::NotFound(_)) => Ok(Vec::new()),
            Err(error) => Err(error),
        };
    }
    let ids: Vec<String> = denkeeper_metadata::search_albums(client, term)
        .await?
        .into_iter()
        .map(|hit| hit.album.foreign_album_id)
        .collect();
    group_releases(client, &ids, tracks, current_year).await
}

/// A release id in a search term: a MusicBrainz release link's, or the
/// term itself when it is an id (then `true`), lowercase.
fn release_id_in(term: &str) -> Option<(String, bool)> {
    let lower = term.trim().to_lowercase();
    if let Some((_, path)) = lower.split_once("musicbrainz.org/release/") {
        let id = path.split(['/', '?', '#']).next()?;
        return folder_walk::is_mbid(id).then(|| (id.to_owned(), false));
    }
    folder_walk::is_mbid(&lower).then_some((lower, true))
}

/// The releases of up to [`album_identity::RELEASE_GROUPS`] of the
/// release groups `ids` (in order, each once; one MusicBrainz no longer
/// knows passed over), stopping once one of them is a sure match for
/// the files.
async fn group_releases(
    client: &MusicBrainzClient,
    ids: &[String],
    tracks: &[LocalTrack],
    current_year: i32,
) -> Result<Vec<OfferedRelease>, MusicBrainzError> {
    let mut offered = Vec::new();
    let mut fetched: Vec<&str> = Vec::new();
    for id in ids {
        if id.is_empty() || fetched.contains(&id.as_str()) {
            continue;
        }
        if fetched.len() >= album_identity::RELEASE_GROUPS {
            break;
        }
        fetched.push(id);
        match denkeeper_metadata::album_details(client, id).await {
            Ok(details) => offered.extend(album_identity::offered_releases(&details)),
            Err(MusicBrainzError::NotFound(_)) => continue,
            Err(error) => return Err(error),
        }
        let ranked = album_identity::rank(tracks, &offered, current_year);
        if album_identity::verdict(ranked.first(), tracks.len()) == Verdict::Proposed {
            break;
        }
    }
    Ok(offered)
}

/// Up to `count` of `len` items, spread evenly from the first.
fn sample_indices(len: usize, count: usize) -> Vec<usize> {
    if len <= count {
        return (0..len).collect();
    }
    (0..count).map(|step| step * len / count).collect()
}

/// The releases the files' fingerprints lead to (Lidarr's
/// `GetDbCandidatesFromFingerprint`, from MusicBrainz rather than the
/// library): a few files fingerprinted (off the runtime) and looked up
/// on AcoustID, the first recording of each looked up on MusicBrainz,
/// and the releases most of those recordings are on looked up in turn.
/// AcoustID failing leaves none, as the import's lookups do.
///
/// # Errors
/// MusicBrainz's, besides not knowing an id.
async fn fingerprint_releases(
    client: &MusicBrainzClient,
    acoustid: &AcoustIdClient,
    tracks: &[LocalTrack],
) -> Result<Vec<OfferedRelease>, MusicBrainzError> {
    let paths: Vec<String> = sample_indices(tracks.len(), FINGERPRINTED_FILES)
        .into_iter()
        .filter_map(|index| tracks.get(index))
        .map(|track| track.path.clone())
        .collect();
    let queries: Vec<FingerprintQuery> = tokio::task::spawn_blocking(move || {
        paths
            .iter()
            .filter_map(|path| match fingerprint_file(Path::new(path)) {
                Ok(print) => Some(FingerprintQuery {
                    duration: print.duration,
                    fingerprint: print.fingerprint,
                }),
                Err(error) => {
                    tracing::debug!(%path, %error, "no fingerprint");
                    None
                }
            })
            .collect()
    })
    .await
    .unwrap_or_default();
    if queries.is_empty() {
        return Ok(Vec::new());
    }
    let results = match acoustid.lookup(&queries, ACOUSTID_THRESHOLD).await {
        Ok(results) => results,
        Err(error) => {
            tracing::warn!(%error, "AcoustID lookup failed");
            return Ok(Vec::new());
        }
    };
    let recordings: Vec<String> = results
        .into_iter()
        .flatten()
        .filter_map(|ids| ids.into_iter().next())
        .take(FINGERPRINT_RECORDINGS)
        .collect();
    let mut tally: Vec<(String, usize)> = Vec::new();
    for recording in &recordings {
        let on = match client.recording_releases(recording).await {
            Ok(found) => found.releases,
            Err(MusicBrainzError::NotFound(_)) => continue,
            Err(error) => return Err(error),
        };
        for release in on {
            match tally.iter_mut().find(|(id, _)| *id == release.id) {
                Some((_, count)) => *count += 1,
                None => tally.push((release.id, 1)),
            }
        }
    }
    // Stable: ties keep MusicBrainz's order.
    tally.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let mut offered = Vec::new();
    for (id, _) in tally.into_iter().take(album_identity::RELEASE_GROUPS) {
        match client.release(&id).await {
            Ok(release) => {
                if let Some(details) = album_identity::looked_up_release(&release) {
                    offered.extend(album_identity::offered_releases(&details));
                }
            }
            Err(MusicBrainzError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(offered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_terms_name_releases_by_id_or_link() {
        let id = "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d";
        assert_eq!(
            release_id_in(&format!(" {} ", id.to_uppercase())),
            Some((id.to_owned(), true)),
            "a bare id"
        );
        assert_eq!(
            release_id_in(&format!("https://musicbrainz.org/release/{id}/discids")),
            Some((id.to_owned(), false)),
            "a release's link"
        );
        assert_eq!(
            release_id_in(&format!("https://musicbrainz.org/release-group/{id}")),
            None,
            "a release group's link is an album search"
        );
        assert_eq!(release_id_in("First Album"), None, "text");
    }

    #[test]
    fn samples_spread_over_the_files() {
        assert_eq!(sample_indices(3, 5), vec![0, 1, 2], "all of a few");
        assert_eq!(sample_indices(10, 5), vec![0, 2, 4, 6, 8], "spread");
        assert!(sample_indices(0, 5).is_empty(), "none of none");
    }
}

//! A music client's poll (Lidarr's `DownloadMonitoringService` with
//! `TrackedDownloadService.TrackDownload`; D177): what the client holds,
//! matched to an artist and its albums and checked as Lidarr checks it,
//! written to `tracked_downloads`. Failed downloads Denkeeper grabbed are
//! then failed (`music_failed.rs`) and finished ones imported
//! (`music_import_download.rs`).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use denkeeper_db::downloads::{self, DownloadClientRow, GrabbedFrom, MatchUpdate, TrackedState};
use denkeeper_db::music::{self, MusicHistoryRow};
use denkeeper_db::sqlx::PgPool;
use denkeeper_matching::find_music::{MusicAlbumIdentity, MusicArtistIdentity, map_release};
use denkeeper_parser::music_title_parser::parse_album_title;
use denkeeper_profiles::Library;

use crate::downloads::monitor::PollError;
use crate::downloads::poll_common::{self, PollHooks, Polled, StepFuture};
use crate::downloads::tracked_state::{HistoryEvent, evaluate_music};
use crate::folders::Folders;
use crate::search::grab::connect;

/// What matching reads, loaded on the first title that needs it and kept
/// for the command: every artist, and the albums of each artist a title
/// names.
#[derive(Default)]
pub(crate) struct MusicLibrary {
    artists: Option<Vec<MusicArtistIdentity>>,
    albums: HashMap<i32, Vec<MusicAlbumIdentity>>,
}

/// Polls one music client.
pub(crate) async fn poll_music_client(
    pool: &PgPool,
    folders: &Folders,
    client: &DownloadClientRow,
    library: &mut MusicLibrary,
) -> Result<(), PollError> {
    let connection = connect(client, Library::Music)
        .map_err(PollError::Client)?
        .with_path_mappings(crate::downloads::path_mappings::path_mappings(pool).await?);
    // Before the client is asked: what is tracked after this wasn't in
    // its answer.
    let listed_at = downloads::database_now(pool).await?;
    let items = connection.items().await.map_err(PollError::Client)?;
    let present: Vec<String> = items.iter().map(|item| item.download_id.clone()).collect();
    let existing = downloads::tracked_downloads_for_poll(pool, client.id, &present).await?;
    let existing: std::collections::HashMap<&str, &downloads::TrackedDownload> = existing
        .iter()
        .map(|row| (row.view.download_id.as_str(), row))
        .collect();
    // Every item's grabs, read at once (D181).
    let mut all_grabs = poll_common::by_download(
        music::music_grabs_of_downloads(pool, &present).await?,
        |grab| grab.download_id.as_deref(),
    );
    // What became of those that lost their rows since their grab
    // (Lidarr's `GetStateFromHistory`).
    let lost: Vec<String> = present
        .iter()
        .filter(|download_id| {
            all_grabs.contains_key(download_id.as_str())
                && existing
                    .get(download_id.as_str())
                    .is_none_or(|row| row.added.is_none())
        })
        .cloned()
        .collect();
    let mut all_outcomes = poll_common::by_download(
        music::music_outcomes_of_downloads(pool, &lost).await?,
        |event| event.download_id.as_deref(),
    );
    let mut updates = Vec::with_capacity(items.len());
    for item in &items {
        let known = existing.get(item.download_id.as_str()).copied();
        let grabs = all_grabs.remove(&item.download_id).unwrap_or_default();
        let grabbed = grabbed_match(&grabs);
        // No grab time but a grab in the history: the row went with a
        // deleted client, and takes what the grab wrote again.
        let from_grab = grabbed.is_some() && known.is_none_or(|row| row.added.is_none());
        let finished = grabs.first().filter(|_| from_grab).and_then(|newest| {
            poll_common::state_from_history(
                Library::Music,
                known,
                newest,
                &[],
                &mut all_outcomes,
                &item.download_id,
                music_event,
            )
        });
        // A grabbed download keeps the grab's artist and albums, as the
        // movies keep the grab's movie (D138); others follow their title,
        // then the grab's (Lidarr's history fallback).
        let rematch = match known {
            Some(row) if row.added.is_some() => false,
            _ if from_grab => true,
            Some(row) => {
                row.matched_title.as_deref() != Some(item.title.as_str()) || row.artist_id.is_none()
            }
            None => true,
        };
        // The title is matched only when that counts: a new match, or a
        // finished download whose state the checks decide without a grab
        // naming the artist. Not every item every minute (D181).
        let decides = matches!(
            known.map_or(TrackedState::Downloading, |row| row.state),
            TrackedState::Downloading | TrackedState::ImportBlocked
        ) && item.status == denkeeper_download::DownloadItemStatus::Completed;
        let by_title = if rematch || (decides && grabbed.is_none()) {
            title_match(pool, library, &item.title).await?
        } else {
            None
        };
        let matched = if rematch {
            let (artist_id, album_ids) = match (&by_title, &grabbed) {
                // As `record_music_grab` wrote it.
                (_, Some((artist, albums))) if from_grab => (Some(*artist), albums.clone()),
                (Some((artist, albums)), _) if !albums.is_empty() => {
                    (Some(*artist), albums.clone())
                }
                (_, Some((artist, albums))) => (Some(*artist), albums.clone()),
                (Some((artist, albums)), None) => (Some(*artist), albums.clone()),
                (None, None) => (None, Vec::new()),
            };
            let grabbed_from = match grabs.first() {
                Some(grab) if from_grab => Some(GrabbedFrom {
                    added: grab.date,
                    indexer: grab.data["indexer"].as_str().map(str::to_owned),
                    version: None,
                }),
                _ => None,
            };
            Some(MatchUpdate {
                title: item.title.clone(),
                series_id: None,
                episode_ids: Vec::new(),
                movie_id: None,
                artist_id,
                album_ids,
                ambiguous: false,
                grabbed: grabbed_from,
            })
        } else {
            None
        };
        let artist_known = by_title.is_some() || grabbed.is_some();
        let evaluation = finished.or_else(|| {
            evaluate_music(
                poll_common::known_state(known, !grabs.is_empty()),
                item,
                artist_known,
            )
        });
        updates.push(poll_common::tracked_update(
            known, item, evaluation, matched,
        ));
    }
    let hooks = PollHooks {
        fail: fail_music,
        import: import_music,
        // Music has no blocked import notice.
        announce_blocked: None,
    };
    poll_common::after_poll(
        pool,
        folders,
        Library::Music,
        client,
        &connection,
        &Polled { listed_at, updates },
        &hooks,
    )
    .await
}

/// Lidarr's failed download handling ([`PollHooks::fail`]).
fn fail_music(pool: &PgPool, client_id: i32) -> StepFuture<'_, usize> {
    Box::pin(crate::downloads::music_failed::process_failed_music(
        pool, client_id,
    ))
}

/// Lidarr's completed download handling ([`PollHooks::import`]).
fn import_music<'a>(
    pool: &'a PgPool,
    folders: &'a Folders,
    client_id: i32,
) -> StepFuture<'a, usize> {
    Box::pin(
        crate::music_import::music_import_download::process_music_imports(pool, folders, client_id),
    )
}

/// Lidarr's `ParseAlbumTitle` and `Map` for a download's title: the
/// artist it names (several with the name is none) and its albums.
async fn title_match(
    pool: &PgPool,
    library: &mut MusicLibrary,
    title: &str,
) -> Result<Option<(i32, Vec<i32>)>, PollError> {
    let Some(parsed) = parse_album_title(title).filter(|parsed| !parsed.artist_name.is_empty())
    else {
        return Ok(None);
    };
    if library.artists.is_none() {
        library.artists = Some(music::music_artist_identities(pool).await?);
    }
    let artists = library.artists.as_deref().unwrap_or_default();
    // Which artist, to load its albums before mapping.
    let Ok(Some(artist)) =
        map_release(&parsed, artists, None, |_| Vec::new()).map(|mapping| mapping.artist)
    else {
        return Ok(None);
    };
    if let Entry::Vacant(entry) = library.albums.entry(artist.id) {
        let albums = music::artist_album_matches(pool, artist.id)
            .await?
            .into_iter()
            .map(|album| album.identity)
            .collect();
        entry.insert(albums);
    }
    let albums = library.albums.get(&artist.id).cloned().unwrap_or_default();
    let mapping = map_release(&parsed, artists, None, |_| albums)
        .ok()
        .and_then(|mapping| {
            mapping.artist.map(|artist| {
                (
                    artist.id,
                    mapping.albums.iter().map(|album| album.id).collect(),
                )
            })
        });
    Ok(mapping)
}

/// A history row as [`history_state`](super::tracked_state::history_state) reads it.
fn music_event(row: &MusicHistoryRow) -> HistoryEvent<'_> {
    HistoryEvent {
        event_type: row.event_type.into(),
        date: row.date,
        id: row.id,
        episode_id: None,
        data: &row.data,
    }
}

/// The grab's artist and albums: the newest grab's artist, with every
/// album grabbed under the download id (Lidarr's history fallback).
fn grabbed_match(grabs: &[MusicHistoryRow]) -> Option<(i32, Vec<i32>)> {
    let artist_id = grabs.first()?.artist_id;
    let mut albums: Vec<i32> = Vec::new();
    for album in grabs
        .iter()
        .filter(|grab| grab.artist_id == artist_id)
        .filter_map(|grab| grab.album_id)
    {
        if !albums.contains(&album) {
            albums.push(album);
        }
    }
    Some((artist_id, albums))
}

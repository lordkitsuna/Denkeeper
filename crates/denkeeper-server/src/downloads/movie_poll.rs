//! A movie client's poll (Radarr's `DownloadMonitoringService` with
//! `TrackedDownloadService.TrackDownload`; D138): what the client holds,
//! matched to movies and checked as Radarr checks it, written to
//! `tracked_downloads`; failed ones are then failed (D139) and finished
//! ones imported (D142).

use denkeeper_db::downloads::{
    self, DownloadClientRow, GrabbedFrom, GrabbedVersion, MatchUpdate, TrackedState,
};
use denkeeper_db::movies;
use denkeeper_db::sqlx::PgPool;
use denkeeper_matching::find_movie::{MovieIdentity, MovieMatch, find_movie};
use denkeeper_parser::movie_title_parser::parse_movie_title;
use denkeeper_profiles::Library;

use crate::downloads::monitor::PollError;
use crate::downloads::poll_common::{self, PollHooks, Polled, StepFuture};
use crate::downloads::tracked_state::{HistoryEvent, MovieTrack, evaluate_movie};
use crate::folders::Folders;
use crate::search::grab::connect;

/// Polls one movie client. `identities` is loaded once per command, on the
/// first title that needs matching.
pub(crate) async fn poll_movie_client(
    pool: &PgPool,
    folders: &Folders,
    client: &DownloadClientRow,
    identities: &mut Option<Vec<MovieIdentity>>,
) -> Result<(), PollError> {
    let connection = connect(client, Library::Movies)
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
    // Every item's grab, read at once.
    let item_ids: Vec<String> = items.iter().map(|item| item.download_id.clone()).collect();
    let mut grabs: std::collections::HashMap<String, movies::MovieHistoryRow> =
        movies::movie_grabs_of_downloads(pool, &item_ids)
            .await?
            .into_iter()
            .filter_map(|grab| Some((grab.download_id.clone()?, grab)))
            .collect();
    // What became of those that lost their rows since their grab
    // (Radarr's `GetStateFromHistory`).
    let lost: Vec<String> = items
        .iter()
        .filter(|item| {
            grabs.contains_key(&item.download_id)
                && existing
                    .get(item.download_id.as_str())
                    .is_none_or(|row| row.added.is_none())
        })
        .map(|item| item.download_id.clone())
        .collect();
    let mut all_outcomes = poll_common::by_download(
        movies::movie_outcomes_of_downloads(pool, &lost).await?,
        |event| event.download_id.as_deref(),
    );
    let mut updates = Vec::with_capacity(items.len());
    for item in &items {
        let known = existing.get(item.download_id.as_str()).copied();
        let grab = grabs.remove(&item.download_id);
        // No grab time but a grab in the history: the row went with a
        // deleted client, and takes what the grab wrote again.
        let from_grab = grab.is_some() && known.is_none_or(|row| row.added.is_none());
        // A grabbed download keeps the grab's movie, as the shows' keep the
        // grab's episodes (D14); others follow their title.
        let rematch = match known {
            Some(row) if row.added.is_some() => false,
            _ if from_grab => true,
            Some(row) => {
                row.matched_title.as_deref() != Some(item.title.as_str()) || row.movie_id.is_none()
            }
            None => true,
        };
        // The title is matched only when that counts: a new match, or a
        // finished download whose state the checks decide. Not every item
        // against the library every minute (D181).
        let decides = matches!(
            known.map_or(TrackedState::Downloading, |row| row.state),
            TrackedState::Downloading | TrackedState::ImportBlocked
        ) && item.status == denkeeper_download::DownloadItemStatus::Completed;
        let by_title = if rematch || decides {
            if identities.is_none() {
                *identities = Some(movies::movie_identities(pool).await?);
            }
            title_movie(identities.as_deref().unwrap_or_default(), &item.title)
        } else {
            None
        };
        let track = MovieTrack {
            by_title,
            grabbed_movie: grab.as_ref().map(|grab| grab.movie_id),
            grabbed_by_id: grab.as_ref().is_some_and(|grab| {
                grab.data["movieMatchType"] == "Id"
                    && grab.data["releaseSource"] != "InteractiveSearch"
            }),
        };
        let grabbed = match grab.as_ref().filter(|_| from_grab) {
            Some(grab) => Some(grabbed_from(pool, grab).await?),
            None => None,
        };
        let finished = grab.as_ref().filter(|_| from_grab).and_then(|grab| {
            poll_common::state_from_history(
                Library::Movies,
                known,
                grab,
                &[],
                &mut all_outcomes,
                &item.download_id,
                movie_event,
            )
        });
        let matched = rematch.then(|| MatchUpdate {
            title: item.title.clone(),
            series_id: None,
            episode_ids: Vec::new(),
            // The grab's movie, as `record_movie_grab` wrote it: its
            // version is that movie's.
            movie_id: if from_grab {
                track.grabbed_movie
            } else {
                by_title.or(track.grabbed_movie)
            },
            artist_id: None,
            album_ids: Vec::new(),
            ambiguous: false,
            grabbed,
        });
        let evaluation = finished.or_else(|| {
            evaluate_movie(poll_common::known_state(known, grab.is_some()), item, track)
        });
        updates.push(poll_common::tracked_update(
            known, item, evaluation, matched,
        ));
    }
    let hooks = PollHooks {
        fail: fail_movies,
        import: import_movies,
        announce_blocked: Some(announce_movies),
    };
    poll_common::after_poll(
        pool,
        folders,
        Library::Movies,
        client,
        &connection,
        &Polled { listed_at, updates },
        &hooks,
    )
    .await
}

/// Radarr's failed download handling ([`PollHooks::fail`]).
fn fail_movies(pool: &PgPool, client_id: i32) -> StepFuture<'_, usize> {
    Box::pin(crate::downloads::movie_failed::process_failed_movies(
        pool, client_id,
    ))
}

/// Radarr's completed download handling ([`PollHooks::import`]).
fn import_movies<'a>(
    pool: &'a PgPool,
    folders: &'a Folders,
    client_id: i32,
) -> StepFuture<'a, usize> {
    Box::pin(crate::import::movie_import_download::process_movie_imports(
        pool, folders, client_id,
    ))
}

/// The movies' blocked imports announced (D166;
/// [`PollHooks::announce_blocked`]).
fn announce_movies<'a>(
    pool: &'a PgPool,
    client_id: i32,
    client_type: &'a str,
) -> StepFuture<'a, ()> {
    Box::pin(
        crate::notifications::manual_interaction::announce_blocked_movies(
            pool,
            client_id,
            client_type,
        ),
    )
}

/// A history row as [`history_state`](super::tracked_state::history_state) reads it.
fn movie_event(row: &movies::MovieHistoryRow) -> HistoryEvent<'_> {
    HistoryEvent {
        event_type: row.event_type.into(),
        date: row.date,
        id: row.id,
        episode_id: None,
        data: &row.data,
    }
}

/// What the grab wrote on its tracked download, read back from its
/// history row: the time, the indexer and the version (D186).
async fn grabbed_from(
    pool: &PgPool,
    grab: &movies::MovieHistoryRow,
) -> Result<GrabbedFrom, denkeeper_db::sqlx::Error> {
    let version = movies::history_versions(pool, &[grab.id])
        .await?
        .first()
        .map(|(_, version)| GrabbedVersion::Movie(*version));
    Ok(GrabbedFrom {
        added: grab.date,
        indexer: grab.data["indexer"].as_str().map(str::to_owned),
        version,
    })
}

/// Radarr's `GetMovie` for a download's title: the parsed title (and an
/// IMDb id in it) against the library; several fitting is none.
fn title_movie(identities: &[MovieIdentity], title: &str) -> Option<i32> {
    let parsed = parse_movie_title(title, false)?;
    let imdb_id = parsed.imdb_id.clone();
    match find_movie(identities, &parsed, &imdb_id, 0, None) {
        MovieMatch::Found { movie_id, .. } => Some(movie_id),
        MovieMatch::Ambiguous { .. } | MovieMatch::NotFound => None,
    }
}

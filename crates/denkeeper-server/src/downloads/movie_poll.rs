//! A movie client's poll (Radarr's `DownloadMonitoringService` with
//! `TrackedDownloadService.TrackDownload`; D138): what the client holds,
//! matched to movies and checked as Radarr checks it, written to
//! `tracked_downloads`; failed ones are then failed (D139) and finished
//! ones imported (D142).

use denkeeper_db::downloads::{
    self, ClientView, DownloadClientRow, GrabbedFrom, GrabbedVersion, MatchUpdate, TrackedState,
    TrackedUpdate,
};
use denkeeper_db::movies;
use denkeeper_db::sqlx::PgPool;
use denkeeper_matching::find_movie::{MovieIdentity, MovieMatch, find_movie};
use denkeeper_parser::movie_title_parser::parse_movie_title;
use denkeeper_profiles::Library;

use crate::downloads::monitor::{
    PollError, client_view, mark_imported, record_folders, remove_imported,
};
use crate::downloads::tracked_state::{
    HistoryEvent, Known, MovieTrack, evaluate_movie, history_state,
};
use crate::search::grab::connect;

/// Polls one movie client. `identities` is loaded once per command, on the
/// first title that needs matching.
pub(crate) async fn poll_movie_client(
    pool: &PgPool,
    client: &DownloadClientRow,
    identities: &mut Option<Vec<MovieIdentity>>,
) -> Result<(), PollError> {
    let connection = connect(client, Library::Movies)
        .map_err(PollError::Client)?
        .with_path_mappings(crate::downloads::path_mappings::path_mappings(pool).await?);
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
    let mut all_outcomes: std::collections::HashMap<String, Vec<movies::MovieHistoryRow>> =
        std::collections::HashMap::new();
    for event in movies::movie_outcomes_of_downloads(pool, &lost).await? {
        if let Some(download_id) = event.download_id.clone() {
            all_outcomes.entry(download_id).or_default().push(event);
        }
    }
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
        // Only a row starting over takes the history's state.
        let finished = match grab.as_ref().filter(|_| from_grab) {
            Some(grab) if known.is_none_or(|row| row.state == TrackedState::Downloading) => {
                let outcomes = all_outcomes.remove(&item.download_id).unwrap_or_default();
                let events: Vec<HistoryEvent<'_>> = outcomes.iter().map(movie_event).collect();
                history_state(Library::Movies, &movie_event(grab), &[], &events)
            }
            _ => None,
        };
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
        // The same match again writes nothing.
        let matched = matched.filter(|update| !known.is_some_and(|row| update.same_as(row)));
        let state = Known {
            state: known.map_or(TrackedState::Downloading, |row| row.state),
            grabbed: known.is_some_and(|row| row.added.is_some()) || grab.is_some(),
        };
        let view: ClientView = client_view(item);
        let update = match finished.or_else(|| evaluate_movie(state, item, track)) {
            Some(evaluation) => TrackedUpdate {
                view,
                state: evaluation.state,
                status: evaluation.status.to_owned(),
                status_messages: evaluation.messages,
                matched,
                on_hold: item.on_hold,
                read_state: known.map(|row| row.state),
            },
            None => {
                let row = known.expect("evaluate keeps the state only of stored rows");
                TrackedUpdate {
                    view,
                    state: row.state,
                    status: row.status.clone(),
                    status_messages: row.status_messages.clone(),
                    matched,
                    on_hold: item.on_hold,
                    read_state: Some(row.state),
                }
            }
        };
        updates.push(update);
    }
    downloads::apply_poll(pool, client.id, &client.definition.protocol, &updates).await?;
    crate::downloads::movie_failed::process_failed_movies(pool, client.id).await?;
    // Radarr's completed download handling: off leaves finished downloads
    // for a manual import (D53).
    if denkeeper_db::client_settings::download_client_settings(pool)
        .await?
        .enable_completed_download_handling
    {
        crate::import::movie_import_download::process_movie_imports(pool, client.id).await?;
    }
    crate::notifications::manual_interaction::announce_blocked_movies(
        pool,
        client.id,
        &client.definition.implementation,
    )
    .await?;
    mark_imported(pool, Library::Movies, client.id, &connection).await?;
    if client.definition.remove_completed_downloads {
        remove_imported(pool, Library::Movies, client.id, &connection).await?;
    }
    record_folders(pool, client.id, &connection).await?;
    Ok(())
}

/// A history row as [`history_state`] reads it.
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

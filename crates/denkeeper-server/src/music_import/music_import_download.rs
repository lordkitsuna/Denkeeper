//! Importing a finished music download (Lidarr's
//! `CompletedDownloadService.Import` and `VerifyImport` with
//! `DownloadedTracksImportService.ProcessPath`; D177): the download's
//! audio files judged and the approved ones imported, every file's
//! outcome kept in `download_files` (D8), the download then imported,
//! blocked or failed with Lidarr's history.

use std::path::{Path, PathBuf};

use chrono::Datelike;
use denkeeper_db::downloads::{self, DownloadFile, StatusMessage, TrackedDownload, TrackedState};
use denkeeper_db::music::{self, MusicHistoryEvent, MusicHistoryRow, NewMusicHistory};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_parser::music_title_parser::{ParsedAlbumInfo, parse_album_title};
use serde_json::{Map, Value};

use crate::folders::Folders;
use crate::import::import_download::{block, cleaned_folder_name, download_mode};
use crate::import::media_files::{FoundFile, list_downloaded_audio_files};
use crate::music_import::cue_import::{self, CutImages};
use crate::music_import::fingerprint::{AllowFingerprinting, Fingerprinting, acoustid_client};
use crate::music_import::identification::IdentificationOverrides;
use crate::music_import::music_import_approved::{
    ImportOptions, ImportedDownload, MusicImportResult, MusicImportResultType,
    import_approved_tracks,
};
use crate::music_import::music_import_decision::{
    DownloadSource, MusicImportRequest, MusicImportSettings, music_import_decisions,
};

/// Lidarr's header over a download's file messages.
const NOT_ALL_IMPORTED: &str =
    "One or more tracks expected in this release were not imported or missing from the release";

/// Each `importPending` music download of the client, imported (Lidarr's
/// `CompletedDownloadService.Import` on every poll). How many were. The
/// tags and metadata files take their covers from `folders`.
///
/// # Errors
/// A database error; the download stays pending and is tried next poll.
pub async fn process_music_imports(
    pool: &PgPool,
    folders: &Folders,
    client_id: i32,
) -> Result<usize, sqlx::Error> {
    // Not beside a move, rename or manual import of the same files (D181).
    // Waited for a while only: a rescan or move may hold it for an hour,
    // and waiting would stop the whole poll, every client's queue,
    // failures and removals with it; the downloads stay pending for the
    // next (D264).
    let Ok(_disk) = tokio::time::timeout(
        crate::import::import_download::DISK_WAIT,
        denkeeper_db::commands::DISK_ACCESS.lock(),
    )
    .await
    else {
        tracing::debug!(
            client_id,
            "disk work in progress: imports wait for the next poll"
        );
        return Ok(0);
    };
    let mut imported = 0;
    for tracked in
        downloads::tracked_downloads_in_state(pool, client_id, TrackedState::ImportPending).await?
    {
        match import_music_download(pool, folders, &tracked).await {
            Ok(true) => imported += 1,
            Ok(false) => {}
            Err(error) => {
                crate::import::import_download::import_failed(pool, &tracked, &error).await?;
            }
        }
    }
    Ok(imported)
}

fn message(tracked: &TrackedDownload, text: String) -> Vec<StatusMessage> {
    vec![StatusMessage {
        title: tracked.view.title.clone(),
        messages: vec![text],
    }]
}

/// The settings Lidarr's import specifications read.
pub(crate) async fn import_settings(pool: &PgPool) -> Result<MusicImportSettings, sqlx::Error> {
    let media = crate::media_settings::media_management(pool).await?;
    let working_folders = denkeeper_db::client_settings::download_client_settings(pool)
        .await?
        .download_client_working_folders
        .split('|')
        .map(str::to_owned)
        .collect();
    let stored = denkeeper_db::client_settings::media_management_settings(pool).await?;
    let allow = AllowFingerprinting::from_stored(
        stored
            .get("allowFingerprinting")
            .and_then(serde_json::Value::as_str),
    );
    Ok(MusicImportSettings {
        fingerprinting: acoustid_client().map(|client| Fingerprinting { client, allow }),
        propers: crate::media_settings::propers(&media),
        minimum_free_space: (!media.skip_free_space_check_when_importing)
            .then(|| crate::media_settings::minimum_free_space_bytes(&media)),
        working_folders,
    })
}

/// Imports one music download. True when it is done (`imported`).
///
/// # Errors
/// A database error.
pub async fn import_music_download(
    pool: &PgPool,
    folders: &Folders,
    tracked: &TrackedDownload,
) -> Result<bool, sqlx::Error> {
    let unparsed = || {
        message(
            tracked,
            "Unable to parse download, automatic import is not possible.".to_owned(),
        )
    };
    let Some(artist_id) = tracked.artist_id else {
        return block(pool, tracked, unparsed()).await;
    };
    let Some(artist) = music::artist_judge_row(pool, artist_id).await? else {
        return block(pool, tracked, unparsed()).await;
    };
    let root = PathBuf::from(&tracked.view.output_path);
    if root == Path::new(&artist.path) {
        let text = "Import path is mapped to an artist folder".to_owned();
        return block(pool, tracked, message(tracked, text)).await;
    }
    let listed = {
        let root = root.clone();
        tokio::task::spawn_blocking(move || {
            let is_folder = root.is_dir();
            list_downloaded_audio_files(&root).map(|found| (found, is_folder))
        })
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)))
    };
    let (found, is_folder) = match listed {
        Ok(listed) => listed,
        Err(error) => {
            let text = format!(
                "Import failed, path does not exist or is not accessible by Denkeeper: {} ({error})",
                root.display()
            );
            return block(pool, tracked, message(tracked, text)).await;
        }
    };

    // Files already settled from this download stay settled (D8).
    let known = downloads::download_files(pool, tracked.id).await?;
    let pending: Vec<&FoundFile> = found
        .iter()
        .filter(|file| {
            !known.iter().any(|row| {
                row.relative_path == file.relative_path
                    && row.size == file.size
                    && row.state != "rejected"
            })
        })
        .collect();
    // Cue sheet images cut into their tracks first (D191).
    let cut = if is_folder && !pending.is_empty() {
        let owned: Vec<FoundFile> = pending.iter().map(|file| (*file).clone()).collect();
        cue_import::cut_images(pool, &root, &owned, &tracked.view.title).await
    } else {
        CutImages::default()
    };
    let folder: Option<ParsedAlbumInfo> = is_folder
        .then(|| root.file_name())
        .flatten()
        .and_then(|name| parse_album_title(&cleaned_folder_name(&name.to_string_lossy())));
    let outcome: Result<Vec<MusicImportResult>, sqlx::Error> = async {
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let request = MusicImportRequest {
            download: Some(DownloadSource {
                title: tracked.view.title.clone(),
                download_id: tracked.view.download_id.clone(),
            }),
            folder: folder.clone(),
            overrides: IdentificationOverrides {
                artist_id: Some(artist_id),
                ..IdentificationOverrides::default()
            },
            new_download: true,
            ..MusicImportRequest::default()
        };
        let settings = import_settings(pool).await?;
        let paths = cut.files(pending.iter().map(|file| file.path.clone()).collect());
        let decisions = music_import_decisions(
            pool,
            paths,
            &request,
            &settings,
            chrono::Local::now().year(),
        )
        .await?;
        let media = crate::media_settings::media_management(pool).await?;
        let client = downloads::download_client(pool, tracked.download_client_id)
            .await?
            .map(|client| (client.definition.name, client.definition.implementation));
        let cut_tracks = cut.tracks();
        let options = ImportOptions {
            replace_existing: true,
            download: Some(ImportedDownload {
                download_id: &tracked.view.download_id,
                client_name: client.as_ref().map(|client| client.0.as_str()),
                client_type: client.as_ref().map(|client| client.1.as_str()),
                output_path: Some(&root),
            }),
            mode: download_mode(tracked, media.copy_using_hardlinks)
                .strict(crate::media_settings::hardlinks_only(pool).await?),
            folder: folder.as_ref(),
            cut_tracks: &cut_tracks,
            always_rename: false,
            folders,
        };
        import_approved_tracks(pool, decisions, &options).await
    }
    .await;
    let results = match outcome {
        Ok(results) => results,
        Err(error) => {
            cut.clean_up().await;
            return Err(error);
        }
    };
    // Dry run (D178): the imports were planned; the download stays
    // pending, its files unrecorded.
    if crate::dry_run::active() {
        cut.clean_up().await;
        return Ok(false);
    }
    let recorded = record_files(pool, tracked, &found, &results, &cut).await;
    cut.clean_up().await;
    recorded?;

    if verify_import(pool, tracked, &results).await? {
        return Ok(true);
    }
    if results.is_empty() {
        // Lidarr keeps it pending, with the warning, to try again.
        let text = format!(
            "No files found are eligible for import in {}",
            root.display()
        );
        downloads::set_import_outcome(
            pool,
            tracked,
            TrackedState::ImportPending,
            "warning",
            &message(tracked, text),
        )
        .await?;
        return Ok(false);
    }
    let mut messages = vec![StatusMessage {
        title: NOT_ALL_IMPORTED.to_owned(),
        messages: Vec::new(),
    }];
    let mut not_imported: Vec<&MusicImportResult> = results
        .iter()
        .filter(|result| result.result_type() != MusicImportResultType::Imported)
        .collect();
    if not_imported.is_empty() {
        return block(pool, tracked, messages).await;
    }
    // Lidarr marks it failed so it isn't tried again, and says so in the
    // albums' history.
    not_imported.sort_by(|left, right| left.decision.file.path.cmp(&right.decision.file.path));
    messages.extend(not_imported.iter().map(|result| StatusMessage {
        title: file_name(&result.decision.file.path),
        messages: result.errors.clone(),
    }));
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    // A queue action taken meanwhile stands, with no history or notice
    // saying otherwise.
    if !downloads::set_import_outcome(
        &mut *transaction,
        tracked,
        TrackedState::ImportFailed,
        "warning",
        &messages,
    )
    .await?
    {
        return Ok(false);
    }
    let status = serde_json::to_string(&messages).unwrap_or_default();
    for history in download_history(
        pool,
        tracked,
        MusicHistoryEvent::AlbumImportIncomplete,
        Some(status),
    )
    .await?
    {
        history.insert(&mut transaction).await?;
    }
    // Lidarr's `AlbumImportIncompleteEvent`: the download's title only;
    // the artist decides which connections hear it.
    if let Some(artist_id) = tracked.artist_id {
        let mut notice = crate::notifications::notice_builder::artist_notice(
            &mut transaction,
            denkeeper_notifications::Event::ImportFailure,
            artist_id,
            &[],
        )
        .await?;
        notice.download_title = Some(tracked.view.title.clone());
        crate::notifications::notice_builder::queue_for_music(&mut transaction, &notice).await?;
    }
    transaction.commit().await?;
    tracing::warn!(title = %tracked.view.title, "music download not imported completely");
    Ok(false)
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// A result's outcome in `download_files`: imported; a track another
/// file brought skipped; else rejected with its reasons.
fn file_outcome(result: &MusicImportResult) -> (&'static str, Vec<String>) {
    match result.result_type() {
        MusicImportResultType::Imported => ("imported", Vec::new()),
        MusicImportResultType::Skipped if result.errors == ["Track has already been imported"] => {
            ("skipped", result.errors.clone())
        }
        _ if result.errors.is_empty() => ("rejected", vec!["Not imported".to_owned()]),
        _ => ("rejected", result.errors.clone()),
    }
}

/// Each file's outcome in `download_files` ([`file_outcome`]). A cue
/// sheet image's is its tracks' (D191): imported when none was
/// rejected, else rejected with each rejected track's reasons.
async fn record_files(
    pool: &PgPool,
    tracked: &TrackedDownload,
    found: &[FoundFile],
    results: &[MusicImportResult],
    cut: &CutImages,
) -> Result<(), sqlx::Error> {
    let mut groups: Vec<(&FoundFile, Vec<&MusicImportResult>)> = Vec::new();
    for result in results {
        let path = Path::new(&result.decision.file.path);
        let source = cut
            .image_of(path)
            .map_or(path, |image| image.image.path.as_path());
        let Some(file) = found.iter().find(|file| file.path == source) else {
            continue;
        };
        match groups.iter_mut().find(|(known, _)| known.path == file.path) {
            Some((_, group)) => group.push(result),
            None => groups.push((file, vec![result])),
        }
    }
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    for (file, group) in groups {
        let outcomes: Vec<(&str, Vec<String>)> =
            group.iter().map(|result| file_outcome(result)).collect();
        let (state, reasons) = if let [only] = outcomes.as_slice() {
            only.clone()
        } else if outcomes.iter().all(|(state, _)| *state != "rejected") {
            let any_imported = outcomes.iter().any(|(state, _)| *state == "imported");
            (
                if any_imported { "imported" } else { "skipped" },
                Vec::new(),
            )
        } else {
            let reasons = group
                .iter()
                .zip(&outcomes)
                .filter(|(_, (state, _))| *state == "rejected")
                .flat_map(|(result, (_, reasons))| {
                    let track = file_name(&result.decision.file.path);
                    reasons
                        .iter()
                        .map(move |reason| format!("{track}: {reason}"))
                })
                .collect();
            ("rejected", reasons)
        };
        let track_file_id = group
            .iter()
            .zip(&outcomes)
            .find(|(_, (state, _))| *state == "imported")
            .and_then(|(result, _)| result.track_file_id);
        downloads::set_download_file(
            &mut transaction,
            &DownloadFile {
                tracked_download_id: tracked.id,
                relative_path: file.relative_path.clone(),
                size: file.size,
                modified: file.modified,
                state: state.to_owned(),
                episode_file_id: None,
                movie_file_id: None,
                // The track file it became, for the download folder
                // cleanup (D181).
                track_file_id: track_file_id.filter(|_| state == "imported"),
                episode_version_file_id: None,
                movie_version_file_id: None,
                reasons,
            },
        )
        .await?;
    }
    transaction.commit().await
}

/// Lidarr's `VerifyImport`: every file imported, or as many tracks as the
/// albums' monitored releases hold, or the history saying each album was
/// imported from this download. Then the download is `imported`, with a
/// `downloadImported` row per album.
pub(crate) async fn verify_import(
    pool: &PgPool,
    tracked: &TrackedDownload,
    results: &[MusicImportResult],
) -> Result<bool, sqlx::Error> {
    let done = all_tracks_imported(pool, tracked, results).await? || {
        let history = music::music_history_of_download(pool, &tracked.view.download_id).await?;
        imported_in_history(&tracked.album_ids, &history)
    };
    if !done {
        return Ok(false);
    }
    mark_imported(pool, tracked).await?;
    Ok(true)
}

/// Lidarr's `allTracksImported`: every file imported, or as many tracks
/// as the download's albums' monitored releases hold (at least one).
pub(crate) async fn all_tracks_imported(
    pool: &PgPool,
    tracked: &TrackedDownload,
    results: &[MusicImportResult],
) -> Result<bool, sqlx::Error> {
    let imported: Vec<&MusicImportResult> = results
        .iter()
        .filter(|result| result.result_type() == MusicImportResultType::Imported)
        .collect();
    let mut expected = 0;
    for album_id in &tracked.album_ids {
        if let Some(facts) = music::album_import_facts(pool, *album_id).await? {
            expected += facts
                .tracks
                .iter()
                .filter(|(_, release, _)| {
                    facts
                        .releases
                        .iter()
                        .any(|(id, monitored)| id == release && *monitored)
                })
                .count();
        }
    }
    let imported_tracks: usize = imported
        .iter()
        .map(|result| result.decision.track_ids.len())
        .sum();
    Ok((!results.is_empty() && imported.len() == results.len())
        || imported_tracks >= expected.max(1))
}

/// The download imported, with Lidarr's `downloadImported` history per
/// album, in one transaction.
pub(crate) async fn mark_imported(
    pool: &PgPool,
    tracked: &TrackedDownload,
) -> Result<(), sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    // A queue action taken meanwhile stands: no `downloadImported` rows
    // for the history to bring the download back as imported (D206).
    if !downloads::set_import_outcome(
        &mut *transaction,
        tracked,
        TrackedState::Imported,
        "ok",
        &[],
    )
    .await?
    {
        return Ok(());
    }
    for history in
        download_history(pool, tracked, MusicHistoryEvent::DownloadImported, None).await?
    {
        history.insert(&mut transaction).await?;
    }
    transaction.commit().await?;
    tracing::info!(title = %tracked.view.title, "music download imported");
    Ok(())
}

/// Lidarr's `TrackedDownloadAlreadyImported.IsImported` over the
/// download's history, newest first: each album's latest row is an
/// import. No history is not imported; no albums is.
fn imported_in_history(album_ids: &[i32], history: &[MusicHistoryRow]) -> bool {
    if history.is_empty() {
        return false;
    }
    album_ids.iter().all(|album_id| {
        history
            .iter()
            .find(|row| row.album_id == Some(*album_id))
            .is_some_and(|row| {
                matches!(
                    row.event_type,
                    MusicHistoryEvent::DownloadImported | MusicHistoryEvent::TrackFileImported
                )
            })
    })
}

/// Lidarr's `downloadImported` or `albumImportIncomplete` rows, one per
/// album of the download: its title's quality and release group, the
/// grab's indexer flags, and for an incomplete import the status
/// messages as JSON.
async fn download_history(
    pool: &PgPool,
    tracked: &TrackedDownload,
    event_type: MusicHistoryEvent,
    status_messages: Option<String>,
) -> Result<Vec<NewMusicHistory>, sqlx::Error> {
    let parsed = parse_album_title(&tracked.view.title);
    let grabs = music::music_grabs_of_download(pool, &tracked.view.download_id).await?;
    let mut data = Map::new();
    if let Some(messages) = status_messages {
        data.insert("statusMessages".to_owned(), Value::from(messages));
    }
    if let Some(group) = parsed
        .as_ref()
        .and_then(|parsed| parsed.release_group.clone())
    {
        data.insert("releaseGroup".to_owned(), Value::from(group));
    }
    if event_type == MusicHistoryEvent::AlbumImportIncomplete
        && let Some(flags) = grabs
            .first()
            .and_then(|grab| grab.data.get("indexerFlags"))
            .and_then(Value::as_str)
    {
        data.insert("indexerFlags".to_owned(), Value::from(flags));
    }
    let quality = parsed.map(|parsed| parsed.quality).unwrap_or_default();
    let mut rows = Vec::new();
    for album_id in &tracked.album_ids {
        let Some(facts) = music::album_import_facts(pool, *album_id).await? else {
            continue;
        };
        rows.push(NewMusicHistory {
            artist_id: facts.artist_id,
            album_id: Some(*album_id),
            track_id: None,
            event_type,
            quality_id: quality.quality.id,
            revision_version: i16::try_from(quality.revision.version).unwrap_or(1),
            revision_real: i16::try_from(quality.revision.real).unwrap_or(0),
            revision_is_repack: quality.revision.is_repack,
            source_title: tracked.view.title.clone(),
            download_id: Some(tracked.view.download_id.clone()),
            data: Value::Object(data.clone()),
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn row(album_id: i32, event_type: MusicHistoryEvent) -> MusicHistoryRow {
        MusicHistoryRow {
            id: 0,
            artist_id: 1,
            album_id: Some(album_id),
            track_id: None,
            event_type,
            date: Utc::now(),
            quality_id: 0,
            revision_version: 1,
            revision_real: 0,
            revision_is_repack: false,
            source_title: String::new(),
            download_id: Some("hash".to_owned()),
            data: Value::Null,
        }
    }

    #[test]
    fn history_says_imported_when_each_albums_latest_row_is_an_import() {
        assert!(!imported_in_history(&[1], &[]), "no history");
        assert!(
            imported_in_history(&[], &[row(1, MusicHistoryEvent::Grabbed)]),
            "no albums"
        );
        let history = [
            row(1, MusicHistoryEvent::TrackFileImported),
            row(2, MusicHistoryEvent::DownloadImported),
            row(1, MusicHistoryEvent::Grabbed),
        ];
        assert!(
            imported_in_history(&[1, 2], &history),
            "each album's latest row an import"
        );
        let history = [
            row(1, MusicHistoryEvent::AlbumImportIncomplete),
            row(1, MusicHistoryEvent::TrackFileImported),
        ];
        assert!(
            !imported_in_history(&[1], &history),
            "the latest row counts"
        );
        assert!(
            !imported_in_history(&[1, 3], &[row(1, MusicHistoryEvent::TrackFileImported)]),
            "an album without history"
        );
    }
}

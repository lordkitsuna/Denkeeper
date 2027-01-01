//! Importing a finished download (upstream's `CompletedDownloadService.Import`
//! with `DownloadedEpisodesImportService` and `ImportApprovedEpisodes`; D8,
//! D28): each file judged, approved ones placed and recorded one transaction
//! each, every outcome kept in `download_files`, and the download `imported`
//! once nothing is left that needs the user.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::downloads::{self, DownloadFile, StatusMessage, TrackedDownload, TrackedState};
use denkeeper_db::history::{self, HistoryEventType, NewHistory};
use denkeeper_db::library::{self, Coverage, ImportedFile, StoredFile};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_organizer::file_name_builder::{self, NameInput};
use denkeeper_organizer::{
    NamingConfig, NamingEpisode, NamingFile, NamingFormat, NamingFormatError,
};
use denkeeper_parser::language::{IsoLanguage, Language};
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::title_parser::parse_title;
use serde_json::{Map, Value, json};

use crate::folders::Folders;
use crate::import::import_decision::{
    FileDecision, ImportContext, Outcome, UpgradeCheck, decide_file_with, not_an_upgrade,
};
use crate::import::media_files::{FoundFile, list_downloaded_video_files, list_other_files};
use crate::import::scene_name;
use crate::import::script_import::{self, ScriptDecision, ScriptOutput};
use crate::import::transfer::{self, Mode, Staged};
use crate::media_info::MediaInfos;
use crate::naming_inputs;
use crate::notifications::notice_builder;
use crate::rejected_files;
use crate::search::series_judge::SeriesJudge;
use denkeeper_notifications::{Event, NoticeDownload, NoticeFile, NoticeRelease};

/// How long a poll's imports wait for other disk work (D264).
pub(crate) const DISK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Each `importPending` download of the client, imported (upstream's
/// `CompletedDownloadService.Import` on every poll); the metadata files
/// take their images from `folders`' covers.
///
/// # Errors
/// A database error; the download stays pending and is tried next poll.
pub async fn process_imports(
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
        match import_download(pool, folders, &tracked).await {
            Ok(true) => imported += 1,
            Ok(false) => {}
            Err(error) => import_failed(pool, &tracked, &error).await?,
        }
    }
    Ok(imported)
}

/// One download's import failing on the database (a constraint, a
/// conflict): logged and shown on the download, which stays
/// `importPending` to be tried again at the next poll, so the client's
/// other downloads and the other clients still go ahead. An error only
/// when even that can't be written, which stops the poll as before.
pub(crate) async fn import_failed(
    pool: &PgPool,
    tracked: &TrackedDownload,
    error: &sqlx::Error,
) -> Result<(), sqlx::Error> {
    tracing::error!(
        download = %tracked.view.title,
        %error,
        "import failed on a database error; trying again at the next poll"
    );
    downloads::set_import_outcome(
        pool,
        tracked,
        TrackedState::ImportPending,
        "warning",
        &[StatusMessage {
            title: tracked.view.title.clone(),
            messages: vec![format!("Import failed: {error}")],
        }],
    )
    .await?;
    Ok(())
}

fn file_row(
    tracked: &TrackedDownload,
    file: &FoundFile,
    state: &str,
    episode_file_id: Option<i32>,
    reasons: Vec<String>,
) -> DownloadFile {
    DownloadFile {
        tracked_download_id: tracked.id,
        relative_path: file.relative_path.clone(),
        size: file.size,
        modified: file.modified,
        state: state.to_owned(),
        episode_file_id,
        movie_file_id: None,
        track_file_id: None,
        episode_version_file_id: None,
        movie_version_file_id: None,
        reasons,
    }
}

/// Why a download linked to a version of another series isn't imported
/// (D192): the main judge would take it for the main version's.
const FOREIGN_VERSION: &str = "Grabbed for an extra version of another series";

pub(crate) async fn block(
    pool: &PgPool,
    tracked: &TrackedDownload,
    messages: Vec<StatusMessage>,
) -> Result<bool, sqlx::Error> {
    downloads::set_import_outcome(
        pool,
        tracked,
        TrackedState::ImportBlocked,
        "warning",
        &messages,
    )
    .await?;
    Ok(false)
}

/// Upstream's `ProcessRejectedDownloadClientFiles`, when a download has
/// no videos to import: a dangerous, executable or user-rejected file
/// fails the download (`failedPending`) if the grab's indexer fails that
/// kind, else blocks it with the reason. False when nothing was found
/// (or the download wasn't grabbed), for the plain "no files" warning.
/// Upstream asks the client for the files; this reads the output folder.
async fn handle_rejected_files(
    pool: &PgPool,
    tracked: &TrackedDownload,
    root: &Path,
) -> Result<bool, sqlx::Error> {
    let grabbed = history::grabbed_history(pool, &tracked.view.download_id).await?;
    let Some(indexer) = grabbed
        .first()
        .and_then(|grab| grab.data.get("indexer")?.as_str().map(str::to_owned))
    else {
        return Ok(false);
    };
    handle_rejected_files_of(
        pool,
        tracked,
        root,
        &indexer,
        denkeeper_profiles::Library::Series,
    )
    .await
}

/// [`handle_rejected_files`] once the grab's indexer is known, the
/// library's indexers deciding whether the download fails.
pub(crate) async fn handle_rejected_files_of(
    pool: &PgPool,
    tracked: &TrackedDownload,
    root: &Path,
    indexer: &str,
    library: denkeeper_profiles::Library,
) -> Result<bool, sqlx::Error> {
    let files = {
        let root = root.to_path_buf();
        tokio::task::spawn_blocking(move || list_other_files(&root))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    };
    let settings = crate::media_settings::media_management(pool).await?;
    let user_rejected = crate::media_settings::rejected_extensions(&settings);
    let Some(found) = rejected_files::rejection(files.iter().map(String::as_str), &user_rejected)
    else {
        return Ok(false);
    };
    let fail_downloads = denkeeper_db::indexers::indexers(pool, library)
        .await?
        .into_iter()
        .find(|row| row.definition.name == indexer)
        .map(|row| rejected_files::fail_downloads(&row.definition.settings));
    let messages = vec![StatusMessage {
        title: tracked.view.title.clone(),
        messages: vec![found.message.clone()],
    }];
    if fail_downloads.is_some_and(|fail| rejected_files::fails(found.kind, &fail)) {
        tracing::info!(title = %tracked.view.title, reason = %found.message, "download holds a rejected file, failing it");
        downloads::set_import_outcome(
            pool,
            tracked,
            TrackedState::FailedPending,
            "warning",
            &messages,
        )
        .await?;
        return Ok(true);
    }
    block(pool, tracked, messages).await?;
    Ok(true)
}

/// Imports one download. True when it is done (`imported`).
///
/// # Errors
/// A database error.
pub async fn import_download(
    pool: &PgPool,
    folders: &Folders,
    tracked: &TrackedDownload,
) -> Result<bool, sqlx::Error> {
    // A season pack replacing its season imports as any download does,
    // equal files replaced (D257, D260).
    let replacement = crate::season_packs::replacement::replacement_of(pool, tracked).await?;
    let done = import_download_with(pool, folders, tracked, UpgradeCheck::Required).await?;
    if done && let Some(replacement) = replacement {
        denkeeper_db::downloads::set_season_replacement_imported(pool, replacement).await?;
    }
    Ok(done)
}

/// [`import_download`], `upgrades` saying whether a file must be an
/// upgrade of the library's. Overridden (a download waiting for removal
/// imported anyway), the files skipped as no upgrade are judged again
/// without that check. A download nothing of which was imported, its
/// files skipped as no upgrade, waits for removal
/// ([`crate::downloads::awaiting_removal`]).
///
/// # Errors
/// A database error.
pub(crate) async fn import_download_with(
    pool: &PgPool,
    folders: &Folders,
    tracked: &TrackedDownload,
    upgrades: UpgradeCheck,
) -> Result<bool, sqlx::Error> {
    let Some(series_id) = tracked.series_id else {
        return Ok(false);
    };
    let Some((series_path, season_folders)) = library::series_location(pool, series_id).await?
    else {
        return Ok(false);
    };
    // A version's download goes to the version's files, judged by its
    // judge (D186); a link to no version of the series is blocked, as a
    // movie's is (D192).
    let version = match library::series_download_versions(pool, &[tracked.id])
        .await?
        .first()
    {
        Some((_, version_id)) => {
            let found = library::series_version(pool, series_id, *version_id).await?;
            if found.is_none() {
                let messages = vec![StatusMessage {
                    title: tracked.view.title.clone(),
                    messages: vec![FOREIGN_VERSION.to_owned()],
                }];
                return block(pool, tracked, messages).await;
            }
            found
        }
        None => None,
    };
    let Some(judge) = SeriesJudge::load_for(pool, series_id, &[], version.clone()).await? else {
        return Ok(false);
    };
    let naming = denkeeper_db::naming_settings::naming_config(pool).await?;
    let quality_titles = naming_inputs::quality_titles(pool).await?;
    let root = PathBuf::from(&tracked.view.output_path);
    let listed = {
        let root = root.clone();
        tokio::task::spawn_blocking(move || list_downloaded_video_files(&root))
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error)))
    };
    let found = match listed {
        Ok(found) => found,
        Err(error) => {
            let message = format!(
                "Import failed, path does not exist or is not accessible by Denkeeper: {} ({error})",
                root.display()
            );
            return block(
                pool,
                tracked,
                vec![StatusMessage {
                    title: tracked.view.title.clone(),
                    messages: vec![message],
                }],
            )
            .await;
        }
    };
    if found.is_empty() {
        if handle_rejected_files(pool, tracked, &root).await? {
            return Ok(false);
        }
        let message = format!(
            "No files found are eligible for import in {}",
            root.display()
        );
        return block(
            pool,
            tracked,
            vec![StatusMessage {
                title: tracked.view.title.clone(),
                messages: vec![message],
            }],
        )
        .await;
    }

    let known = downloads::download_files(pool, tracked.id).await?;
    let grabbed = history::grabbed_history(pool, &tracked.view.download_id).await?;
    let grabbed_episode_ids: Vec<i32> = grabbed.iter().map(|row| row.episode_id).collect();
    let download = parse_title(
        tracked
            .matched_title
            .as_deref()
            .unwrap_or(&tracked.view.title),
    );
    // Upstream's `FolderEpisodeInfo`: the download folder's name; none
    // when the download is the file itself (its relative path is '').
    let folder = found
        .first()
        .filter(|file| !file.relative_path.is_empty())
        .and(root.file_name())
        .and_then(|name| parse_title(&name.to_string_lossy()));
    let mut stored = stored_files(pool, series_id, version.as_ref()).await?;
    let free_space = {
        let path = series_path.clone();
        crate::blocking::run("free space", move || crate::disk::free_space(&path))
            .await
            .flatten()
    };
    let single_file = found.len() == 1;

    // Files already settled from this download stay settled (D8): never
    // rejected again as "already imported". Imported anyway, the ones
    // skipped as no upgrade are judged again.
    let mut pending = Vec::new();
    for file in found.iter().cloned() {
        let settled = known.iter().any(|row| {
            row.relative_path == file.relative_path
                && row.size == file.size
                && row.state != "rejected"
                && !(upgrades == UpgradeCheck::Overridden
                    && row.state == "skipped"
                    && not_an_upgrade(&row.reasons))
        });
        if !settled {
            pending.push(file);
        }
    }

    let mut decisions: Vec<FileDecision> = {
        let working_folders: Vec<String> =
            denkeeper_db::client_settings::download_client_settings(pool)
                .await?
                .download_client_working_folders
                .split('|')
                .map(str::to_owned)
                .collect();
        let media = crate::media_settings::media_management(pool).await?;
        let media_info = MediaInfos::read(
            pending.iter().map(|file| file.path.clone()).collect(),
            Path::new(&series_path),
            media.enable_media_info,
        )
        .await;
        let context = ImportContext {
            minimum_free_space: (!media.skip_free_space_check_when_importing)
                .then(|| crate::media_settings::minimum_free_space_bytes(&media)),
            working_folders: &working_folders,
            judge: &judge,
            files: &stored,
            grabbed_episode_ids: &grabbed_episode_ids,
            download: download.as_ref(),
            folder: folder.as_ref(),
            single_file,
            free_space,
            indexer_flags: grabbed
                .first()
                .and_then(|grab| grab.data.get("indexerFlags")?.as_str())
                .and_then(crate::search::series_judge::indexer_flags_of)
                .unwrap_or(0),
            indexer: tracked.indexer.as_deref(),
            media_info: &media_info,
        };
        pending
            .into_iter()
            .map(|file| decide_file_with(&context, file, upgrades))
            .collect()
    };
    // Upstream's order: files holding more episodes first, then bigger ones.
    decisions.sort_by(|a, b| {
        b.episodes
            .len()
            .cmp(&a.episodes.len())
            .then(b.file.size.cmp(&a.file.size))
    });

    let mut taken: HashSet<i32> = HashSet::new();
    // Dry run (D178): imports planned, the download left pending.
    let mut planned = false;
    for decision in decisions {
        let outcome = match &decision.outcome {
            Outcome::Approved if decision.episode_ids().iter().any(|id| taken.contains(id)) => {
                Outcome::Skipped(vec![
                    "Episode already imported from another file of this download".to_owned(),
                ])
            }
            other => other.clone(),
        };
        match outcome {
            Outcome::Approved => {
                let media = crate::media_settings::media_management(pool).await?;
                let place = Placement {
                    tracked: Some(tracked),
                    mode: download_mode(tracked, media.copy_using_hardlinks)
                        .strict(crate::media_settings::hardlinks_only(pool).await?),
                    source_title: tracked.view.title.clone(),
                    judge: &judge,
                    series_path: &series_path,
                    season_folders,
                    naming: &naming,
                    quality_titles: &quality_titles,
                    download: download.as_ref(),
                    single_file,
                    extras_recursive: Path::new(&tracked.view.output_path).is_dir(),
                    version: version.as_ref(),
                    release_type: None,
                    folders,
                };
                if crate::dry_run::active() {
                    let _ = place.import(pool, &decision, &stored).await?;
                    taken.extend(decision.episode_ids());
                    planned = true;
                    continue;
                }
                match place.import(pool, &decision, &stored).await? {
                    Ok(file_id) => {
                        taken.extend(decision.episode_ids());
                        stored = stored_files(pool, series_id, version.as_ref()).await?;
                        tracing::info!(file = %decision.file.relative_path, file_id, "imported");
                    }
                    Err(reason) => {
                        let mut connection = pool.acquire().await?;
                        downloads::set_download_file(
                            &mut connection,
                            &file_row(tracked, &decision.file, "rejected", None, vec![reason]),
                        )
                        .await?;
                    }
                }
            }
            Outcome::Skipped(reasons) => {
                let mut connection = pool.acquire().await?;
                downloads::set_download_file(
                    &mut connection,
                    &file_row(tracked, &decision.file, "skipped", None, reasons),
                )
                .await?;
            }
            Outcome::Rejected(reasons) => {
                let mut connection = pool.acquire().await?;
                downloads::set_download_file(
                    &mut connection,
                    &file_row(tracked, &decision.file, "rejected", None, reasons),
                )
                .await?;
            }
        }
    }

    if planned {
        return Ok(false);
    }
    // D8: done when every file is settled and none needs the user.
    let rows = downloads::download_files(pool, tracked.id).await?;
    let mut messages = Vec::new();
    for file in &found {
        match rows
            .iter()
            .find(|row| row.relative_path == file.relative_path)
        {
            Some(row) if row.state == "rejected" => messages.push(StatusMessage {
                title: display_name(file),
                messages: row.reasons.clone(),
            }),
            Some(_) => {}
            None => messages.push(StatusMessage {
                title: display_name(file),
                messages: vec!["Not processed".to_owned()],
            }),
        }
    }
    if messages.is_empty()
        && let Some(waiting) = crate::downloads::awaiting_removal::waiting_messages(&rows, &found)
    {
        crate::downloads::awaiting_removal::wait_for_removal(pool, tracked, &waiting).await?;
        return Ok(false);
    }
    if messages.is_empty() {
        let imported_ids: HashSet<i32> = rows
            .iter()
            .filter(|row| row.state == "imported")
            .filter_map(|row| row.episode_file_id)
            .collect();
        let files: Vec<&StoredFile> = stored
            .iter()
            .filter(|file| imported_ids.contains(&file.id))
            .collect();
        let client_type = downloads::download_client(pool, tracked.download_client_id)
            .await?
            .map(|client| client.definition.implementation);
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        // A queue action taken meanwhile stands; the files are in the
        // library all the same, so their notice goes out.
        let written = downloads::set_import_outcome(
            &mut *transaction,
            tracked,
            TrackedState::Imported,
            "ok",
            &[],
        )
        .await?;
        if !files.is_empty() {
            let notice = import_complete_notice(
                &mut transaction,
                tracked,
                series_id,
                Path::new(&series_path),
                &files,
                &grabbed,
                client_type,
            )
            .await?;
            notice_builder::queue(&mut transaction, &notice).await?;
        }
        transaction.commit().await?;
        if written {
            tracing::info!(title = %tracked.view.title, "download imported");
        }
        Ok(written)
    } else {
        block(pool, tracked, messages).await
    }
}

/// Upstream's `DownloadCompletedEvent` notice: every file the download
/// gave, where it came from and where it went.
pub(crate) async fn import_complete_notice(
    connection: &mut sqlx::PgConnection,
    tracked: &TrackedDownload,
    series_id: i32,
    series_path: &Path,
    files: &[&StoredFile],
    grabbed: &[denkeeper_db::history::HistoryEntry],
    client_type: Option<String>,
) -> Result<denkeeper_notifications::Notice, sqlx::Error> {
    let mut episode_ids: Vec<i32> = files
        .iter()
        .flat_map(|file| file.episode_ids.iter().copied())
        .collect();
    episode_ids.sort_unstable();
    episode_ids.dedup();
    let mut notice =
        notice_builder::series_notice(connection, Event::ImportComplete, series_id, &episode_ids)
            .await?;
    notice.files = files
        .iter()
        .map(|file| notice_builder::stored_notice_file(series_path, file))
        .collect();
    let paths: Vec<String> = notice.files.iter().map(|file| file.path.clone()).collect();
    notice.destination_path = notice_builder::common_folder(&paths);
    notice.source_path = Some(tracked.view.output_path.clone());
    notice.release = Some(notice_builder::download_release(
        &tracked.view.title,
        tracked.indexer.as_deref(),
        tracked.view.total_size,
        grabbed,
    ));
    notice.download = Some(NoticeDownload {
        client: Some(tracked.download_client_name.clone()),
        client_type,
        download_id: Some(tracked.view.download_id.clone()),
    });
    Ok(notice)
}

pub(crate) fn display_name(file: &FoundFile) -> String {
    file.path.file_name().map_or_else(
        || file.relative_path.clone(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Upstream's `MediaFileDeletionService` on a file an import replaced
/// (`EpisodeFileDeletedEvent`, reason `Upgrade` or `ManualOverride`):
/// with "Delete Empty Folders" on, the
/// folders under `folder` left empty go, and `folder` itself when nothing
/// is left in it (D93). Without this an old season folder stays empty
/// until the next scan.
pub(crate) async fn remove_folders_left_empty(
    media: &MediaManagementSettingsResource,
    folder: PathBuf,
) {
    if !media.delete_empty_folders {
        return;
    }
    crate::blocking::run("remove empty series folder", move || {
        crate::import::file_attributes::remove_empty_series_folder(&folder);
    })
    .await;
}

/// Upstream's `CopyUsingHardlinks`: a usenet download's files are moved;
/// a torrent's keep seeding from a hardlink, else a copy (D54).
pub(crate) fn download_mode(tracked: &TrackedDownload, copy_using_hardlinks: bool) -> Mode {
    if tracked.protocol == denkeeper_profiles::DownloadProtocol::Usenet {
        Mode::Move
    } else if copy_using_hardlinks {
        Mode::HardlinkOrCopy
    } else {
        Mode::Copy
    }
}

/// Radarr's and Lidarr's `GetCleanedUpFolderName`: a download folder's
/// name without the clients' `_UNPACK_` and `_FAILED_` markers.
pub(crate) fn cleaned_folder_name(name: &str) -> String {
    name.replace("_UNPACK_", "").replace("_FAILED_", "")
}

/// The files an import replaces or counts as present: the main
/// version's, or an extra version's in the same shape (D186).
pub(crate) async fn stored_files(
    pool: &PgPool,
    series_id: i32,
    version: Option<&library::SeriesVersionRow>,
) -> Result<Vec<StoredFile>, sqlx::Error> {
    let Some(version) = version else {
        return library::series_files(pool, series_id).await;
    };
    Ok(
        library::episode_version_files(pool, series_id, Some(version.id))
            .await?
            .into_iter()
            .map(|file| StoredFile {
                id: file.id,
                relative_path: file.relative_path,
                size: file.size,
                release_group: file.release_group,
                quality: file.quality,
                episode_ids: file.episode_ids,
            })
            .collect(),
    )
}

/// Where and how an approved file goes.
pub(crate) struct Placement<'a> {
    /// The download it comes from; `None` for a manual import of files no
    /// download holds (D63).
    pub tracked: Option<&'a TrackedDownload>,
    pub mode: Mode,
    /// History's source title: the download's title, or the file's name.
    pub source_title: String,
    pub judge: &'a SeriesJudge,
    pub series_path: &'a str,
    pub season_folders: bool,
    pub naming: &'a NamingConfig,
    pub quality_titles: &'a HashMap<i32, String>,
    /// The download's title, parsed, and whether it holds one video file
    /// (for the scene name).
    pub download: Option<&'a ParsedEpisodeInfo>,
    pub single_file: bool,
    /// Extras are looked for in the source's subfolders too: the file came
    /// from a folder of its own (D69).
    pub extras_recursive: bool,
    /// The extra version imported for (D186): its own files, named as the
    /// main ones with its ending, without extras, metadata files, the
    /// import script or connections' notices; `None` for the main one.
    pub version: Option<&'a library::SeriesVersionRow>,
    /// The release type the user chose in a manual import (upstream's
    /// `ManualImportFile.ReleaseType`), one of
    /// [`ReleaseType::as_str`](denkeeper_parser::parsed_episode_info::ReleaseType::as_str)'s
    /// names; `None` keeps the parsed one, as upstream's
    /// `LocalEpisode.ToEpisodeFile` does for `Unknown`.
    pub release_type: Option<&'static str>,
    /// The covers the metadata files copy.
    pub folders: &'a Folders,
}

impl Placement<'_> {
    /// Places and records the file. `Ok(Err(reason))` when the file couldn't
    /// be placed (the download is blocked with that reason).
    pub(crate) async fn import(
        &self,
        pool: &PgPool,
        decision: &FileDecision,
        stored: &[StoredFile],
    ) -> Result<Result<i32, String>, sqlx::Error> {
        let episode_ids = decision.episode_ids();
        let relative_path = match self.relative_path(decision, &episode_ids) {
            Ok(path) => match self.version {
                Some(version) => crate::import::movie_rename::versioned_path(&path, &version.name),
                None => path,
            },
            Err(error) => return Ok(Err(error.to_string())),
        };
        let destination = Path::new(self.series_path).join(&relative_path);
        let replaced: Vec<&StoredFile> = stored
            .iter()
            .filter(|file| file.episode_ids.iter().any(|id| episode_ids.contains(id)))
            .collect();
        let replaced_here = replaced
            .iter()
            .any(|file| file.relative_path == relative_path);
        if destination.exists() && !replaced_here {
            return Ok(Err(format!(
                "A file already exists at {}",
                destination.display()
            )));
        }
        if crate::dry_run::active() {
            return Ok(Err(crate::dry_run::plan_import(
                pool,
                denkeeper_profiles::Library::Series,
                &self.judge.info.title,
                &decision.file.path,
                &destination,
            )
            .await));
        }
        let media = crate::media_settings::media_management(pool).await?;
        let mode = self.mode;
        let bin = media.recycle_bin.clone();
        let series_folder = std::path::PathBuf::from(&self.series_path);
        let source = decision.file.path.clone();
        // Upstream's script import (D96): the script may place the file
        // itself; `None` when it isn't used or deferred the move.
        let script = match script_import::configured(&media).filter(|_| self.version.is_none()) {
            None => None,
            Some(script) => {
                let environment = self
                    .script_environment(pool, decision, &source, &destination, &replaced)
                    .await?;
                let ran = script_import::run_in_background(
                    script,
                    source.clone(),
                    destination.clone(),
                    environment,
                )
                .await;
                match ran {
                    Ok(output) if output.decision == ScriptDecision::DeferMove => None,
                    Ok(output) => Some(output),
                    Err(error) => return Ok(Err(error)),
                }
            }
        };
        if let Some(output) = &script {
            return self
                .import_scripted(pool, decision, output, &relative_path, &replaced)
                .await;
        }
        let reflinks = crate::media_settings::use_reflinks(pool).await?;
        // The folders this import makes get the permissions (D93).
        let staged =
            match Staged::stage(&series_folder, &source, &destination, mode, reflinks).await {
                Ok(staged) => staged,
                Err(error) => {
                    return Ok(Err(format!(
                        "Couldn't place the file in {}: {error}",
                        destination.display()
                    )));
                }
            };
        // The replaced files' extras go with them (D69); their rows go
        // with the files' rows.
        let replaced_ids: Vec<i32> = replaced.iter().map(|file| file.id).collect();
        let old_extras = if replaced_ids.is_empty() || self.version.is_some() {
            Vec::new()
        } else {
            library::episode_files_extras(pool, &replaced_ids).await?
        };
        let (file_id, transaction) = staged
            .recorded(self.record(pool, decision, &relative_path, &replaced))
            .await?;
        let extras_bin = media.recycle_bin.clone();
        let old_series_folder = PathBuf::from(&self.series_path);
        let (same_name, old): (Vec<PathBuf>, Vec<PathBuf>) = replaced
            .iter()
            .map(|file| Path::new(self.series_path).join(&file.relative_path))
            .partition(|path| *path == destination);
        // The file takes its name before the record is committed, so an
        // import is never recorded without its file in place.
        let named = staged
            .name_and_commit(
                !same_name.is_empty(),
                transaction,
                "imported file in place but not recorded",
            )
            .await?;
        let aside = match named {
            Ok(aside) => aside,
            Err(error) => {
                return Ok(Err(format!(
                    "Couldn't name the file {}: {error}",
                    destination.display()
                )));
            }
        };
        let made_folders = staged.made_folders;
        let finished = tokio::task::spawn_blocking(move || {
            transfer::remove_moved_source(&source, &destination, mode);
            // The replaced file of the same name to the recycle bin, now
            // that the import is recorded.
            if let Some(aside) = aside {
                let relative = destination
                    .strip_prefix(&series_folder)
                    .map(|relative| relative.to_string_lossy().into_owned())
                    .unwrap_or_default();
                aside.recycle(
                    &bin,
                    &crate::import::recycle_bin::subfolder(&series_folder, &relative),
                );
            }
            // Upgraded files go to the recycle bin when there is one (D54).
            for path in &old {
                let relative = path
                    .strip_prefix(&series_folder)
                    .map(|relative| relative.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let subfolder = crate::import::recycle_bin::subfolder(&series_folder, &relative);
                if let Err(error) = crate::import::recycle_bin::recycle_file(&bin, path, &subfolder)
                {
                    tracing::warn!(path = %path.display(), %error, "replaced file not deleted");
                }
            }
        })
        .await;
        if finished.is_ok() {
            // Upstream's file date and permissions after the move (D93).
            let air_date_utc = decision
                .episode_ids()
                .iter()
                .filter_map(|id| self.judge.episodes.get(id))
                .min_by_key(|episode| (episode.season_number, episode.episode_number))
                .and_then(|episode| episode.air_date_utc);
            let placed_file = Path::new(self.series_path).join(&relative_path);
            let settings = media.clone();
            crate::blocking::run("set placed file attributes", move || {
                crate::import::file_attributes::after_placing(
                    &settings,
                    &placed_file,
                    air_date_utc,
                    &made_folders,
                );
            })
            .await;
        }
        if !old_extras.is_empty() {
            crate::blocking::run("recycle episode extras", move || {
                crate::import::extra_files::recycle_extras(
                    &extras_bin,
                    &old_series_folder,
                    &old_extras,
                );
            })
            .await;
        }
        if !replaced.is_empty() {
            remove_folders_left_empty(&media, PathBuf::from(self.series_path)).await;
        }
        if self.version.is_some() {
            return Ok(Ok(file_id));
        }
        let season_number = decision
            .episode_ids()
            .first()
            .and_then(|id| self.judge.episodes.get(id))
            .map(|episode| episode.season_number);
        let extras = crate::import::extra_files::ExtrasSource {
            series_id: self.judge.info.id,
            series_path: self.series_path,
            episode_file_id: file_id,
            episode_relative_path: &relative_path,
            season_number,
            source_video: &decision.file.path,
            recursive: self.extras_recursive,
            read_only: mode != Mode::Move,
            copy_using_hardlinks: media.copy_using_hardlinks,
            file_info: decision.parsed.as_ref(),
        };
        if let Err(error) = crate::import::extra_files::import_extras(pool, &extras).await {
            tracing::warn!(%error, "extra files not recorded");
        }
        // Then the metadata consumers' files (D71).
        if let Err(error) =
            crate::metadata_files::write_imported(pool, self.folders, self.judge.info.id, file_id)
                .await
        {
            tracing::warn!(%error, "metadata files not written");
        }
        Ok(Ok(file_id))
    }

    /// The file the script placed (upstream's `MoveComplete`), renamed to
    /// the naming settings' path when it asked (`RenameRequested`), then
    /// recorded as any import. The rename is an import's (D181): placed
    /// beside the name, recorded, named, a replaced file of that name set
    /// aside and recycled after the commit. Its extras: those the script
    /// named are found by a look at the series folder (D87); the source's
    /// are imported unless it said `[PreventExtraImport]`.
    async fn import_scripted(
        &self,
        pool: &PgPool,
        decision: &FileDecision,
        output: &ScriptOutput,
        named_path: &str,
        replaced: &[&StoredFile],
    ) -> Result<Result<i32, String>, sqlx::Error> {
        let series_folder = PathBuf::from(self.series_path);
        let destination = series_folder.join(named_path);
        let scripted = output
            .media_file
            .clone()
            .unwrap_or_else(|| destination.clone());
        let rename = output.decision == ScriptDecision::RenameRequested && scripted != destination;
        let placed = if rename {
            destination.clone()
        } else {
            scripted.clone()
        };
        let Ok(relative) = placed.strip_prefix(&series_folder) else {
            return Ok(Err(format!(
                "Script output media file is outside the series folder: {}",
                placed.display()
            )));
        };
        let relative_path = relative.to_string_lossy().into_owned();
        if let Err(error) = script_import::check_placed(&scripted).await {
            return Ok(Err(error));
        }
        let media = crate::media_settings::media_management(pool).await?;
        let replaced_ids: Vec<i32> = replaced.iter().map(|file| file.id).collect();
        let old_extras = if replaced_ids.is_empty() {
            Vec::new()
        } else {
            library::episode_files_extras(pool, &replaced_ids).await?
        };
        let (file_id, aside) = if rename {
            let renamed = |error: std::io::Error| {
                format!(
                    "Couldn't rename {} to {}: {error}",
                    scripted.display(),
                    destination.display()
                )
            };
            let staged =
                match Staged::stage(&series_folder, &scripted, &destination, Mode::Move, false)
                    .await
                {
                    Ok(staged) => staged,
                    Err(error) => return Ok(Err(renamed(error))),
                };
            let (file_id, transaction) = staged
                .recorded(self.record(pool, decision, &relative_path, replaced))
                .await?;
            let replaced_here = replaced
                .iter()
                .any(|file| file.relative_path == relative_path);
            let named = staged
                .name_and_commit(
                    replaced_here,
                    transaction,
                    "script's file renamed but not recorded",
                )
                .await?;
            match named {
                Ok(aside) => (file_id, aside),
                Err(error) => return Ok(Err(renamed(error))),
            }
        } else {
            let (file_id, transaction) = self
                .record(pool, decision, &relative_path, replaced)
                .await?;
            transaction.commit().await?;
            (file_id, None)
        };
        let old: Vec<PathBuf> = replaced
            .iter()
            .filter(|file| file.relative_path != relative_path)
            .map(|file| series_folder.join(&file.relative_path))
            .collect();
        let air_date_utc = decision
            .episode_ids()
            .iter()
            .filter_map(|id| self.judge.episodes.get(id))
            .min_by_key(|episode| (episode.season_number, episode.episode_number))
            .and_then(|episode| episode.air_date_utc);
        {
            let (series_folder, settings) = (series_folder.clone(), media.clone());
            let named_relative = relative_path.clone();
            crate::blocking::run("recycle replaced episode files", move || {
                if rename {
                    transfer::remove_moved_source(&scripted, &placed, Mode::Move);
                }
                // The replaced file of the same name, now that the import
                // is recorded.
                if let Some(aside) = aside {
                    aside.recycle(
                        &settings.recycle_bin,
                        &crate::import::recycle_bin::subfolder(&series_folder, &named_relative),
                    );
                }
                for path in old {
                    let relative = path
                        .strip_prefix(&series_folder)
                        .map(|relative| relative.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let subfolder =
                        crate::import::recycle_bin::subfolder(&series_folder, &relative);
                    if let Err(error) = crate::import::recycle_bin::recycle_file(
                        &settings.recycle_bin,
                        &path,
                        &subfolder,
                    ) {
                        tracing::warn!(path = %path.display(), %error, "replaced file not deleted");
                    }
                }
                crate::import::file_attributes::after_placing(
                    &settings,
                    &placed,
                    air_date_utc,
                    &[],
                );
                crate::import::extra_files::recycle_extras(
                    &settings.recycle_bin,
                    &series_folder,
                    &old_extras,
                );
            })
            .await;
        }
        if !replaced.is_empty() {
            remove_folders_left_empty(&media, series_folder.clone()).await;
        }
        if !output.extra_files.is_empty()
            && let Err(error) = crate::import::existing_extras::import_existing_extras(
                pool,
                self.judge.info.id,
                &series_folder,
            )
            .await
        {
            tracing::warn!(%error, "script's extra files not recorded");
        }
        if output.import_extras {
            let season_number = decision
                .episode_ids()
                .first()
                .and_then(|id| self.judge.episodes.get(id))
                .map(|episode| episode.season_number);
            let extras = crate::import::extra_files::ExtrasSource {
                series_id: self.judge.info.id,
                series_path: self.series_path,
                episode_file_id: file_id,
                episode_relative_path: &relative_path,
                season_number,
                source_video: &decision.file.path,
                recursive: self.extras_recursive,
                read_only: self.mode != Mode::Move,
                copy_using_hardlinks: media.copy_using_hardlinks,
                file_info: decision.parsed.as_ref(),
            };
            if let Err(error) = crate::import::extra_files::import_extras(pool, &extras).await {
                tracing::warn!(%error, "extra files not recorded");
            }
        }
        if let Err(error) =
            crate::metadata_files::write_imported(pool, self.folders, self.judge.info.id, file_id)
                .await
        {
            tracing::warn!(%error, "metadata files not written");
        }
        Ok(Ok(file_id))
    }

    /// Upstream's `Sonarr_*` script environment. Without media info the
    /// `MediaInfo` variables are left out, as upstream does when it has
    /// none; the recycle bin paths are empty (files are recycled after
    /// the script here).
    async fn script_environment(
        &self,
        pool: &PgPool,
        decision: &FileDecision,
        source: &Path,
        destination: &Path,
        replaced: &[&StoredFile],
    ) -> Result<Vec<(String, String)>, sqlx::Error> {
        let episode_ids = decision.episode_ids();
        let mut connection = pool.acquire().await?;
        let notice = notice_builder::series_notice(
            &mut connection,
            Event::Download,
            self.judge.info.id,
            &episode_ids,
        )
        .await?;
        drop(connection);
        let series = notice.series.unwrap_or_default();
        let episodes: Vec<_> = episode_ids
            .iter()
            .filter_map(|id| self.judge.episodes.get(id))
            .collect();
        let joined = |separator: &str, values: Vec<String>| values.join(separator);
        let (client_name, client_type, download_id) = match self.tracked {
            Some(tracked) => (
                tracked.download_client_name.clone(),
                downloads::download_clients(pool, denkeeper_profiles::Library::Series)
                    .await?
                    .into_iter()
                    .find(|client| client.id == tracked.download_client_id)
                    .map(|client| client.definition.implementation)
                    .unwrap_or_default(),
                tracked.view.download_id.clone(),
            ),
            None => (String::new(), String::new(), String::new()),
        };
        let application_url = script_import::application_url(pool).await?;
        let mode = script_import::transfer_mode_name(self.mode);
        let mut environment = vec![
            ("Sonarr_SourcePath", source.to_string_lossy().into_owned()),
            (
                "Sonarr_DestinationPath",
                destination.to_string_lossy().into_owned(),
            ),
            (
                "Sonarr_InstanceName",
                crate::notifications::delivery::INSTANCE_NAME.to_owned(),
            ),
            ("Sonarr_ApplicationUrl", application_url),
            ("Sonarr_TransferMode", mode.to_owned()),
            ("Sonarr_Series_Id", self.judge.info.id.to_string()),
            ("Sonarr_Series_Title", self.judge.info.title.clone()),
            ("Sonarr_Series_TitleSlug", series.title_slug.clone()),
            ("Sonarr_Series_Path", self.series_path.to_owned()),
            (
                "Sonarr_Series_TvdbId",
                self.judge.info.tvdb_id.unwrap_or(0).to_string(),
            ),
            (
                "Sonarr_Series_TvMazeId",
                self.judge.info.tvmaze_id.unwrap_or(0).to_string(),
            ),
            (
                "Sonarr_Series_TmdbId",
                self.judge.info.tmdb_id.unwrap_or(0).to_string(),
            ),
            (
                "Sonarr_Series_ImdbId",
                self.judge.info.imdb_id.clone().unwrap_or_default(),
            ),
            ("Sonarr_Series_Type", series_type_name(&series.series_type)),
            (
                "Sonarr_Series_OriginalLanguage",
                self.judge
                    .info
                    .original_language
                    .as_deref()
                    .and_then(IsoLanguage::find)
                    .map(|language| language.three_letter_code.to_owned())
                    .unwrap_or_default(),
            ),
            ("Sonarr_Series_Genres", series.genres.join("|")),
            ("Sonarr_Series_Tags", series.tags.join("|")),
            (
                "Sonarr_EpisodeFile_EpisodeCount",
                episodes.len().to_string(),
            ),
            (
                "Sonarr_EpisodeFile_EpisodeIds",
                joined(
                    ",",
                    episodes
                        .iter()
                        .map(|episode| episode.id.to_string())
                        .collect(),
                ),
            ),
            (
                "Sonarr_EpisodeFile_SeasonNumber",
                episodes
                    .first()
                    .map(|episode| episode.season_number.to_string())
                    .unwrap_or_default(),
            ),
            (
                "Sonarr_EpisodeFile_EpisodeNumbers",
                joined(
                    ",",
                    episodes
                        .iter()
                        .map(|episode| episode.episode_number.to_string())
                        .collect(),
                ),
            ),
            (
                "Sonarr_EpisodeFile_EpisodeAirDates",
                joined(
                    ",",
                    episodes
                        .iter()
                        .map(|episode| {
                            episode
                                .air_date
                                .map(|date| date.to_string())
                                .unwrap_or_default()
                        })
                        .collect(),
                ),
            ),
            (
                "Sonarr_EpisodeFile_EpisodeAirDatesUtc",
                joined(
                    ",",
                    episodes
                        .iter()
                        .map(|episode| {
                            episode
                                .air_date_utc
                                .map(|date| date.to_rfc3339())
                                .unwrap_or_default()
                        })
                        .collect(),
                ),
            ),
            (
                "Sonarr_EpisodeFile_EpisodeTitles",
                joined(
                    "|",
                    episodes
                        .iter()
                        .map(|episode| episode.title.clone().unwrap_or_default())
                        .collect(),
                ),
            ),
            (
                "Sonarr_EpisodeFile_EpisodeOverviews",
                joined(
                    "|",
                    episodes
                        .iter()
                        .map(|episode| episode.overview.clone().unwrap_or_default())
                        .collect(),
                ),
            ),
            (
                "Sonarr_EpisodeFile_Quality",
                decision.quality.quality.name.to_owned(),
            ),
            (
                "Sonarr_EpisodeFile_QualityVersion",
                decision.quality.revision.version.to_string(),
            ),
            (
                "Sonarr_EpisodeFile_ReleaseGroup",
                decision
                    .parsed
                    .as_ref()
                    .and_then(|parsed| parsed.release_group.clone())
                    .unwrap_or_default(),
            ),
            (
                "Sonarr_EpisodeFile_SceneName",
                self.scene_name(decision).unwrap_or_default(),
            ),
            ("Sonarr_Download_Client", client_name),
            ("Sonarr_Download_Client_Type", client_type),
            ("Sonarr_Download_Id", download_id),
            (
                "Sonarr_EpisodeFile_CustomFormat",
                joined(
                    "|",
                    decision
                        .custom_formats
                        .iter()
                        .map(|(_, name)| name.clone())
                        .collect(),
                ),
            ),
            (
                "Sonarr_EpisodeFile_CustomFormatScore",
                decision.format_score.to_string(),
            ),
        ];
        if !replaced.is_empty() {
            environment.push((
                "Sonarr_DeletedRelativePaths",
                joined(
                    "|",
                    replaced
                        .iter()
                        .map(|file| file.relative_path.clone())
                        .collect(),
                ),
            ));
            environment.push((
                "Sonarr_DeletedPaths",
                joined(
                    "|",
                    replaced
                        .iter()
                        .map(|file| {
                            Path::new(self.series_path)
                                .join(&file.relative_path)
                                .to_string_lossy()
                                .into_owned()
                        })
                        .collect(),
                ),
            ));
            environment.push((
                "Sonarr_DeletedRecycleBinPaths",
                vec![""; replaced.len()].join("|"),
            ));
        }
        Ok(environment
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect())
    }

    fn scene_name(&self, decision: &FileDecision) -> Option<String> {
        scene_name::scene_name(&decision.file.path, self.download, self.single_file)
    }

    /// The file's row as the decision gives it (upstream's
    /// `LocalEpisode.ToEpisodeFile`), at `relative_path`.
    fn imported_file(&self, decision: &FileDecision, relative_path: &str) -> ImportedFile {
        let parsed = decision.parsed.as_ref();
        let languages = if decision.languages.is_empty() {
            json!([Language::UNKNOWN])
        } else {
            json!(decision.languages)
        };
        let release_type = self
            .release_type
            .unwrap_or_else(|| parsed.map_or("unknown", |parsed| parsed.release_type().as_str()));
        ImportedFile {
            series_id: self.judge.info.id,
            relative_path: relative_path.to_owned(),
            size: decision.file.size,
            scene_name: self.scene_name(decision),
            release_group: parsed.and_then(|parsed| parsed.release_group.clone()),
            original_file_path: Some(decision.file.path.to_string_lossy().into_owned()),
            release_type: release_type.to_owned(),
            indexer_flags: decision.indexer_flags,
            indexer: self.tracked.and_then(|tracked| tracked.indexer.clone()),
            quality: json!(decision.quality),
            languages,
            media_info: decision.stored_media_info(),
            coverage: decision
                .episodes
                .iter()
                .map(|held| Coverage {
                    episode_id: held.episode_id,
                    part: held.part,
                })
                .collect(),
        }
    }

    /// Upstream's `ImportApprovedEpisodes.Import` with `newDownload` false,
    /// as `ManualImportService.Execute` imports a file already in the
    /// series folder that no download holds: recorded where it is, not
    /// moved or renamed, without extras, metadata files, an import history
    /// event or a Download notice (`HistoryService` and
    /// `NotificationService` skip what isn't a new download). The rows of
    /// the files at its path go as `ManualOverride`: no history, an
    /// `EpisodeFileDelete` notice for each that held episodes. The files
    /// elsewhere that held its episodes lose their rows too (an episode has
    /// one file here) but stay on disk, as upstream leaves them unlinked.
    /// `Ok(Err(reason))` when the file isn't inside the series folder.
    pub(crate) async fn record_in_place(
        &self,
        pool: &PgPool,
        decision: &FileDecision,
        stored: &[StoredFile],
    ) -> Result<Result<i32, String>, sqlx::Error> {
        let Ok(relative) = decision.file.path.strip_prefix(self.series_path) else {
            return Ok(Err(format!(
                "{} is outside the series folder",
                decision.file.path.display()
            )));
        };
        // Planned (D178): a manual import fails as "not done", and the
        // rows of the files it would replace stay with their files.
        if crate::dry_run::active() {
            return Ok(Err(crate::dry_run::plan_import(
                pool,
                denkeeper_profiles::Library::Series,
                &self.judge.info.title,
                &decision.file.path,
                &decision.file.path,
            )
            .await));
        }
        let relative_path = relative.to_string_lossy().into_owned();
        let episode_ids = decision.episode_ids();
        let replaced_ids: Vec<i32> = stored
            .iter()
            .filter(|file| {
                file.relative_path == relative_path
                    || file.episode_ids.iter().any(|id| episode_ids.contains(id))
            })
            .map(|file| file.id)
            .collect();
        let new = self.imported_file(decision, &relative_path);
        let mut transaction = pool.begin().await?;
        let file_id = library::replace_episode_files(&mut transaction, &replaced_ids, &new).await?;
        let series_path = Path::new(self.series_path);
        for old in stored
            .iter()
            .filter(|old| old.relative_path == relative_path && !old.episode_ids.is_empty())
        {
            let mut deleted = notice_builder::series_notice(
                &mut transaction,
                Event::EpisodeFileDelete,
                self.judge.info.id,
                &old.episode_ids,
            )
            .await?;
            deleted.file = Some(notice_builder::stored_notice_file(series_path, old));
            deleted.delete_reason = Some("ManualOverride".to_owned());
            notice_builder::queue(&mut transaction, &deleted).await?;
        }
        transaction.commit().await?;
        tracing::info!(
            series_id = self.judge.info.id,
            file = %relative_path,
            "episode file recorded in place"
        );
        Ok(Ok(file_id))
    }

    /// Upstream's `BuildFilePath` under the series folder: the naming
    /// settings' name and season folder (D43).
    fn relative_path(
        &self,
        decision: &FileDecision,
        episode_ids: &[i32],
    ) -> Result<String, NamingFormatError> {
        let series = naming_inputs::naming_series(&self.judge.info);
        let episodes: Vec<NamingEpisode> = episode_ids
            .iter()
            .filter_map(|id| self.judge.episodes.get(id))
            .map(naming_inputs::naming_episode)
            .collect();
        let parsed = decision.parsed.as_ref();
        let file = NamingFile {
            id: 0,
            scene_name: self.scene_name(decision),
            relative_path: None,
            path: Some(decision.file.path.to_string_lossy().into_owned()),
            release_group: parsed.and_then(|parsed| parsed.release_group.clone()),
            release_hash: parsed.and_then(|parsed| parsed.release_hash.clone()),
            quality_title: self
                .quality_titles
                .get(&decision.quality.quality.id)
                .cloned()
                .unwrap_or_else(|| decision.quality.quality.name.to_owned()),
            revision_version: decision.quality.revision.version,
            revision_real: decision.quality.revision.real,
        };
        let formats: Vec<NamingFormat> = decision
            .custom_formats
            .iter()
            .map(|(id, name)| NamingFormat {
                name: name.clone(),
                include_when_renaming: self
                    .judge
                    .formats
                    .iter()
                    .any(|format| format.id == *id && format.include_when_renaming),
            })
            .collect();
        let extension = decision
            .file
            .path
            .extension()
            .map(|extension| format!(".{}", extension.to_string_lossy()))
            .unwrap_or_default();
        let input = NameInput {
            config: self.naming,
            series: &series,
            episodes: &episodes,
            file: &file,
            formats: &formats,
        };
        let root = self.series_path.trim_end_matches('/');
        let path =
            file_name_builder::build_file_path(&input, root, self.season_folders, &extension)?;
        Ok(path
            .strip_prefix(root)
            .unwrap_or(&path)
            .trim_start_matches('/')
            .to_owned())
    }

    /// One transaction: replaced files out, the new one in with its
    /// coverage, history and the download file row. Returned uncommitted,
    /// for the caller to commit once the file has its name.
    async fn record(
        &self,
        pool: &PgPool,
        decision: &FileDecision,
        relative_path: &str,
        replaced: &[&StoredFile],
    ) -> Result<(i32, sqlx::Transaction<'static, sqlx::Postgres>), sqlx::Error> {
        let tracked = self.tracked;
        let new = self.imported_file(decision, relative_path);
        let quality = new.quality.clone();
        let languages = new.languages.clone();
        let release_group = new.release_group.clone();
        let release_type = new.release_type.clone();
        let client = match tracked {
            Some(tracked) => downloads::download_client(pool, tracked.download_client_id)
                .await?
                .map(|client| client.definition.implementation),
            None => None,
        };
        let client_type = client.clone();
        let mut transaction = pool.begin().await?;
        let replaced_ids: Vec<i32> = replaced.iter().map(|file| file.id).collect();
        let file_id = match self.version {
            None => library::replace_episode_files(&mut transaction, &replaced_ids, &new).await?,
            Some(version) => {
                library::replace_episode_version_files(
                    &mut transaction,
                    version.id,
                    &replaced_ids,
                    &new,
                )
                .await?
            }
        };
        // A version's history is linked to it (D186).
        let mut history_ids: Vec<i32> = Vec::new();
        for old in replaced {
            let mut data = Map::new();
            data.insert("reason".to_owned(), json!("Upgrade"));
            if let Some(group) = &old.release_group {
                data.insert("releaseGroup".to_owned(), json!(group));
            }
            data.insert("size".to_owned(), json!(old.size.to_string()));
            let ids = NewHistory {
                series_id: self.judge.info.id,
                episode_ids: old.episode_ids.clone(),
                source_title: old.relative_path.clone(),
                quality: old.quality.clone(),
                languages: json!([Language::UNKNOWN]),
                event_type: HistoryEventType::EpisodeFileDeleted,
                download_id: None,
                data: Value::Object(data),
            }
            .insert_ids(&mut transaction)
            .await?;
            history_ids.extend(ids);
        }
        let mut data = Map::new();
        let mut put = |key: &str, value: Option<String>| {
            if let Some(value) = value {
                data.insert(key.to_owned(), Value::String(value));
            }
        };
        // A version's file isn't an `episode_files` row: its id would name
        // another file in `/api/v5/history` (D192).
        let main_file_id = self.version.is_none().then(|| file_id.to_string());
        put("fileId", main_file_id);
        put(
            "droppedPath",
            Some(decision.file.path.to_string_lossy().into_owned()),
        );
        put(
            "importedPath",
            Some(
                Path::new(self.series_path)
                    .join(relative_path)
                    .to_string_lossy()
                    .into_owned(),
            ),
        );
        put("downloadClient", client);
        put(
            "downloadClientName",
            tracked.map(|tracked| tracked.download_client_name.clone()),
        );
        put("releaseGroup", release_group.clone());
        put("customFormatScore", Some(decision.format_score.to_string()));
        put("size", Some(decision.file.size.to_string()));
        put("indexerFlags", Some(decision.indexer_flags.to_string()));
        put("releaseType", Some(release_type));
        let imported = NewHistory {
            series_id: self.judge.info.id,
            episode_ids: decision.episode_ids(),
            source_title: self.source_title.clone(),
            quality,
            languages: languages.clone(),
            event_type: HistoryEventType::DownloadFolderImported,
            download_id: tracked.map(|tracked| tracked.view.download_id.clone()),
            data: Value::Object(data),
        }
        .insert_ids(&mut transaction)
        .await?;
        history_ids.extend(imported);
        if let Some(tracked) = tracked {
            // A version's file isn't an `episode_files` row: it is
            // linked as the version's (D186).
            let main_file = self.version.is_none().then_some(file_id);
            let mut row = file_row(tracked, &decision.file, "imported", main_file, Vec::new());
            row.episode_version_file_id = self.version.is_some().then_some(file_id);
            downloads::set_download_file(&mut transaction, &row).await?;
        }
        if let Some(version) = self.version {
            library::link_series_history_version(&mut *transaction, &history_ids, version.id)
                .await?;
            // Connections follow the main version's files.
            return Ok((file_id, transaction));
        }
        let mut notice = notice_builder::series_notice(
            &mut transaction,
            Event::Download,
            self.judge.info.id,
            &decision.episode_ids(),
        )
        .await?;
        let series_path = Path::new(self.series_path);
        notice.file = Some(NoticeFile {
            id: file_id,
            relative_path: relative_path.to_owned(),
            path: series_path
                .join(relative_path)
                .to_string_lossy()
                .into_owned(),
            quality: decision.quality.quality.name.to_owned(),
            quality_version: decision.quality.revision.version,
            release_group: release_group.clone(),
            scene_name: new.scene_name.clone(),
            size: decision.file.size,
            date_added: Some(chrono::Utc::now()),
            languages: languages.as_array().cloned().unwrap_or_default(),
            source_path: Some(decision.file.path.to_string_lossy().into_owned()),
            custom_formats: decision
                .custom_formats
                .iter()
                .map(|(_, name)| name.clone())
                .collect(),
            custom_format_score: decision.format_score,
            ..NoticeFile::default()
        });
        notice.replaced_files = replaced
            .iter()
            .map(|old| notice_builder::stored_notice_file(series_path, old))
            .collect();
        if let Some(tracked) = tracked {
            notice.release = Some(NoticeRelease {
                title: tracked.view.title.clone(),
                indexer: tracked.indexer.clone(),
                size: tracked.view.total_size,
                ..NoticeRelease::default()
            });
            notice.download = Some(NoticeDownload {
                client: Some(tracked.download_client_name.clone()),
                client_type: client_type.clone(),
                download_id: Some(tracked.view.download_id.clone()),
            });
        }
        notice_builder::queue(&mut transaction, &notice).await?;
        // Upstream's `EpisodeFileDeletedEvent` with reason `Upgrade`, one per
        // replaced file that still covered an episode.
        for old in replaced.iter().filter(|old| !old.episode_ids.is_empty()) {
            let mut deleted = notice_builder::series_notice(
                &mut transaction,
                Event::EpisodeFileDeleteForUpgrade,
                self.judge.info.id,
                &old.episode_ids,
            )
            .await?;
            deleted.file = Some(notice_builder::stored_notice_file(series_path, old));
            deleted.delete_reason = Some("Upgrade".to_owned());
            notice_builder::queue(&mut transaction, &deleted).await?;
        }
        Ok((file_id, transaction))
    }
}

/// Upstream's `SeriesTypes` names (`Standard`, `Daily`, `Anime`).
fn series_type_name(series_type: &str) -> String {
    let mut chars = series_type.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

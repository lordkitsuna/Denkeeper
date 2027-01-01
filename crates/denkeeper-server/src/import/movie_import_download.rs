//! Importing a finished movie download (Radarr's
//! `CompletedDownloadService.Import` with `DownloadedMovieImportService`,
//! `ImportApprovedMovie` and `UpgradeMediaFileService`; D142): each file
//! judged, the biggest approved one placed by the naming settings and
//! recorded in one transaction (the file it replaces, its history and the
//! file's outcome with it), every outcome kept in `download_files` (D8).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use denkeeper_db::downloads::{self, DownloadFile, StatusMessage, TrackedDownload, TrackedState};
use denkeeper_db::movies::{
    self, MovieFileRow, MovieHistoryEvent, MovieRow, NewMovieFile, NewMovieHistory,
};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_organizer::NamingFormat;
use denkeeper_organizer::movie_file_name_builder::{
    MovieNamingConfig, NamingMovie, NamingMovieFile, build_movie_file_name,
};
use denkeeper_parser::movie_language::MovieIsoLanguage;
use denkeeper_parser::movie_title_parser::parse_movie_title;
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;
use denkeeper_profiles::Library;
use serde_json::{Map, Value, json};

use crate::folders::Folders;
use crate::import::import_decision::{Outcome, UpgradeCheck, not_an_upgrade};
use crate::import::import_download::{
    block, cleaned_folder_name, display_name, download_mode, handle_rejected_files_of,
};
use crate::import::media_files::{FoundFile, list_downloaded_video_files};
use crate::import::movie_extras;
use crate::import::movie_import_decision::{
    MovieFileDecision, MovieImportContext, decide_movie_file_with, is_movie_sample,
};
use crate::import::script_import::{self, ScriptDecision, ScriptOutput};
use crate::import::transfer::{self, Staged};
use crate::media_info::MediaInfos;
use crate::movie_search::movie_release_search::{LoadedMovie, load_movie, load_movie_version};
use crate::movie_search::movie_specs::flag_names;
use crate::notifications::notice_builder;
use denkeeper_notifications::{Event, NoticeDownload, NoticeRelease};

/// Each `importPending` movie download of the client, imported (Radarr's
/// `CompletedDownloadService.Import` on every poll); the metadata files
/// take their images from `folders`' covers.
///
/// # Errors
/// A database error; the download stays pending and is tried next poll.
pub async fn process_movie_imports(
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
        match import_movie_download(pool, folders, &tracked).await {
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

fn file_row(
    tracked: &TrackedDownload,
    file: &FoundFile,
    state: &str,
    movie_file_id: Option<i32>,
    reasons: Vec<String>,
) -> DownloadFile {
    DownloadFile {
        tracked_download_id: tracked.id,
        relative_path: file.relative_path.clone(),
        size: file.size,
        modified: file.modified,
        state: state.to_owned(),
        episode_file_id: None,
        movie_file_id,
        track_file_id: None,
        episode_version_file_id: None,
        movie_version_file_id: None,
        reasons,
    }
}

/// Radarr's `LocalMovie.GetOriginalFilePath` without a download: from
/// the parent of the folder named `folder_name` when the path is inside
/// one, else from the file's grandparent folder.
fn original_path(path: &Path, folder_name: Option<&str>) -> String {
    let relative_to = |base: &Path| {
        path.strip_prefix(base)
            .ok()
            .map(|relative| relative.to_string_lossy().into_owned())
    };
    folder_name
        .filter(|name| !name.trim().is_empty())
        .and_then(|name| {
            path.ancestors()
                .skip(1)
                .find(|ancestor| ancestor.file_name().is_some_and(|own| own == name))
        })
        .and_then(Path::parent)
        .and_then(relative_to)
        .or_else(|| path.parent()?.parent().and_then(relative_to))
        .unwrap_or_else(|| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
}

/// The naming input of a stored movie, its translations included.
pub(crate) async fn naming_movie_of(
    pool: &PgPool,
    row: &MovieRow,
) -> Result<NamingMovie, sqlx::Error> {
    let translations = movies::translations(pool, &[row.id])
        .await?
        .into_iter()
        .map(|(_, translation)| (translation.language_id, translation.title))
        .collect();
    Ok(NamingMovie {
        title: row.title.clone(),
        original_title: row.original_title.clone(),
        year: row.year,
        imdb_id: row.imdb_id.clone(),
        tmdb_id: row.tmdb_id.into(),
        certification: row.certification.clone(),
        collection_title: row.collection_title.clone(),
        translations,
    })
}

/// Each movie quality's definition title, by Radarr quality id.
pub(crate) async fn movie_quality_titles(
    pool: &PgPool,
) -> Result<HashMap<i32, String>, sqlx::Error> {
    Ok(movies::movie_quality_definitions(pool)
        .await?
        .into_iter()
        .map(|definition| (definition.quality, definition.title))
        .collect())
}

/// Imports one movie download. True when it is done (`imported`).
///
/// # Errors
/// A database error.
pub async fn import_movie_download(
    pool: &PgPool,
    folders: &Folders,
    tracked: &TrackedDownload,
) -> Result<bool, sqlx::Error> {
    import_movie_download_with(pool, folders, tracked, UpgradeCheck::Required).await
}

/// [`import_movie_download`], `upgrades` saying whether a file must be an
/// upgrade of the movie's (or its version's, D186). Overridden (a
/// download waiting for removal imported anyway), the files skipped as no
/// upgrade are judged again without that check. A download nothing of
/// which was imported, its files skipped as no upgrade, waits for removal
/// ([`crate::downloads::awaiting_removal`]).
///
/// # Errors
/// A database error.
pub(crate) async fn import_movie_download_with(
    pool: &PgPool,
    folders: &Folders,
    tracked: &TrackedDownload,
    upgrades: UpgradeCheck,
) -> Result<bool, sqlx::Error> {
    let unparsed = || {
        message(
            tracked,
            "Unable to parse download, automatic import is not possible.".to_owned(),
        )
    };
    let Some(movie_id) = tracked.movie_id else {
        return block(pool, tracked, unparsed()).await;
    };
    // A download grabbed for an extra version goes to the version (D186).
    let version = movies::download_versions(pool, &[tracked.id])
        .await?
        .first()
        .map(|(_, version)| *version);
    let loaded = match version {
        Some(version) => load_movie_version(pool, movie_id, version).await?,
        None => load_movie(pool, movie_id).await?,
    };
    let Some(loaded) = loaded else {
        return block(pool, tracked, unparsed()).await;
    };
    let root = PathBuf::from(&tracked.view.output_path);
    if !loaded.row.path.is_empty() && root == Path::new(&loaded.row.path) {
        return block(
            pool,
            tracked,
            message(
                tracked,
                "Import path is mapped to a movie folder".to_owned(),
            ),
        )
        .await;
    }
    let listed = {
        let root = root.clone();
        tokio::task::spawn_blocking(move || {
            let is_folder = root.is_dir();
            list_downloaded_video_files(&root).map(|found| (found, is_folder))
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
    let grab = movies::movie_grab_of_download(pool, &tracked.view.download_id).await?;
    if found.is_empty() {
        let indexer = grab
            .as_ref()
            .and_then(|grab| grab.data.get("indexer")?.as_str().map(str::to_owned));
        if let Some(indexer) = indexer
            && handle_rejected_files_of(pool, tracked, &root, &indexer, Library::Movies).await?
        {
            return Ok(false);
        }
        let text = format!(
            "No files found are eligible for import in {}",
            root.display()
        );
        return block(pool, tracked, message(tracked, text)).await;
    }

    let known = downloads::download_files(pool, tracked.id).await?;
    // Files already settled from this download stay settled (D8).
    // Imported anyway, the ones skipped as no upgrade are judged again.
    let pending: Vec<FoundFile> = found
        .iter()
        .filter(|file| {
            !known.iter().any(|row| {
                row.relative_path == file.relative_path
                    && row.size == file.size
                    && row.state != "rejected"
                    && !(upgrades == UpgradeCheck::Overridden
                        && row.state == "skipped"
                        && not_an_upgrade(&row.reasons))
            })
        })
        .cloned()
        .collect();
    let mut imported_one = known.iter().any(|row| row.state == "imported");

    let media = crate::media_settings::media_management(pool).await?;
    let naming = movies::movie_naming_config(pool).await?;
    let naming_movie = naming_movie_of(pool, &loaded.row).await?;
    let quality_titles = movie_quality_titles(pool).await?;
    let place = Placement {
        tracked: Some(tracked),
        folder_name: None,
        loaded: &loaded,
        naming: &naming,
        naming_movie: &naming_movie,
        quality_titles: &quality_titles,
        mode: download_mode(tracked, media.copy_using_hardlinks)
            .strict(crate::media_settings::hardlinks_only(pool).await?),
        client: downloads::download_client(pool, tracked.download_client_id)
            .await?
            .map(|client| (client.definition.implementation, client.definition.name)),
        extras_recursive: is_folder,
        copy_using_hardlinks: media.copy_using_hardlinks,
        folders,
    };
    let read = DownloadRead {
        found: &found,
        is_folder,
        grab,
        upgrades,
    };
    let decisions = decide_files(pool, tracked, read, pending, &place).await?;
    let mut planned = false;
    for decision in decisions {
        let (state, file_id, reasons) = match decision.outcome.clone() {
            Outcome::Approved if imported_one => (
                "skipped",
                None,
                vec!["Movie has already been imported".to_owned()],
            ),
            // Dry run (D178): planned; the download stays pending.
            Outcome::Approved if crate::dry_run::active() => {
                let _ = place.import(pool, &decision).await?;
                planned = true;
                continue;
            }
            Outcome::Approved => match place.import(pool, &decision).await? {
                // The placement recorded the file's row with the import.
                Ok(file_id) => {
                    imported_one = true;
                    tracing::info!(file = %decision.file.relative_path, file_id, "movie imported");
                    continue;
                }
                Err(reason) => ("rejected", None, vec![reason]),
            },
            Outcome::Skipped(reasons) => ("skipped", None, reasons),
            Outcome::Rejected(reasons) => ("rejected", None, reasons),
        };
        let mut connection = pool.acquire().await?;
        downloads::set_download_file(
            &mut connection,
            &file_row(tracked, &decision.file, state, file_id, reasons),
        )
        .await?;
    }

    if planned {
        return Ok(false);
    }
    // Radarr's `VerifyImport`: the movie was imported from this download;
    // else, as the shows (D8), done when nothing needs the user.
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
    if !imported_one
        && messages.is_empty()
        && let Some(waiting) = crate::downloads::awaiting_removal::waiting_messages(&rows, &found)
    {
        crate::downloads::awaiting_removal::wait_for_removal(pool, tracked, &waiting).await?;
        return Ok(false);
    }
    if imported_one || messages.is_empty() {
        let written =
            downloads::set_import_outcome(pool, tracked, TrackedState::Imported, "ok", &[]).await?;
        if written {
            tracing::info!(title = %tracked.view.title, "movie download imported");
        }
        return Ok(written);
    }
    messages.insert(
        0,
        StatusMessage {
            title: "One or more movies expected in this release were not imported or missing"
                .to_owned(),
            messages: Vec::new(),
        },
    );
    block(pool, tracked, messages).await
}

/// What [`decide_files`] reads of the download.
struct DownloadRead<'a> {
    /// Every video file the download holds.
    found: &'a [FoundFile],
    /// The download is a folder, not a single file.
    is_folder: bool,
    /// Its grab in the history, if any.
    grab: Option<movies::MovieHistoryRow>,
    /// Whether a file must be an upgrade of the movie's.
    upgrades: UpgradeCheck,
}

/// Judges the pending files, in Radarr's import order: biggest first,
/// then the better quality.
async fn decide_files(
    pool: &PgPool,
    tracked: &TrackedDownload,
    read: DownloadRead<'_>,
    pending: Vec<FoundFile>,
    naming: &Placement<'_>,
) -> Result<Vec<MovieFileDecision>, sqlx::Error> {
    let DownloadRead {
        found,
        is_folder,
        grab,
        upgrades,
    } = read;
    let loaded = naming.loaded;
    let download: Option<ParsedMovieInfo> = parse_movie_title(
        tracked
            .matched_title
            .as_deref()
            .unwrap_or(&tracked.view.title),
        false,
    );
    let root = Path::new(&tracked.view.output_path);
    let folder: Option<ParsedMovieInfo> = is_folder
        .then(|| root.file_name())
        .flatten()
        .and_then(|name| parse_movie_title(&cleaned_folder_name(&name.to_string_lossy()), false));
    let working_folders: Vec<String> =
        denkeeper_db::client_settings::download_client_settings(pool)
            .await?
            .download_client_working_folders
            .split('|')
            .map(str::to_owned)
            .collect();
    let media = crate::media_settings::media_management(pool).await?;
    let propers = crate::media_settings::propers(&media);
    let siblings: Vec<PathBuf> = found.iter().map(|file| file.path.clone()).collect();
    let non_samples = found.iter().filter(|file| !is_movie_sample(file)).count();
    let grabs: Vec<movies::MovieHistoryRow> = grab.into_iter().collect();
    let movie_path = PathBuf::from(&loaded.row.path);
    let free_space = {
        let path = loaded.row.path.clone();
        crate::blocking::run("free space", move || crate::disk::free_space(&path))
            .await
            .flatten()
    };
    let media_info = MediaInfos::read(
        pending.iter().map(|file| file.path.clone()).collect(),
        &movie_path,
        media.enable_media_info,
    )
    .await;
    let context = MovieImportContext {
        judge: &loaded.judge,
        movie_path: &movie_path,
        download: download.as_ref(),
        folder: folder.as_ref(),
        grabs: &grabs,
        history: &loaded.history,
        download_id: Some(tracked.view.download_id.as_str()),
        other_video_files: non_samples > 1,
        siblings: &siblings,
        free_space,
        minimum_free_space: (!media.skip_free_space_check_when_importing)
            .then(|| crate::media_settings::minimum_free_space_bytes(&media)),
        working_folders: &working_folders,
        propers,
        naming: naming.naming,
        naming_movie: naming.naming_movie,
        quality_titles: naming.quality_titles,
        media_info: &media_info,
    };
    let mut decisions: Vec<MovieFileDecision> = pending
        .into_iter()
        .map(|file| decide_movie_file_with(&context, file, upgrades))
        .collect();
    let profile = &loaded.judge.profile;
    decisions.sort_by(|a, b| {
        b.file.size.cmp(&a.file.size).then_with(|| {
            profile
                .compare_qualities(b.quality.quality.id, a.quality.quality.id, false)
                .then(b.quality.revision.cmp(&a.quality.revision))
        })
    });
    // Rejections are recorded after the imports, as Radarr adds them.
    decisions.sort_by_key(|decision| match decision.outcome {
        Outcome::Approved => 0,
        _ => 1,
    });
    Ok(decisions)
}

/// Where and how an approved file goes.
pub(crate) struct Placement<'a> {
    /// The download the file is from; `None` for a manual import of a
    /// folder no download owns.
    pub tracked: Option<&'a TrackedDownload>,
    /// Manual import's folder name (Radarr's `FolderMovieInfo`'s title),
    /// for the original path without a download.
    pub folder_name: Option<&'a str>,
    pub loaded: &'a LoadedMovie,
    pub naming: &'a MovieNamingConfig,
    pub naming_movie: &'a NamingMovie,
    pub quality_titles: &'a HashMap<i32, String>,
    pub mode: transfer::Mode,
    /// The client's implementation and name, for history.
    pub client: Option<(String, String)>,
    /// The download is a folder: its extras may be in subfolders.
    pub extras_recursive: bool,
    pub copy_using_hardlinks: bool,
    /// The covers the metadata files copy.
    pub folders: &'a Folders,
}

/// What the import script did with a movie file, for
/// [`Placement::import_scripted`].
struct ScriptedMovie<'a> {
    output: &'a ScriptOutput,
    /// The file's path by the naming settings, relative to the movie
    /// folder.
    named_path: &'a str,
    /// The movie's file the import replaces.
    old: Option<&'a MovieFileRow>,
    /// The movie's folder wasn't there before the script ran.
    made_movie_folder: bool,
}

impl Placement<'_> {
    /// The file's path in the movie folder by the naming settings.
    fn relative_path(&self, decision: &MovieFileDecision) -> Result<String, String> {
        let formats: Vec<NamingFormat> = decision
            .custom_formats
            .iter()
            .filter_map(|(id, _)| {
                self.loaded
                    .judge
                    .formats
                    .iter()
                    .find(|format| format.id == *id)
            })
            .map(|format| NamingFormat {
                name: format.name.clone(),
                include_when_renaming: format.include_when_renaming,
            })
            .collect();
        let file = NamingMovieFile {
            scene_name: decision.scene_name.clone(),
            relative_path: None,
            path: Some(decision.file.path.to_string_lossy().into_owned()),
            release_group: decision.release_group.clone(),
            edition: decision.edition.clone(),
            quality_title: self
                .quality_titles
                .get(&decision.quality.quality.id)
                .cloned()
                .unwrap_or_else(|| decision.quality.quality.name.to_owned()),
            revision_version: decision.quality.revision.version,
            revision_real: decision.quality.revision.real,
        };
        let name = build_movie_file_name(self.naming, self.naming_movie, &file, &formats)
            .map_err(|error| error.to_string())?;
        let extension = decision
            .file
            .path
            .extension()
            .map(|extension| format!(".{}", extension.to_string_lossy()))
            .unwrap_or_default();
        let name = format!("{name}{extension}");
        // An extra version's file: the main name with the version's
        // (D186), within 255 bytes (D192).
        Ok(match &self.loaded.version {
            Some(version) => denkeeper_organizer::versions::versioned_path(&name, &version.name),
            None => name,
        })
    }

    /// Places and records the file (Radarr's `UpgradeMovieFile`): the
    /// file goes in under a temporary name, the records change in one
    /// transaction, then the old file goes to the recycle bin and the new
    /// one takes its name. `Ok(Err(reason))` when it couldn't be placed.
    pub(crate) async fn import(
        &self,
        pool: &PgPool,
        decision: &MovieFileDecision,
    ) -> Result<Result<i32, String>, sqlx::Error> {
        let movie = &self.loaded.row;
        let movie_path = PathBuf::from(&movie.path);
        let relative_path = match self.relative_path(decision) {
            Ok(path) => path,
            Err(error) => return Ok(Err(error)),
        };
        let root_exists = movie_path.parent().is_some_and(Path::is_dir);
        if movie.path.is_empty() || !root_exists {
            return Ok(Err(
                "Failed to import movie, Root folder missing.".to_owned()
            ));
        }
        let destination = movie_path.join(&relative_path);
        let version = self.loaded.version.as_ref().map(|version| version.id);
        let old: Option<MovieFileRow> = match version {
            None => movies::movie_files(pool, Some(&[movie.id]), None)
                .await?
                .into_iter()
                .next(),
            Some(version) => movies::movie_version_files(pool, &[movie.id])
                .await?
                .into_iter()
                .find(|found| found.version_id == version)
                .map(|found| found.file),
        };
        let replaced_here = old
            .as_ref()
            .is_some_and(|old| movie_path.join(&old.relative_path) == destination);
        if destination.exists() && !replaced_here {
            return Ok(Err(
                "Failed to import movie, Destination already exists.".to_owned()
            ));
        }
        if crate::dry_run::active() {
            return Ok(Err(crate::dry_run::plan_import(
                pool,
                Library::Movies,
                &movie.title,
                &decision.file.path,
                &destination,
            )
            .await));
        }
        let media = crate::media_settings::media_management(pool).await?;
        // Radarr's script import (D96): the script may place the file
        // itself. An extra version's file gets none, as the shows' (D186).
        if let Some(script) = script_import::configured(&media).filter(|_| version.is_none()) {
            // Radarr's `MovieFolderCreatedEvent`: the folder wasn't there
            // before the script.
            let made_movie_folder = {
                let folder = movie_path.clone();
                !tokio::task::spawn_blocking(move || folder.is_dir())
                    .await
                    .unwrap_or(true)
            };
            let environment = self
                .script_environment(pool, decision, &destination, &relative_path, old.as_ref())
                .await?;
            let ran = script_import::run_in_background(
                script,
                decision.file.path.clone(),
                destination.clone(),
                environment,
            )
            .await;
            match ran {
                Ok(output) if output.decision == ScriptDecision::DeferMove => {}
                Ok(output) => {
                    let scripted = ScriptedMovie {
                        output: &output,
                        named_path: &relative_path,
                        old: old.as_ref(),
                        made_movie_folder,
                    };
                    return self.import_scripted(pool, decision, &scripted).await;
                }
                Err(error) => return Ok(Err(error)),
            }
        }
        let reflinks = crate::media_settings::use_reflinks(pool).await?;
        // The folders this import makes get the permissions (D93).
        let staged = match Staged::stage(
            &movie_path,
            &decision.file.path,
            &destination,
            self.mode,
            reflinks,
        )
        .await
        {
            Ok(staged) => staged,
            Err(error) => {
                return Ok(Err(format!(
                    "Failed to import movie: {} ({error})",
                    destination.display()
                )));
            }
        };
        // The replaced file's extras go to the recycle bin with it; their
        // rows go with its row.
        // A version's file has no extras of its own (D186).
        let old_ids: Vec<i32> = old
            .iter()
            .filter(|_| version.is_none())
            .map(|old| old.id)
            .collect();
        let old_extras = crate::import::movie_extras::extras_to_recycle(pool, &old_ids).await?;
        let (file_id, transaction) = staged
            .recorded(self.record(pool, decision, &relative_path, old.as_ref()))
            .await?;
        let source = decision.file.path.clone();
        let mode = self.mode;
        let old_path = old.as_ref().map(|old| movie_path.join(&old.relative_path));
        let old_relative = old.map(|old| old.relative_path).unwrap_or_default();
        let old_subfolder = crate::import::recycle_bin::subfolder(&movie_path, &old_relative);
        let extras_folder = movie_path.clone();
        // Radarr's `MovieFolderCreatedEvent`: the import made the folder.
        let made_movie_folder = staged.made_folders.contains(&movie_path);
        // The file takes its name before the record is committed, so an
        // import is never recorded without its file in place. Radarr's
        // `UpgradeMovieFile` recycles the old file (D54): one of the same
        // name is set aside before the rename, so it isn't overwritten,
        // and recycled after the commit (D181).
        let same_name = old_path.as_ref() == Some(&destination);
        let named = staged
            .name_and_commit(
                same_name,
                transaction,
                "imported movie file in place but not recorded",
            )
            .await?;
        let aside = match named {
            Ok(aside) => aside,
            Err(error) => {
                return Ok(Err(format!(
                    "Failed to import movie: {} ({error})",
                    destination.display()
                )));
            }
        };
        let made_folders = staged.made_folders;
        let replaced_any = old_path.is_some();
        crate::blocking::run("recycle replaced movie file", move || {
            transfer::remove_moved_source(&source, &destination, mode);
            if let Some(aside) = aside {
                aside.recycle(&media.recycle_bin, &old_subfolder);
            }
            if let Some(path) = old_path.filter(|path| !same_name && path.is_file())
                && let Err(error) = crate::import::recycle_bin::recycle_file(
                    &media.recycle_bin,
                    &path,
                    &old_subfolder,
                )
            {
                tracing::warn!(path = %path.display(), %error, "replaced movie file not deleted");
            }
            crate::import::movie_extras::recycle_movie_extras(
                &media.recycle_bin,
                &movie_path,
                &old_extras,
            );
            // Permissions after the move (D93); movie file dates aren't
            // set yet (D142).
            crate::import::file_attributes::after_placing(
                &media,
                &destination,
                None,
                &made_folders,
            );
            // Radarr's `MediaFileDeletionService` on the replaced file's
            // `MovieFileDeletedEvent` (reason `Upgrade`): the folders it
            // left empty go (D93).
            if replaced_any && media.delete_empty_folders {
                crate::import::file_attributes::remove_empty_series_folder(&movie_path);
            }
        })
        .await;
        // Extras and metadata files are the main file's (D186).
        if version.is_some() {
            return Ok(Ok(file_id));
        }
        let extras = crate::import::movie_extras::MovieExtrasSource {
            movie_id: movie.id,
            movie_path: extras_folder,
            movie_file_id: file_id,
            movie_relative_path: relative_path,
            source_video: decision.file.path.clone(),
            recursive: self.extras_recursive,
            read_only: self.mode != transfer::Mode::Move,
            copy_using_hardlinks: self.copy_using_hardlinks,
        };
        if let Err(error) = crate::import::movie_extras::import_movie_extras(pool, extras).await {
            tracing::warn!(%error, "movie extra files not recorded");
        }
        // Radarr's `MetadataService.CreateAfterMovieImport` (D149).
        if let Err(error) = crate::metadata_files::write_imported_movie(
            pool,
            self.folders,
            movie.id,
            file_id,
            made_movie_folder,
        )
        .await
        {
            tracing::warn!(%error, "movie metadata files not written");
        }
        Ok(Ok(file_id))
    }

    /// Radarr's `ImportScriptService.TryImport` environment (`Radarr_*`).
    /// The file isn't recorded yet, so `Radarr_MovieFile_Id` is 0, as
    /// Radarr's is before it adds the file. Without media info (not read
    /// here) the `MediaInfo` variables are left out, as Radarr does when
    /// it has none. Dates are RFC 3339, empty when unknown (D96).
    async fn script_environment(
        &self,
        pool: &PgPool,
        decision: &MovieFileDecision,
        destination: &Path,
        relative_path: &str,
        old: Option<&MovieFileRow>,
    ) -> Result<Vec<(String, String)>, sqlx::Error> {
        let movie = &self.loaded.row;
        let mut connection = pool.acquire().await?;
        let notice =
            notice_builder::movie_notice(&mut connection, Event::Download, movie.id).await?;
        drop(connection);
        let tags = notice.movie.map(|shown| shown.tags).unwrap_or_default();
        let application_url = script_import::application_url(pool).await?;
        let (client_type, client_name) = self.client.clone().unwrap_or_default();
        let download_id = self
            .tracked
            .map(|tracked| tracked.view.download_id.clone())
            .unwrap_or_default();
        let date = |date: Option<chrono::DateTime<chrono::Utc>>| {
            date.map(|date| date.to_rfc3339()).unwrap_or_default()
        };
        let path = |relative: &str| {
            Path::new(&movie.path)
                .join(relative)
                .to_string_lossy()
                .into_owned()
        };
        let custom_formats: Vec<&str> = decision
            .custom_formats
            .iter()
            .map(|(_, name)| name.as_str())
            .collect();
        let mut environment = vec![
            (
                "Radarr_SourcePath",
                decision.file.path.to_string_lossy().into_owned(),
            ),
            (
                "Radarr_DestinationPath",
                destination.to_string_lossy().into_owned(),
            ),
            (
                "Radarr_InstanceName",
                crate::notifications::delivery::INSTANCE_NAME.to_owned(),
            ),
            ("Radarr_ApplicationUrl", application_url),
            (
                "Radarr_TransferMode",
                script_import::transfer_mode_name(self.mode).to_owned(),
            ),
            ("Radarr_Movie_Id", movie.id.to_string()),
            ("Radarr_Movie_Title", movie.title.clone()),
            ("Radarr_Movie_Year", movie.year.to_string()),
            ("Radarr_Movie_Path", movie.path.clone()),
            ("Radarr_Movie_TmdbId", movie.tmdb_id.to_string()),
            (
                "Radarr_Movie_ImdbId",
                movie.imdb_id.clone().unwrap_or_default(),
            ),
            (
                "Radarr_Movie_OriginalLanguage",
                movie
                    .original_language
                    .as_deref()
                    .and_then(MovieIsoLanguage::find)
                    .map(|language| language.three_letter_code.to_owned())
                    .unwrap_or_default(),
            ),
            ("Radarr_Movie_Genres", movie.genres.join("|")),
            ("Radarr_Movie_Tags", tags.join("|")),
            ("Radarr_Movie_In_Cinemas_Date", date(movie.in_cinemas)),
            (
                "Radarr_Movie_Physical_Release_Date",
                date(movie.physical_release),
            ),
            (
                "Radarr_Movie_Overview",
                movie.overview.clone().unwrap_or_default(),
            ),
            ("Radarr_MovieFile_Id", "0".to_owned()),
            ("Radarr_MovieFile_RelativePath", relative_path.to_owned()),
            ("Radarr_MovieFile_Path", path(relative_path)),
            (
                "Radarr_MovieFile_Quality",
                decision.quality.quality.name.to_owned(),
            ),
            (
                "Radarr_MovieFile_QualityVersion",
                decision.quality.revision.version.to_string(),
            ),
            (
                "Radarr_MovieFile_ReleaseGroup",
                decision.release_group.clone().unwrap_or_default(),
            ),
            (
                "Radarr_MovieFile_SceneName",
                decision.scene_name.clone().unwrap_or_default(),
            ),
            ("Radarr_Download_Client", client_name),
            ("Radarr_Download_Client_Type", client_type),
            ("Radarr_Download_Id", download_id),
            ("Radarr_MovieFile_CustomFormat", custom_formats.join("|")),
            (
                "Radarr_MovieFile_CustomFormatScore",
                decision.format_score.to_string(),
            ),
        ];
        if let Some(old) = old {
            environment.push(("Radarr_DeletedRelativePaths", old.relative_path.clone()));
            environment.push(("Radarr_DeletedPaths", path(&old.relative_path)));
            environment.push(("Radarr_DeletedDateAdded", old.date_added.to_rfc3339()));
        }
        Ok(environment
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect())
    }

    /// The file the script placed (Radarr's `MoveComplete`), named by the
    /// naming settings first when it asked (`RenameRequested`), then
    /// recorded as any import, the replaced file recycled. The extra
    /// files it named are found by a look at the movie folder and follow
    /// the file's name (Radarr's `ImportExtraFiles` with
    /// `MoveFilesAfterRename`); the download's extras come too unless it
    /// said `[PreventExtraImport]` (Radarr's `ShouldImportExtras`).
    async fn import_scripted(
        &self,
        pool: &PgPool,
        decision: &MovieFileDecision,
        scripted: &ScriptedMovie<'_>,
    ) -> Result<Result<i32, String>, sqlx::Error> {
        let movie = &self.loaded.row;
        let movie_path = PathBuf::from(&movie.path);
        let destination = movie_path.join(scripted.named_path);
        let script_file = scripted
            .output
            .media_file
            .clone()
            .unwrap_or_else(|| destination.clone());
        let rename = scripted.output.decision == ScriptDecision::RenameRequested
            && script_file != destination;
        let placed = if rename {
            destination.clone()
        } else {
            script_file.clone()
        };
        let Ok(relative) = placed.strip_prefix(&movie_path) else {
            return Ok(Err(format!(
                "Script output media file is outside the movie folder: {}",
                placed.display()
            )));
        };
        let relative_path = relative.to_string_lossy().into_owned();
        if let Err(error) = script_import::check_placed(&script_file).await {
            return Ok(Err(error));
        }
        let media = crate::media_settings::media_management(pool).await?;
        let old = scripted.old;
        let old_ids: Vec<i32> = old.iter().map(|old| old.id).collect();
        let old_extras = movie_extras::extras_to_recycle(pool, &old_ids).await?;
        // A rename is an import's (D181): placed beside the name, recorded,
        // named, the replaced file of that name set aside and recycled
        // after the commit.
        let (file_id, aside) = if rename {
            let renamed = |error: std::io::Error| {
                format!(
                    "Couldn't rename {} to {}: {error}",
                    script_file.display(),
                    destination.display()
                )
            };
            let staged = match Staged::stage(
                &movie_path,
                &script_file,
                &destination,
                transfer::Mode::Move,
                false,
            )
            .await
            {
                Ok(staged) => staged,
                Err(error) => return Ok(Err(renamed(error))),
            };
            let (file_id, transaction) = staged
                .recorded(self.record(pool, decision, &relative_path, old))
                .await?;
            let same_name = old.is_some_and(|old| old.relative_path == relative_path);
            let named = staged
                .name_and_commit(
                    same_name,
                    transaction,
                    "script's movie file renamed but not recorded",
                )
                .await?;
            match named {
                Ok(aside) => (file_id, aside),
                Err(error) => return Ok(Err(renamed(error))),
            }
        } else {
            let (file_id, transaction) = self.record(pool, decision, &relative_path, old).await?;
            transaction.commit().await?;
            (file_id, None)
        };
        // The replaced file, unless the script put the new one in its
        // place, and its extras go to the recycle bin; then permissions
        // (D93).
        let old_path = old
            .map(|old| movie_path.join(&old.relative_path))
            .filter(|path| *path != placed);
        let old_subfolder = old
            .map(|old| crate::import::recycle_bin::subfolder(&movie_path, &old.relative_path))
            .unwrap_or_default();
        let folder = movie_path.clone();
        let replaced_any = old.is_some();
        crate::blocking::run("recycle replaced movie file", move || {
            if rename {
                transfer::remove_moved_source(&script_file, &placed, transfer::Mode::Move);
            }
            if let Some(aside) = aside {
                aside.recycle(&media.recycle_bin, &old_subfolder);
            }
            if let Some(path) = old_path.filter(|path| path.is_file())
                && let Err(error) = crate::import::recycle_bin::recycle_file(
                    &media.recycle_bin,
                    &path,
                    &old_subfolder,
                )
            {
                tracing::warn!(path = %path.display(), %error, "replaced movie file not deleted");
            }
            movie_extras::recycle_movie_extras(&media.recycle_bin, &folder, &old_extras);
            crate::import::file_attributes::after_placing(&media, &placed, None, &[]);
            // Radarr's `MediaFileDeletionService`, as for any import.
            if replaced_any && media.delete_empty_folders {
                crate::import::file_attributes::remove_empty_series_folder(&folder);
            }
        })
        .await;
        if !scripted.output.extra_files.is_empty() {
            let found = movie_extras::import_existing_movie_extras(pool, movie.id, &movie_path);
            if let Err(error) = found.await {
                tracing::warn!(%error, "script's movie extra files not recorded");
            }
            // Those already named after the file stay as they are.
            let renamed = movie_extras::move_movie_extras_after_rename(
                pool,
                &movie_path,
                file_id,
                &relative_path,
            )
            .await;
            if let Err(error) = renamed {
                tracing::warn!(%error, "script's movie extra files not renamed");
            }
        }
        if scripted.output.import_extras {
            let extras = movie_extras::MovieExtrasSource {
                movie_id: movie.id,
                movie_path,
                movie_file_id: file_id,
                movie_relative_path: relative_path,
                source_video: decision.file.path.clone(),
                recursive: self.extras_recursive,
                read_only: self.mode != transfer::Mode::Move,
                copy_using_hardlinks: self.copy_using_hardlinks,
            };
            if let Err(error) = movie_extras::import_movie_extras(pool, extras).await {
                tracing::warn!(%error, "movie extra files not recorded");
            }
        }
        // Radarr's `MetadataService.CreateAfterMovieImport` (D149).
        let made_movie_folder = scripted.made_movie_folder;
        if let Err(error) = crate::metadata_files::write_imported_movie(
            pool,
            self.folders,
            movie.id,
            file_id,
            made_movie_folder,
        )
        .await
        {
            tracing::warn!(%error, "movie metadata files not written");
        }
        Ok(Ok(file_id))
    }

    /// One transaction: the replaced file's record goes (history `Upgrade`),
    /// the new file's is added with Radarr's `downloadFolderImported`
    /// history and the download's file row, and the import's notices are
    /// queued (Radarr's `MovieFileImportedEvent`; the replaced file's
    /// `MovieFileDeletedEvent` goes with its history; D166). Returned
    /// uncommitted, for the caller to commit once the file has its name.
    async fn record(
        &self,
        pool: &PgPool,
        decision: &MovieFileDecision,
        relative_path: &str,
        old: Option<&MovieFileRow>,
    ) -> Result<(i32, sqlx::Transaction<'static, sqlx::Postgres>), sqlx::Error> {
        let movie = &self.loaded.row;
        let original_file_path = match self.tracked {
            Some(tracked) => Path::new(&tracked.view.output_path)
                .parent()
                .and_then(|parent| decision.file.path.strip_prefix(parent).ok())
                .map(|relative| relative.to_string_lossy().into_owned()),
            None => Some(original_path(&decision.file.path, self.folder_name)),
        };
        let revision = decision.quality.revision;
        let version = self.loaded.version.as_ref().map(|version| version.id);
        let mut transaction = pool.begin().await?;
        let mut replaced = None;
        if let Some(old) = old {
            let gone = match version {
                None => movies::delete_movie_files(&mut *transaction, &[old.id]).await?,
                Some(_) => movies::delete_movie_version_files(&mut *transaction, &[old.id]).await?,
            };
            if gone > 0 {
                crate::import::movie_file_deletion::deleted_history_of(
                    &mut transaction,
                    &movie.path,
                    old,
                    "Upgrade",
                    version,
                )
                .await?;
                replaced = Some(old);
            }
        }
        let new_file = NewMovieFile {
            movie_id: movie.id,
            relative_path: relative_path.to_owned(),
            size: decision.file.size,
            scene_name: decision.scene_name.clone(),
            release_group: decision.release_group.clone(),
            edition: decision.edition.clone(),
            original_file_path,
            indexer_flags: decision.indexer_flags,
            indexer: decision.indexer.clone(),
            quality_id: decision.quality.quality.id,
            revision_version: i16::try_from(revision.version).unwrap_or(1),
            revision_real: i16::try_from(revision.real).unwrap_or(0),
            revision_is_repack: revision.is_repack,
            languages: decision.languages.clone(),
            media_info: decision.stored_media_info(),
        };
        let file_id = match version {
            None => new_file.insert(&mut transaction).await?,
            Some(version) => {
                movies::insert_movie_version_file(&mut transaction, version, &new_file).await?
            }
        };
        let mut data = Map::new();
        // A version's file id is no Radarr movie file's (D192): a client
        // reading the history would take it for another movie's file.
        if version.is_none() {
            data.insert("fileId".to_owned(), json!(file_id.to_string()));
        }
        data.insert(
            "droppedPath".to_owned(),
            json!(decision.file.path.to_string_lossy()),
        );
        data.insert(
            "importedPath".to_owned(),
            json!(Path::new(&movie.path).join(relative_path).to_string_lossy()),
        );
        if let Some((implementation, name)) = &self.client {
            data.insert("downloadClient".to_owned(), json!(implementation));
            data.insert("downloadClientName".to_owned(), json!(name));
        }
        if let Some(group) = &decision.release_group {
            data.insert("releaseGroup".to_owned(), json!(group));
        }
        data.insert(
            "customFormatScore".to_owned(),
            json!(decision.format_score.to_string()),
        );
        data.insert("size".to_owned(), json!(decision.file.size.to_string()));
        data.insert(
            "indexerFlags".to_owned(),
            json!(flag_names(decision.indexer_flags)),
        );
        let source_title = decision.scene_name.clone().unwrap_or_else(|| {
            decision
                .file
                .path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let history_id = NewMovieHistory {
            movie_id: movie.id,
            event_type: MovieHistoryEvent::DownloadFolderImported,
            quality_id: decision.quality.quality.id,
            revision_version: i16::try_from(revision.version).unwrap_or(1),
            revision_real: i16::try_from(revision.real).unwrap_or(0),
            revision_is_repack: revision.is_repack,
            source_title,
            download_id: self.tracked.map(|tracked| tracked.view.download_id.clone()),
            languages: decision.languages.clone(),
            data: Value::Object(data),
        }
        .insert(&mut transaction)
        .await?;
        if let Some(version) = version {
            movies::link_history_version(&mut *transaction, history_id, version).await?;
        }
        if let Some(tracked) = self.tracked {
            // A version's file isn't a `movie_files` row to point at: it
            // is linked as the version's (D186).
            let mut row = file_row(
                tracked,
                &decision.file,
                "imported",
                version.is_none().then_some(file_id),
                Vec::new(),
            );
            row.movie_version_file_id = version.is_some().then_some(file_id);
            downloads::set_download_file(&mut transaction, &row).await?;
        }
        let mut notice =
            notice_builder::movie_notice(&mut transaction, Event::Download, movie.id).await?;
        // The connections see a version's file without an id (D192): a
        // version file's id is no Radarr movie file's, and a consumer
        // acting on it would act on another movie's file. Its path still
        // tells a media server what to scan.
        let notice_id = |id: i32| if version.is_none() { id } else { 0 };
        let mut file = notice_builder::movie_notice_file(
            &movie.path,
            &MovieFileRow {
                id: notice_id(file_id),
                movie_id: movie.id,
                relative_path: relative_path.to_owned(),
                size: decision.file.size,
                date_added: chrono::Utc::now(),
                scene_name: decision.scene_name.clone(),
                release_group: decision.release_group.clone(),
                edition: decision.edition.clone(),
                original_file_path: None,
                indexer_flags: decision.indexer_flags,
                indexer: decision.indexer.clone(),
                quality_id: decision.quality.quality.id,
                revision_version: i16::try_from(revision.version).unwrap_or(1),
                revision_real: i16::try_from(revision.real).unwrap_or(0),
                revision_is_repack: revision.is_repack,
                languages: decision.languages.clone(),
                media_info: None,
            },
        );
        file.source_path = Some(decision.file.path.to_string_lossy().into_owned());
        file.custom_formats = decision
            .custom_formats
            .iter()
            .map(|(_, name)| name.clone())
            .collect();
        file.custom_format_score = decision.format_score;
        notice.file = Some(file);
        notice.replaced_files = replaced
            .iter()
            .map(|old| {
                let mut shown = notice_builder::movie_notice_file(&movie.path, old);
                shown.id = notice_id(old.id);
                shown
            })
            .collect();
        if let Some(tracked) = self.tracked {
            notice.release = Some(NoticeRelease {
                title: tracked.view.title.clone(),
                indexer: tracked.indexer.clone(),
                size: tracked.view.total_size,
                ..NoticeRelease::default()
            });
            notice.download = Some(NoticeDownload {
                client: Some(tracked.download_client_name.clone()),
                client_type: self
                    .client
                    .as_ref()
                    .map(|(implementation, _)| implementation.clone()),
                download_id: Some(tracked.view.download_id.clone()),
            });
        }
        notice_builder::queue(&mut transaction, &notice).await?;
        Ok((file_id, transaction))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_paths_without_a_download() {
        let path = Path::new("/downloads/Movie.2021.1080p-GRP/Sub/movie.mkv");
        assert_eq!(
            original_path(path, Some("Movie.2021.1080p-GRP")),
            "Movie.2021.1080p-GRP/Sub/movie.mkv",
            "from the named folder's parent"
        );
        assert_eq!(
            original_path(path, None),
            "Sub/movie.mkv",
            "from the grandparent"
        );
        assert_eq!(original_path(Path::new("/movie.mkv"), None), "movie.mkv");
    }
}

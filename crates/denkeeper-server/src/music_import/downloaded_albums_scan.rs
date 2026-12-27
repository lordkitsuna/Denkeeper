//! Lidarr's `DownloadedAlbumsScan` (`DownloadedAlbumsCommandService`
//! with `DownloadedTracksImportService.ProcessPath`; D177), the command
//! download clients' scripts send: a folder's or a file's audio judged
//! and imported for the artist its name gives, or a known download's.

use std::path::{Path, PathBuf};

use chrono::Datelike;
use denkeeper_db::commands::{Command, CommandError, HandlerResult};
use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::music;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_matching::find_music::get_artist;
use denkeeper_parser::music_title_parser::parse_album_title;
use serde::Deserialize;

use crate::folders::Folders;
use crate::import::import_download::cleaned_folder_name;
use crate::import::transfer::Mode;
use crate::music_import::cue_import::{self, CutImages};
use crate::music_import::identification::IdentificationOverrides;
use crate::music_import::music_import_approved::{
    ImportOptions, ImportedDownload, MusicImportResult, MusicImportResultType,
    import_approved_tracks,
};
use crate::music_import::music_import_decision::{
    DownloadSource, MusicImportRequest, music_import_decisions,
};
use crate::music_import::music_import_download::{import_settings, verify_import};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ScanBody {
    path: String,
    download_client_id: Option<String>,
    import_mode: Option<String>,
}

/// Lidarr's `ImportMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    /// Move unless the download's client can't let its files go.
    Auto,
    Move,
    Copy,
}

impl ImportMode {
    pub(crate) fn read(text: Option<&str>) -> Self {
        match text.map(str::to_ascii_lowercase).as_deref() {
            Some("move") => Self::Move,
            Some("copy") => Self::Copy,
            _ => Self::Auto,
        }
    }

    /// The transfer (Lidarr's `copyOnly`, a copy hardlinked when the
    /// settings say so).
    pub(crate) fn transfer(self, download: Option<&TrackedDownload>, hardlinks: bool) -> Mode {
        let copy = match self {
            Self::Move => false,
            Self::Copy => true,
            Self::Auto => download.is_some_and(|download| !download.view.can_move_files),
        };
        match (copy, hardlinks) {
            (false, _) => Mode::Move,
            (true, true) => Mode::HardlinkOrCopy,
            (true, false) => Mode::Copy,
        }
    }
}

/// What a path's processing gave: the files' results and the
/// rejections of no file (Lidarr's results without an item).
#[derive(Debug, Default)]
pub struct ProcessedPath {
    pub results: Vec<MusicImportResult>,
    pub rejections: Vec<String>,
}

impl ProcessedPath {
    fn rejected(message: impl Into<String>) -> Self {
        Self {
            results: Vec::new(),
            rejections: vec![message.into()],
        }
    }

    fn imported(&self) -> usize {
        self.results
            .iter()
            .filter(|result| result.result_type() == MusicImportResultType::Imported)
            .count()
    }
}

/// `DownloadedAlbumsScan`: with `downloadClientId` of a known music
/// download, its artist and Lidarr's `VerifyImport` after; else the
/// path's own artist.
///
/// # Errors
/// No path, a path that isn't there, the database, or nothing imported.
pub async fn run_downloaded_albums_scan(
    pool: &PgPool,
    server_folders: &Folders,
    command: &Command,
) -> HandlerResult {
    let body: ScanBody = denkeeper_api::case_insensitive::from_value(command.body.clone())
        .map_err(|error| {
            CommandError::new(format!("Invalid DownloadedAlbumsScan body: {error}"))
        })?;
    let path = body.path.trim().to_owned();
    if path.is_empty() {
        return Err(CommandError::new("A path must be provided".to_owned()));
    }
    let exists = {
        let path = path.clone();
        tokio::task::spawn_blocking(move || Path::new(&path).exists())
            .await
            .unwrap_or(false)
    };
    if !exists {
        tracing::warn!(%path, "folder or file to scan doesn't exist");
        return Err(CommandError::new(format!(
            "Folder/File specified for import scan [{path}] doesn't exist"
        )));
    }
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let mode = ImportMode::read(body.import_mode.as_deref());
    let tracked = match body
        .download_client_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    {
        Some(id) => {
            let found = downloads::tracked_download_by_download_id(
                pool,
                denkeeper_profiles::Library::Music,
                id,
            )
            .await
            .map_err(database)?
            .filter(|tracked| tracked.artist_id.is_some());
            if found.is_none() {
                tracing::warn!(download_id = id, %path, "scan for an unknown download; importing as a folder");
            }
            found
        }
        None => None,
    };
    let processed = match &tracked {
        Some(tracked) => {
            let processed = process_path(
                pool,
                server_folders,
                Path::new(&path),
                mode,
                tracked.artist_id,
                Some(tracked),
            )
            .await
            .map_err(database)?;
            verify_import(pool, tracked, &processed.results)
                .await
                .map_err(database)?;
            processed
        }
        None => process_path(pool, server_folders, Path::new(&path), mode, None, None)
            .await
            .map_err(database)?,
    };
    let not_imported: Vec<String> = processed
        .rejections
        .iter()
        .cloned()
        .chain(
            processed
                .results
                .iter()
                .filter(|result| result.result_type() != MusicImportResultType::Imported)
                .map(|result| {
                    format!(
                        "{}: {}",
                        file_name(&result.decision.file.path),
                        result.errors.join("; ")
                    )
                }),
        )
        .collect();
    let imported = processed.imported();
    if imported == 0 {
        return Err(CommandError::new(if not_imported.is_empty() {
            format!("Failed to import: no audio files found in {path}")
        } else {
            format!("Failed to import: {}", not_imported.join(" | "))
        }));
    }
    let message = format!("Imported {imported} track file(s)");
    Ok(Some(if not_imported.is_empty() {
        message
    } else {
        format!("{message}; not imported: {}", not_imported.join(" | "))
    }))
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// Lidarr's `ParsingService.GetArtist`: the artist a title names.
pub(crate) async fn artist_of(pool: &PgPool, title: &str) -> Result<Option<i32>, sqlx::Error> {
    let artists = music::music_artist_identities(pool).await?;
    Ok(get_artist(&artists, title)
        .ok()
        .flatten()
        .map(|artist| artist.id))
}

/// Lidarr's `ProcessPath`: a folder's or a file's audio decided and
/// imported for `artist_id` (else the artist its name gives), replacing
/// the albums' files. A folder imported by moving goes once no audio
/// is left in it. The tags and metadata files take their covers from
/// `server_folders`.
///
/// # Errors
/// The database's.
pub async fn process_path(
    pool: &PgPool,
    server_folders: &Folders,
    path: &Path,
    mode: ImportMode,
    artist_id: Option<i32>,
    tracked: Option<&TrackedDownload>,
) -> Result<ProcessedPath, sqlx::Error> {
    let (is_folder, is_file) = {
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || (path.is_dir(), path.is_file()))
            .await
            .unwrap_or((false, false))
    };
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if is_folder {
        let artist_id = match artist_id {
            Some(id) => Some(id),
            None => artist_of(pool, &cleaned_folder_name(&name)).await?,
        };
        let Some(artist_id) = artist_id else {
            tracing::debug!(folder = %name, "unknown artist");
            return Ok(ProcessedPath::rejected("Unknown Artist"));
        };
        return process_folder(pool, server_folders, path, &name, mode, artist_id, tracked).await;
    }
    if !is_file {
        tracing::warn!(path = %path.display(), "import failed, path does not exist or is not accessible");
        return Ok(ProcessedPath::default());
    }
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let artist_id = match artist_id {
        Some(id) => Some(id),
        None => artist_of(pool, &stem).await?,
    };
    let Some(artist_id) = artist_id else {
        return Ok(ProcessedPath::rejected(format!(
            "Unknown Artist for file: {name}"
        )));
    };
    if stem.starts_with("._") {
        return Ok(ProcessedPath::rejected(
            "Invalid music file, filename starts with '._'",
        ));
    }
    if !crate::import::media_files::is_audio(path) {
        let extension = path
            .extension()
            .map(|extension| format!(".{}", extension.to_string_lossy()))
            .unwrap_or_default();
        return Ok(ProcessedPath::rejected(format!(
            "Invalid audio file, unsupported extension: '{extension}'"
        )));
    }
    let results = decide_and_import(
        pool,
        server_folders,
        Found {
            files: vec![path.to_path_buf()],
            folder: None,
            cut_tracks: &[],
        },
        mode,
        artist_id,
        tracked,
    )
    .await?;
    Ok(ProcessedPath {
        results,
        rejections: Vec::new(),
    })
}

/// Lidarr's `ProcessFolder` for a known artist.
async fn process_folder(
    pool: &PgPool,
    server_folders: &Folders,
    folder: &Path,
    name: &str,
    mode: ImportMode,
    artist_id: i32,
    tracked: Option<&TrackedDownload>,
) -> Result<ProcessedPath, sqlx::Error> {
    let artist_paths = music::artist_paths(pool).await?;
    if artist_paths.iter().any(|path| Path::new(path) == folder) {
        tracing::warn!(folder = %folder.display(), "unable to process folder that is mapped to an existing artist");
        return Ok(ProcessedPath::rejected(
            "Import path is mapped to an artist folder",
        ));
    }
    let listed = {
        let folder = folder.to_path_buf();
        tokio::task::spawn_blocking(move || crate::import::media_files::list_audio_files(&folder))
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error)))
    };
    let found = match listed {
        Ok(found) => found,
        Err(error) => {
            tracing::warn!(folder = %folder.display(), %error, "unable to list the folder's audio files");
            Vec::new()
        }
    };
    // Cue sheet images cut into their tracks first (D191).
    let cut = if found.is_empty() {
        CutImages::default()
    } else {
        cue_import::cut_images(pool, folder, &found, name).await
    };
    let files = cut.files(found.into_iter().map(|file| file.path).collect());
    let folder_info = parse_album_title(name);
    let results = if files.is_empty() {
        Ok(Vec::new())
    } else {
        let cut_tracks = cut.tracks();
        decide_and_import(
            pool,
            server_folders,
            Found {
                files,
                folder: folder_info,
                cut_tracks: &cut_tracks,
            },
            mode,
            artist_id,
            tracked,
        )
        .await
    };
    cut.clean_up().await;
    let results = results?;
    let moving = mode.transfer(tracked, false) == Mode::Move;
    let imported = results
        .iter()
        .any(|result| result.result_type() == MusicImportResultType::Imported);
    if moving && imported {
        // Lidarr deletes the folder it was given; here only the release's
        // own goes (D89), as for the shows and movies.
        if is_release_folder(pool, folder, name, artist_id, tracked).await? {
            crate::import::source_folder::delete_music_folder_if_done(pool, folder).await?;
        } else {
            tracing::info!(folder = %folder.display(), "scanned folder kept: its name names another artist or none, and it isn't the download's folder");
        }
    } else if results.is_empty() {
        let issue = {
            let folder = folder.to_path_buf();
            tokio::task::spawn_blocking(move || empty_result_issue(&folder))
                .await
                .ok()
                .flatten()
        };
        if let Some(issue) = issue {
            return Ok(ProcessedPath::rejected(issue));
        }
    }
    Ok(ProcessedPath {
        results,
        rejections: Vec::new(),
    })
}

/// Whether `folder` (named `name`) is the release's own, so it may go
/// after a move: the output folder of the download `tracked`, or a folder
/// whose name gives `artist_id`, the artist its files were imported for.
/// A known download's artist is taken whatever the folder is called, so
/// a scan of a folder many releases share (`/downloads`) naming one
/// download leaves it.
async fn is_release_folder(
    pool: &PgPool,
    folder: &Path,
    name: &str,
    artist_id: i32,
    tracked: Option<&TrackedDownload>,
) -> Result<bool, sqlx::Error> {
    let output = tracked.map(|tracked| tracked.view.output_path.as_str());
    if output.is_some_and(|output| !output.trim().is_empty() && Path::new(output) == folder) {
        return Ok(true);
    }
    Ok(artist_of(pool, &cleaned_folder_name(name)).await? == Some(artist_id))
}

/// The files of one path to decide: the folder's parsed album, if any,
/// and `cut_tracks`, those cut from cue sheet images (always moved).
struct Found<'a> {
    files: Vec<PathBuf>,
    folder: Option<denkeeper_parser::music_title_parser::ParsedAlbumInfo>,
    cut_tracks: &'a [PathBuf],
}

/// The files decided with the artist overridden, then imported.
async fn decide_and_import(
    pool: &PgPool,
    server_folders: &Folders,
    found: Found<'_>,
    mode: ImportMode,
    artist_id: i32,
    tracked: Option<&TrackedDownload>,
) -> Result<Vec<MusicImportResult>, sqlx::Error> {
    let Found {
        files,
        folder,
        cut_tracks,
    } = found;
    let request = MusicImportRequest {
        download: tracked.map(|tracked| DownloadSource {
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
    let decisions = music_import_decisions(
        pool,
        files,
        &request,
        &settings,
        chrono::Local::now().year(),
    )
    .await?;
    let media = crate::media_settings::media_management(pool).await?;
    let client = match tracked {
        Some(tracked) => downloads::download_client(pool, tracked.download_client_id)
            .await?
            .map(|client| (client.definition.name, client.definition.implementation)),
        None => None,
    };
    let output = tracked.map(|tracked| PathBuf::from(&tracked.view.output_path));
    let options = ImportOptions {
        replace_existing: true,
        download: tracked.map(|tracked| ImportedDownload {
            download_id: &tracked.view.download_id,
            client_name: client.as_ref().map(|client| client.0.as_str()),
            client_type: client.as_ref().map(|client| client.1.as_str()),
            output_path: output.as_deref(),
        }),
        mode: mode
            .transfer(tracked, media.copy_using_hardlinks)
            .strict(crate::media_settings::hardlinks_only(pool).await?),
        folder: folder.as_ref(),
        cut_tracks,
        always_rename: false,
        folders: server_folders,
    };
    import_approved_tracks(pool, decisions, &options).await
}

/// Lidarr's archive and executable extensions.
const ARCHIVES: [&str; 13] = [
    ".7z", ".bz2", ".gz", ".r00", ".rar", ".tar.bz2", ".tar.gz", ".tar", ".tb2", ".tbz2", ".tgz",
    ".zip", ".zipx",
];
const EXECUTABLES: [&str; 4] = [".exe", ".bat", ".cmd", ".sh"];

/// Lidarr's `CheckEmptyResultForIssue`: why a folder gave nothing to
/// import. Blocking.
fn empty_result_issue(folder: &Path) -> Option<&'static str> {
    let mut extensions = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(current) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if let Some(extension) = path.extension() {
                extensions.push(format!(".{}", extension.to_string_lossy()));
            }
        }
    }
    let any = |known: &[&str]| {
        extensions.iter().any(|extension| {
            known
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
    };
    if any(&EXECUTABLES) {
        Some("Caution: Found executable file")
    } else if any(&ARCHIVES) {
        Some("Found archive file, might need to be extracted")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_modes_are_lidarrs() {
        assert_eq!(ImportMode::read(Some("Copy")), ImportMode::Copy);
        assert_eq!(ImportMode::read(Some("move")), ImportMode::Move);
        assert_eq!(ImportMode::read(None), ImportMode::Auto);
        assert_eq!(ImportMode::Auto.transfer(None, true), Mode::Move);
        assert_eq!(ImportMode::Copy.transfer(None, true), Mode::HardlinkOrCopy);
        assert_eq!(ImportMode::Copy.transfer(None, false), Mode::Copy);
    }

    #[test]
    fn empty_folders_say_why() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(empty_result_issue(folder.path()), None);
        std::fs::create_dir(folder.path().join("CD1")).unwrap();
        std::fs::write(folder.path().join("CD1/album.RAR"), b"x").unwrap();
        assert_eq!(
            empty_result_issue(folder.path()),
            Some("Found archive file, might need to be extracted")
        );
        std::fs::write(folder.path().join("setup.exe"), b"x").unwrap();
        assert_eq!(
            empty_result_issue(folder.path()),
            Some("Caution: Found executable file")
        );
    }
}

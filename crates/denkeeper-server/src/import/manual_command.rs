//! What the series' and movies' manual import commands share (D63, D68,
//! D151): the `DownloadedEpisodesScan` and `DownloadedMoviesScan` bodies,
//! the import mode, the scanned path's check, the download's lookup, the
//! folder's removal after a move (D89), and the messages they end with.

use std::path::Path;

use denkeeper_db::commands::{Command, CommandError, HandlerResult};
use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_profiles::Library;
use serde::Deserialize;

use crate::import::source_folder;
use crate::import::transfer::Mode;

/// A database error as a command's failure.
pub(crate) fn database_error(error: sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

/// Upstream's `ImportMode`, Sonarr's and Radarr's alike: `None` is `auto`.
pub(crate) fn import_mode(text: Option<&str>) -> Option<Mode> {
    match text.map(str::to_ascii_lowercase).as_deref() {
        Some("move") => Some(Mode::Move),
        Some("copy") => Some(Mode::Copy),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ScanBody {
    path: String,
    download_client_id: Option<String>,
    import_mode: Option<String>,
}

/// What a downloaded scan's folder is to the files imported from it, for
/// its removal after a move (D89).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScannedFolder {
    /// Its own name names the series or movie every imported file went
    /// to: a release's folder (upstream's `ProcessFolder`, which imports
    /// nothing from a folder whose name names none).
    Named,
    /// Its name names nothing imported: its files and subfolders were
    /// matched one by one, as in a downloads folder many releases share.
    Unnamed,
}

/// A downloaded scan's command, read: the path to scan, the download it
/// names, and how its files are to be imported.
pub(crate) struct DownloadedScan {
    /// Trimmed, and there.
    pub path: String,
    /// The download of the body's `downloadClientId`; `None` without one
    /// or for one not known (warned of: the path is imported as a folder).
    pub tracked: Option<TrackedDownload>,
    /// The body's `importMode`; `None` is `auto`.
    pub mode: Option<Mode>,
}

impl DownloadedScan {
    /// Reads the command's body (`name` is the command's, for the error),
    /// checks the path is there and looks the download up in `library`.
    ///
    /// # Errors
    /// An unreadable body, no path, a path that isn't there, or the
    /// database.
    pub(crate) async fn read(
        pool: &PgPool,
        command: &Command,
        library: Library,
        name: &str,
    ) -> Result<Self, CommandError> {
        let body: ScanBody = denkeeper_api::case_insensitive::from_value(command.body.clone())
            .map_err(|error| CommandError::new(format!("Invalid {name} body: {error}")))?;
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
        let tracked = match body
            .download_client_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            Some(id) => {
                let found = downloads::tracked_download_by_download_id(pool, library, id)
                    .await
                    .map_err(database_error)?;
                if found.is_none() {
                    tracing::warn!(download_id = id, %path, "scan for an unknown download; importing as a folder");
                }
                found
            }
            None => None,
        };
        Ok(Self {
            path,
            tracked,
            mode: import_mode(body.import_mode.as_deref()),
        })
    }

    /// The download id the scan's files are imported for.
    pub(crate) fn download_id(&self) -> Option<String> {
        self.tracked
            .as_ref()
            .map(|tracked| tracked.view.download_id.clone())
    }

    /// The failure when nothing in the path can be imported: none found,
    /// or each of `rejected` with its reasons.
    pub(crate) fn nothing_to_import(&self, rejected: &[String]) -> CommandError {
        CommandError::new(if rejected.is_empty() {
            format!("No video files found in {}", self.path)
        } else {
            format!("Nothing imported: {}", rejected.join(" | "))
        })
    }

    /// Whether the scanned path is the output folder of the download the
    /// scan names.
    fn is_download_output(&self) -> bool {
        self.tracked.as_ref().is_some_and(|tracked| {
            !tracked.view.output_path.trim().is_empty()
                && Path::new(&tracked.view.output_path) == Path::new(&self.path)
        })
    }

    /// Upstream's `ProcessFolder` end: a folder imported by moving
    /// (`auto` moves unless the download's client can't let go of its
    /// files) goes once only samples are left (D89), when it is the
    /// release's own: `folder` is [`ScannedFolder::Named`], or the path
    /// is the named download's output folder. A folder whose files were
    /// matched one by one (`/downloads`, say) stays with whatever else is
    /// in it; upstream imports nothing from one.
    ///
    /// # Errors
    /// The database's.
    pub(crate) async fn remove_folder_if_moved(
        &self,
        pool: &PgPool,
        folder: ScannedFolder,
    ) -> Result<(), CommandError> {
        let moving = match self.mode {
            Some(Mode::Move) => true,
            Some(_) => false,
            None => self
                .tracked
                .as_ref()
                .is_none_or(|tracked| tracked.view.can_move_files),
        };
        if !moving {
            return Ok(());
        }
        if folder == ScannedFolder::Unnamed && !self.is_download_output() {
            tracing::info!(path = %self.path, "scanned folder kept: its name names nothing imported and it isn't the download's folder");
            return Ok(());
        }
        source_folder::delete_if_done(pool, Path::new(&self.path))
            .await
            .map_err(database_error)?;
        Ok(())
    }
}

/// A downloaded scan's message: the import's (`None` when it imported
/// nothing), then what was not imported.
pub(crate) fn scan_summary(message: Option<String>, rejected: &[String]) -> String {
    match (message, rejected.is_empty()) {
        (Some(message), true) => message,
        (Some(message), false) => format!("{message}; not imported: {}", rejected.join(" | ")),
        (None, _) => format!("Not imported: {}", rejected.join(" | ")),
    }
}

/// A `ManualImport`'s message: how many of `total` files were imported,
/// and why the others weren't.
///
/// # Errors
/// None imported, with each failure.
pub(crate) fn import_summary(imported: usize, total: usize, failures: &[String]) -> HandlerResult {
    if imported == 0 {
        return Err(CommandError::new(format!(
            "No files imported: {}",
            failures.join("; ")
        )));
    }
    Ok(Some(if failures.is_empty() {
        format!("Manually imported {imported} files")
    } else {
        format!(
            "Manually imported {imported} of {total} files; {}",
            failures.join("; ")
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_modes_read_back() {
        let mode = import_mode(Some("Copy"));
        assert_eq!(mode, Some(Mode::Copy));
        assert_eq!(import_mode(Some("auto")), None);
    }
}

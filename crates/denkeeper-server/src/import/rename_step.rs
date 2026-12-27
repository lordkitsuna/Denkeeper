//! One file's move in a rename, shared by the series', movies' and
//! artists' renames (D44, D143, D177): the dry run's plan (D178), the
//! move with the folders it makes, the record that puts the file back
//! when it fails, and the file's date and permissions after (D93).

use std::future::Future;
use std::path::Path;

use chrono::{DateTime, Utc};
use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_profiles::Library;

use crate::import::rename::move_file;

/// What is checked of the source before it is moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceCheck {
    /// Nothing: the move's own error tells (the series' and movies').
    Unchecked,
    /// It must be a file, or the move fails with "track file path does
    /// not exist" (Lidarr's `MoveTrackFile`).
    MustBeFile,
}

/// What became of one file's rename.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenameOutcome {
    /// Moved, recorded, and its date and permissions set.
    Renamed,
    /// Only planned (dry run) or not moved (warned); nothing recorded.
    Skipped,
}

/// One file's rename: the parts that differ between the libraries.
pub(crate) struct RenameStep<'a> {
    pub pool: &'a PgPool,
    pub library: Library,
    /// The dry run's subject: the series', movie's or artist's title.
    pub title: &'a str,
    /// The folder under which the move's missing folders are counted.
    pub root: &'a Path,
    pub from: &'a Path,
    pub to: &'a Path,
    pub source_check: SourceCheck,
    pub settings: &'a MediaManagementSettingsResource,
    /// The time the file date is set from, by the settings.
    pub file_date: Option<DateTime<Utc>>,
    /// The warning's text when the move fails.
    pub not_renamed: &'static str,
    /// The error's text when the record fails and the file can't be put
    /// back.
    pub not_moved_back: &'static str,
}

impl RenameStep<'_> {
    /// Plans the move in a dry run; otherwise moves the file (warned and
    /// skipped when that fails), awaits `record`, and sets the file's
    /// date and permissions. `record` is not awaited unless the file
    /// moved.
    ///
    /// # Errors
    /// `record`'s, after the file is moved back to `from` (an error
    /// there is logged).
    pub(crate) async fn run<F>(self, record: F) -> Result<RenameOutcome, sqlx::Error>
    where
        F: Future<Output = Result<(), sqlx::Error>>,
    {
        let (from, to) = (self.from, self.to);
        if crate::dry_run::active() {
            crate::dry_run::plan_paths(
                self.pool,
                self.library,
                crate::dry_run::PlannedKind::Rename,
                self.title,
                from,
                to,
            )
            .await;
            return Ok(RenameOutcome::Skipped);
        }
        let moved = {
            let (from, to, root) = (
                from.to_path_buf(),
                to.to_path_buf(),
                self.root.to_path_buf(),
            );
            let source_check = self.source_check;
            tokio::task::spawn_blocking(move || {
                if source_check == SourceCheck::MustBeFile && !from.is_file() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "track file path does not exist",
                    ));
                }
                let made = crate::import::file_attributes::missing_folders(&root, &to);
                move_file(&from, &to).map(|()| made)
            })
            .await
            .unwrap_or_else(|error| Err(std::io::Error::other(error)))
        };
        let made_folders = match moved {
            Ok(made) => made,
            Err(error) => {
                let not_renamed = self.not_renamed;
                tracing::warn!(from = %from.display(), to = %to.display(), %error, "{not_renamed}");
                return Ok(RenameOutcome::Skipped);
            }
        };
        if let Err(error) = record.await {
            // The row still names the old path: put the file back.
            if let Err(back) = std::fs::rename(to, from) {
                let not_moved_back = self.not_moved_back;
                tracing::error!(from = %to.display(), to = %from.display(), %back, "{not_moved_back}");
            }
            return Err(error);
        }
        let settings = self.settings.clone();
        let placed = to.to_path_buf();
        let file_date = self.file_date;
        crate::blocking::run("set placed file attributes", move || {
            crate::import::file_attributes::after_placing(
                &settings,
                &placed,
                file_date,
                &made_folders,
            );
        })
        .await;
        Ok(RenameOutcome::Renamed)
    }
}

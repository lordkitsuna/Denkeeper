//! Dry run mode (D178): chosen on Settings > General, read at start.
//! While it is on, nothing that would change a disk is done. Imports,
//! renames, moves, deletions, metadata and tag writes, backups and grabs
//! are kept in `planned_actions` for System > Dry Run instead, and the
//! library's records stay as they were. The kernel backs this up:
//! [`crate::dry_run_supervisor`] runs the server in a child process that
//! Landlock keeps from writing ([`crate::write_sandbox`]).

use std::path::Path;
use std::sync::OnceLock;

use denkeeper_db::planned_action::NewPlannedAction;
use denkeeper_db::sqlx::PgPool;
use denkeeper_profiles::Library;

/// How firmly the kernel refuses this process's writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Enforcement {
    /// Landlock refuses every write outside the log folder.
    Full,
    /// Landlock refuses most writes; the kernel lacks some of its rules
    /// (truncating files, linking across folders).
    Partial,
    /// Landlock isn't in force, for the reason given: only Denkeeper's
    /// own checks hold.
    Unavailable(String),
}

impl Enforcement {
    /// The form the supervisor hands its child in the environment.
    #[must_use]
    pub fn to_env(&self) -> String {
        match self {
            Self::Full => "full".to_owned(),
            Self::Partial => "partial".to_owned(),
            Self::Unavailable(reason) => format!("unavailable:{reason}"),
        }
    }

    /// Reads [`Self::to_env`]'s form; anything else counts as
    /// unavailable.
    #[must_use]
    pub fn from_env(text: &str) -> Self {
        match text {
            "full" => Self::Full,
            "partial" => Self::Partial,
            other => Self::Unavailable(
                other
                    .strip_prefix("unavailable:")
                    .unwrap_or("the sandbox's state is unknown")
                    .to_owned(),
            ),
        }
    }

    /// One sentence for the pages.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Full => {
                "The kernel (Landlock) refuses making, changing and deleting files outside the \
                 log folder (permissions, dates and attributes aside, which Denkeeper's own checks \
                 hold back)."
                    .to_owned()
            }
            Self::Partial => {
                "The kernel (Landlock) refuses writes, though this kernel lacks some of its rules."
                    .to_owned()
            }
            Self::Unavailable(reason) => format!(
                "The kernel isn't refusing writes ({reason}); only Denkeeper's own checks hold."
            ),
        }
    }
}

static MODE: OnceLock<Enforcement> = OnceLock::new();

/// Turns dry run mode on for this process, before it serves. A second
/// call changes nothing: the mode holds until the process ends.
pub fn start(enforcement: Enforcement) {
    let _ = MODE.set(enforcement);
}

/// Whether dry run mode is on.
#[must_use]
pub fn active() -> bool {
    MODE.get().is_some()
}

/// The kernel's part while dry run mode is on; `None` while it is off.
#[must_use]
pub fn enforcement() -> Option<&'static Enforcement> {
    MODE.get()
}

/// What a dry run didn't do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannedKind {
    Import,
    Rename,
    MoveFolder,
    DeleteFile,
    DeleteFolder,
    CreateFolder,
    Grab,
    RemoveDownload,
    MarkImported,
    WriteMetadata,
    WriteTags,
    Backup,
    DeleteBackup,
    EmptyRecycleBin,
    /// A cue sheet image cut into tracks (D191).
    CutImage,
    /// An item an automatic step would remove from the library (a list
    /// sync's clean): its records, files' rows included, stay.
    RemoveFromLibrary,
    /// A hardlinked library file replaced by a reflink of itself (D216).
    ReflinkFile,
}

impl PlannedKind {
    /// The name System > Dry Run shows.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Import => "Import",
            Self::Rename => "Rename",
            Self::MoveFolder => "Move folder",
            Self::DeleteFile => "Delete file",
            Self::DeleteFolder => "Delete folder",
            Self::CreateFolder => "Create folder",
            Self::Grab => "Grab",
            Self::RemoveDownload => "Remove download",
            Self::MarkImported => "Mark imported in client",
            Self::WriteMetadata => "Write metadata",
            Self::WriteTags => "Write tags",
            Self::Backup => "Back up",
            Self::DeleteBackup => "Delete backup",
            Self::EmptyRecycleBin => "Empty recycle bin",
            Self::CutImage => "Cut cue sheet image",
            Self::RemoveFromLibrary => "Remove from library",
            Self::ReflinkFile => "Reflink file",
        }
    }
}

/// One thing a dry run didn't do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Planned<'a> {
    /// `None` for what belongs to no library (a backup).
    pub library: Option<Library>,
    pub kind: PlannedKind,
    /// The series, movie, artist or release it is for.
    pub subject: &'a str,
    /// The file, folder or release it starts from; may be empty.
    pub source: &'a str,
    /// Where it would have ended; may be empty.
    pub target: &'a str,
}

/// Keeps `planned` for System > Dry Run and logs it. A database error is
/// logged, not returned: what can't be kept still isn't done.
pub async fn plan(pool: &PgPool, planned: &Planned<'_>) {
    tracing::info!(
        action = planned.kind.label(),
        subject = planned.subject,
        source = planned.source,
        target = planned.target,
        "dry run: not done"
    );
    let row = NewPlannedAction {
        library: planned.library,
        action: planned.kind.label(),
        subject: planned.subject,
        source: planned.source,
        target: planned.target,
    };
    if let Err(error) = denkeeper_db::planned_action::record_planned_action(pool, &row).await {
        tracing::warn!(%error, "dry run: the planned action wasn't kept");
    }
}

/// The reason given where dry run mode didn't do something asked for.
pub const NOT_DONE: &str = "Dry run: not done; see System > Dry Run";

/// Keeps a file's import from `source` to `target` ([`plan`]) and returns
/// [`NOT_DONE`], the reason the caller reports.
pub async fn plan_import(
    pool: &PgPool,
    library: Library,
    subject: &str,
    source: &Path,
    target: &Path,
) -> String {
    plan_paths(pool, library, PlannedKind::Import, subject, source, target).await;
    NOT_DONE.to_owned()
}

/// Keeps `kind` from `source` to `target` (an empty `target` for one
/// path) for `subject` of `library` ([`plan`]).
pub async fn plan_paths(
    pool: &PgPool,
    library: Library,
    kind: PlannedKind,
    subject: &str,
    source: &Path,
    target: &Path,
) {
    let (source, target) = (source.to_string_lossy(), target.to_string_lossy());
    let planned = Planned {
        library: Some(library),
        kind,
        subject,
        source: &source,
        target: &target,
    };
    plan(pool, &planned).await;
}

/// For the lowest layers that change a disk: refused in dry run mode,
/// whose callers plan instead (D178). A last check beside the kernel's.
///
/// # Errors
/// `PermissionDenied` while dry run mode is on.
pub fn writes_allowed() -> std::io::Result<()> {
    if active() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            NOT_DONE,
        ));
    }
    Ok(())
}

/// In dry run mode, keeps `planned` ([`plan`]) and returns `true`: the
/// caller skips doing it. Outside it, `false` and nothing else.
pub async fn instead(pool: &PgPool, planned: &Planned<'_>) -> bool {
    if !active() {
        return false;
    }
    plan(pool, planned).await;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforcement_survives_the_environment() {
        for enforcement in [
            Enforcement::Full,
            Enforcement::Partial,
            Enforcement::Unavailable("no Landlock: old kernel".to_owned()),
        ] {
            assert_eq!(
                Enforcement::from_env(&enforcement.to_env()),
                enforcement,
                "{enforcement:?}"
            );
        }
        assert!(
            matches!(Enforcement::from_env("bogus"), Enforcement::Unavailable(_)),
            "unknown text is no promise"
        );
    }
}

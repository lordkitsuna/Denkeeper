//! The kernel refusing a dry run's writes (D178), with Landlock.

use std::path::Path;
use std::path::PathBuf;

use crate::dry_run::Enforcement;

/// Where a sandboxed server may still write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WritableFolders {
    /// The log folder: log files, their archive and retention.
    pub log_folder: Option<PathBuf>,
    /// The Unix socket: only a socket may be made in its folder. The
    /// supervisor removes a stale one, so nothing there can be deleted.
    pub socket_path: Option<PathBuf>,
}

/// Restricts the calling thread, and every process it starts from now on,
/// from changing anything on disk outside `writable` (and `/dev/null`,
/// which child processes write their ignored output to). Reading, listing
/// and running programs stay allowed; so do connections to Unix sockets.
/// Other threads are untouched. Landlock can't be lifted: only a new
/// process from an unrestricted one leaves it.
#[must_use]
pub fn restrict_writes(writable: &WritableFolders) -> Enforcement {
    use landlock::ABI;
    use landlock::AccessFs;
    use landlock::Ruleset;
    use landlock::RulesetAttr;
    use landlock::RulesetCreatedAttr;
    use landlock::RulesetStatus;

    // Every write right up to ABI 3 (making, removing, renaming, linking,
    // writing, truncating). Later ABIs add device ioctls and connecting to
    // Unix sockets, neither of them a write: the database may be behind
    // one.
    let writes = AccessFs::from_write(ABI::V3);
    let restricted = (|| {
        let mut ruleset = Ruleset::default().handle_access(writes)?.create()?;
        if let Some(folder) = &writable.log_folder {
            ruleset = ruleset.add_rules(landlock::path_beneath_rules([folder], writes))?;
        }
        if let Some(folder) = writable.socket_path.as_deref().map(socket_folder) {
            ruleset =
                ruleset.add_rules(landlock::path_beneath_rules([folder], AccessFs::MakeSock))?;
        }
        ruleset = ruleset.add_rules(landlock::path_beneath_rules(
            ["/dev/null"],
            AccessFs::WriteFile | AccessFs::Truncate,
        ))?;
        ruleset.restrict_self()
    })();
    match restricted {
        Ok(status) => match status.ruleset {
            RulesetStatus::FullyEnforced => Enforcement::Full,
            RulesetStatus::PartiallyEnforced => Enforcement::Partial,
            _ => Enforcement::Unavailable("this kernel has no Landlock".to_owned()),
        },
        Err(error) => Enforcement::Unavailable(error.to_string()),
    }
}

/// A folder this process made outside the sandbox's writable folders,
/// for [`prove`] to fail to write in. Removed, with what a failed proof
/// left in it, when dropped.
#[derive(Debug)]
pub struct ProbeFolder(PathBuf);

/// The file [`prove`] tries to make.
const PROBE_FILE: &str = "probe";

impl ProbeFolder {
    /// Makes a fresh folder in the system's temporary folder, unless that
    /// is inside the log folder, where writing is allowed.
    ///
    /// # Errors
    /// When the folder can't be made, or would prove nothing.
    pub fn make(writable: &WritableFolders) -> std::io::Result<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.subsec_nanos());
        let path = std::env::temp_dir().join(format!(
            "denkeeper-sandbox-probe-{}-{nanos}",
            std::process::id()
        ));
        if writable
            .log_folder
            .as_deref()
            .is_some_and(|folder| path.starts_with(folder))
        {
            return Err(std::io::Error::other(
                "the temporary folder is inside the log folder",
            ));
        }
        // `create_dir` refuses a name that exists, a link included.
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ProbeFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join(PROBE_FILE));
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Checks the kernel's answer with a write the sandbox must refuse:
/// making a file in `probe_folder` (a [`ProbeFolder`], which this process
/// could write in before). Run on the restricted thread, after
/// [`restrict_writes`]. A write that goes through, or fails for another
/// reason than a refusal, turns the answer into
/// [`Enforcement::Unavailable`].
#[must_use]
pub fn prove(enforcement: Enforcement, probe_folder: &Path) -> Enforcement {
    if matches!(enforcement, Enforcement::Unavailable(_)) {
        return enforcement;
    }
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(probe_folder.join(PROBE_FILE));
    match made {
        Ok(_) => Enforcement::Unavailable(
            "a test write outside the allowed folders went through".to_owned(),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => enforcement,
        Err(error) => Enforcement::Unavailable(format!(
            "a test write outside the allowed folders failed without being refused ({error})"
        )),
    }
}

/// The folder a socket at `path` is made in; a bare file name's is the
/// working folder.
fn socket_folder(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restricted_thread_writes_only_where_allowed() {
        let root = tempfile::tempdir().expect("temporary folder");
        let logs = root.path().join("logs");
        std::fs::create_dir(&logs).expect("log folder");
        let writable = WritableFolders {
            log_folder: Some(logs.clone()),
            socket_path: None,
        };
        let outside = root.path().join("library.txt");
        let probe = root.path().join("probe-folder");
        std::fs::create_dir(&probe).expect("probe folder");
        // A thread of its own: the restriction stays with it.
        let (enforcement, inside_written, outside_written, removed) =
            std::thread::spawn(move || {
                let enforcement = prove(restrict_writes(&writable), &probe);
                let inside = std::fs::write(logs.join("today.txt"), "log line").is_ok();
                let outside_written = std::fs::write(&outside, "media").is_ok();
                let removed = std::fs::remove_dir(&logs).is_ok();
                (enforcement, inside, outside_written, removed)
            })
            .join()
            .expect("the restricted thread finished");
        if let Enforcement::Unavailable(reason) = &enforcement {
            eprintln!("no Landlock here ({reason}); nothing to check");
            return;
        }
        assert!(inside_written, "the log folder stays writable");
        assert!(!outside_written, "a write elsewhere is refused");
        assert!(!removed, "the log folder itself can't be removed");
        assert!(
            std::fs::write(root.path().join("other.txt"), "free").is_ok(),
            "other threads still write"
        );
    }

    #[test]
    fn a_write_that_goes_through_disproves_the_sandbox() {
        let root = tempfile::tempdir().expect("temporary folder");
        let proven = prove(Enforcement::Full, root.path());
        assert!(
            matches!(&proven, Enforcement::Unavailable(reason) if reason.contains("went through")),
            "an unrestricted write isn't a sandbox: {proven:?}"
        );
        assert_eq!(
            prove(Enforcement::Unavailable("none".to_owned()), root.path()),
            Enforcement::Unavailable("none".to_owned()),
            "no sandbox is left as it was"
        );
    }

    #[test]
    fn a_probe_folder_is_removed_with_what_was_written() {
        let writable = WritableFolders::default();
        let probe = ProbeFolder::make(&writable).expect("probe folder");
        let path = probe.path().to_path_buf();
        let _ = prove(Enforcement::Full, &path);
        assert!(
            path.join(PROBE_FILE).exists(),
            "the unrestricted write made the file"
        );
        drop(probe);
        assert!(!path.exists(), "the folder and its file are gone");
    }

    #[test]
    fn a_probe_folder_isnt_made_in_the_log_folder() {
        let writable = WritableFolders {
            log_folder: Some(std::env::temp_dir()),
            socket_path: None,
        };
        assert!(
            ProbeFolder::make(&writable).is_err(),
            "no probe folder is made in the log folder"
        );
    }
}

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
        // A thread of its own: the restriction stays with it.
        let (enforcement, inside_written, outside_written, removed) =
            std::thread::spawn(move || {
                let enforcement = restrict_writes(&writable);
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
}

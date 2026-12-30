//! Reflinks (D216), Denkeeper's own: upstream has none. A file cloned
//! with `FICLONE` is a file of its own (one link, its own inode) that
//! shares the source's blocks until either is written to, so it takes no
//! space and a later write to one never reaches the other. Btrfs, XFS
//! made with `reflink=1`, bcachefs and ZFS 2.2 or later with block
//! cloning make them; elsewhere the clone fails and the caller goes on
//! to a hard link or a copy. Blocking, but for [`record_made`].

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use denkeeper_db::downloads::ReflinkedSource;
use denkeeper_db::sqlx::PgPool;

/// How a clone is made: `FICLONE` from the second file into the first,
/// or, in the tests, a failure chosen beforehand.
pub(crate) type Cloner = fn(&fs::File, &fs::File) -> io::Result<()>;

/// The kernel's clone: `ioctl(destination, FICLONE, source)`.
pub(crate) fn ficlone(destination: &fs::File, source: &fs::File) -> io::Result<()> {
    rustix::fs::ioctl_ficlone(destination, source).map_err(io::Error::from)
}

/// Clones `source` to `destination`, which mustn't exist: made with the
/// source's permissions and its access and modification times, of its
/// size, and flushed to disk before it is counted on.
///
/// # Errors
/// `destination` exists or can't be made, or the clone failed (another
/// filesystem, one without reflinks: [`unsupported`]); nothing is left at
/// `destination` then.
pub fn clone_file(source: &Path, destination: &Path) -> io::Result<()> {
    clone_file_with(source, destination, ficlone)
}

/// [`clone_file`] by `clone`.
pub(crate) fn clone_file_with(source: &Path, destination: &Path, clone: Cloner) -> io::Result<()> {
    crate::dry_run::writes_allowed()?;
    let from = fs::File::open(source)?;
    let metadata = from.metadata()?;
    let to = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let done = clone(&to, &from).and_then(|()| settle(&to, &metadata));
    if done.is_err() {
        drop(to);
        let _ = fs::remove_file(destination);
    }
    done
}

/// The clone checked against the source's size, given its permissions
/// and times, and flushed.
fn settle(clone: &fs::File, source: &fs::Metadata) -> io::Result<()> {
    if clone.metadata()?.len() != source.len() {
        return Err(io::Error::other(
            "the reflink's size differs from the source's",
        ));
    }
    clone.set_permissions(source.permissions())?;
    let times = fs::FileTimes::new()
        .set_accessed(source.accessed()?)
        .set_modified(source.modified()?);
    clone.set_times(times)?;
    clone.sync_all()
}

/// Whether a clone failed because none can be made there, as opposed to
/// a failure of the file or the disk: another filesystem (`EXDEV`), one
/// without reflinks (`EOPNOTSUPP`, which is Linux's `ENOTSUP`; `ENOTTY`
/// or `ENOSYS` for no such call). Not `EINVAL`: see [`invalid`].
#[must_use]
pub fn unsupported(error: &io::Error) -> bool {
    use rustix::io::Errno;
    Errno::from_io_error(error).is_some_and(|errno| {
        [Errno::XDEV, Errno::OPNOTSUPP, Errno::NOTTY, Errno::NOSYS].contains(&errno)
    })
}

/// Whether a clone failed with `EINVAL`: the filesystem can't clone these
/// two files. Some filesystems without reflinks answer it for every file,
/// but btrfs answers it for one file at a time, a file without
/// copy-on-write (`chattr +C`) cloned into a folder with it, or the other
/// way round, while its other files clone. Alone it says nothing about
/// the filesystem.
#[must_use]
pub fn invalid(error: &io::Error) -> bool {
    rustix::io::Errno::from_io_error(error) == Some(rustix::io::Errno::INVAL)
}

/// The file a reflink was cloned from, read before the clone: the
/// download's file, which keeps this device and inode. Activity > Cleanup
/// reads it back to keep that download, as it keeps one hardlinked into
/// the library; the size guards against an inode number used again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloneSource {
    pub dev: u64,
    pub ino: u64,
    /// Bytes.
    pub size: u64,
    /// The clone's own device and inode ([`Self::made_as`]), which a
    /// rename or a move within its filesystem keeps; zeros until read.
    pub copy: (u64, u64),
}

impl CloneSource {
    #[must_use]
    pub fn from_metadata(metadata: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.len(),
            copy: (0, 0),
        }
    }

    /// This source with the clone made of it, read from the clone (under
    /// any name: a rename keeps its identity). Left without it when the
    /// clone can't be read: the row then protects by its path alone.
    #[must_use]
    pub fn made_as(mut self, clone: &Path) -> Self {
        use std::os::unix::fs::MetadataExt;
        if let Ok(metadata) = fs::symlink_metadata(clone) {
            self.copy = (metadata.dev(), metadata.ino());
        }
        self
    }

    /// The row recording `library_path` as a reflink of this file.
    #[must_use]
    pub fn recorded_at(self, library_path: &Path) -> ReflinkedSource {
        ReflinkedSource {
            library_path: library_path.to_string_lossy().into_owned(),
            source_dev: self.dev,
            source_ino: self.ino,
            source_size: self.size,
            library_dev: self.copy.0,
            library_ino: self.copy.1,
        }
    }
}

/// Records each of `made` (a library file and what it was cloned from)
/// after the files are in place; a failure is logged, and leaves only
/// that download listed in Activity > Cleanup as before.
pub(crate) async fn record_made(pool: &PgPool, made: &[(PathBuf, CloneSource)]) {
    for (library_path, source) in made {
        let row = source.recorded_at(library_path);
        if let Err(error) = denkeeper_db::downloads::record_reflinked_source(pool, &row).await {
            tracing::warn!(
                path = %library_path.display(),
                %error,
                "reflink not recorded: Activity > Cleanup may list its download"
            );
        }
    }
}

/// [`clone_file`] tried by an import before a hard link or a copy: `true`
/// once `destination` is the clone. A failure is logged for debugging
/// only, as the next way is tried and reports its own.
pub(crate) fn try_clone(source: &Path, destination: &Path, clone: Cloner) -> bool {
    match clone_file_with(source, destination, clone) {
        Ok(()) => true,
        Err(error) => {
            tracing::debug!(
                source = %source.display(),
                destination = %destination.display(),
                %error,
                "no reflink; trying the next way"
            );
            false
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::time::{Duration, SystemTime};

    use super::*;

    /// Whether `folder`'s filesystem makes reflinks: a probe file cloned
    /// there and removed.
    pub(crate) fn reflinks_in(folder: &Path) -> bool {
        let probe = folder.join("probe");
        let clone = folder.join("probe-clone");
        fs::write(&probe, b"probe").expect("probe written");
        let made = clone_file(&probe, &clone).is_ok();
        let _ = fs::remove_file(&clone);
        fs::remove_file(&probe).expect("probe removed");
        made
    }

    /// A clone that fails as a filesystem without reflinks does.
    pub(crate) fn no_reflinks(_: &fs::File, _: &fs::File) -> io::Result<()> {
        Err(rustix::io::Errno::OPNOTSUPP.into())
    }

    /// A clone that fails as btrfs does for one file whose copy-on-write
    /// differs from its folder's.
    pub(crate) fn not_these_files(_: &fs::File, _: &fs::File) -> io::Result<()> {
        Err(rustix::io::Errno::INVAL.into())
    }

    /// A stand-in for a clone on any filesystem: the source's bytes
    /// copied into the destination, a file of its own as a reflink is.
    pub(crate) fn copying(destination: &fs::File, source: &fs::File) -> io::Result<()> {
        let (mut to, mut from) = (destination, source);
        io::copy(&mut from, &mut to)?;
        Ok(())
    }

    #[test]
    fn a_failed_clone_leaves_nothing_behind() {
        let folder = tempfile::tempdir().expect("folder");
        let source = folder.path().join("a.mkv");
        fs::write(&source, b"video").expect("source");
        let clone = folder.path().join("b.mkv");
        let error = clone_file_with(&source, &clone, no_reflinks).expect_err("refused");
        assert!(
            unsupported(&error),
            "a filesystem without reflinks: {error}"
        );
        assert!(!clone.exists(), "the empty file made for it is removed");
        assert!(
            !try_clone(&source, &clone, no_reflinks),
            "the import goes on to the next way"
        );
        assert!(!clone.exists(), "still nothing there");
    }

    #[test]
    fn only_a_missing_kind_of_clone_counts_as_unsupported() {
        for errno in [
            rustix::io::Errno::XDEV,
            rustix::io::Errno::OPNOTSUPP,
            rustix::io::Errno::NOTTY,
            rustix::io::Errno::NOSYS,
        ] {
            assert!(
                unsupported(&errno.into()),
                "{errno:?} means no reflinks there"
            );
            assert!(!invalid(&errno.into()), "{errno:?} is not EINVAL");
        }
        // EINVAL may be one file's (btrfs and `chattr +C`): the caller
        // decides from the filesystem's other files.
        let einval: io::Error = rustix::io::Errno::INVAL.into();
        assert!(!unsupported(&einval), "EINVAL alone: {einval}");
        assert!(invalid(&einval), "EINVAL is told apart: {einval}");
        for errno in [
            rustix::io::Errno::NOSPC,
            rustix::io::Errno::IO,
            rustix::io::Errno::ACCESS,
        ] {
            assert!(
                !unsupported(&errno.into()),
                "{errno:?} is the file's or the disk's"
            );
        }
        assert!(
            !unsupported(&io::Error::other("no errno")),
            "an error without a number is no filesystem's"
        );
    }

    #[test]
    fn an_existing_destination_is_never_replaced() {
        let folder = tempfile::tempdir().expect("folder");
        let source = folder.path().join("a.mkv");
        fs::write(&source, b"video").expect("source");
        let taken = folder.path().join("b.mkv");
        fs::write(&taken, b"other").expect("taken");
        let error = clone_file(&source, &taken).expect_err("taken");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(fs::read(&taken).expect("read"), b"other", "left alone");
    }

    /// Wherever the test runs: a filesystem with reflinks makes a file of
    /// its own with the source's bytes, mode and time; one without leaves
    /// nothing.
    #[test]
    fn a_clone_is_a_file_of_its_own_where_the_filesystem_makes_them() {
        let folder = tempfile::tempdir().expect("folder");
        let supported = reflinks_in(folder.path());
        let source = folder.path().join("a.mkv");
        fs::write(&source, b"video").expect("source");
        fs::set_permissions(&source, fs::Permissions::from_mode(0o640)).expect("mode");
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        fs::File::options()
            .write(true)
            .open(&source)
            .and_then(|file| file.set_modified(then))
            .expect("time");
        let clone = folder.path().join("b.mkv");
        let made = clone_file(&source, &clone);
        assert_eq!(made.is_ok(), supported, "{made:?}");
        if !supported {
            assert!(!clone.exists(), "nothing left without reflinks");
            return;
        }
        let (from, to) = (
            fs::metadata(&source).expect("source"),
            fs::metadata(&clone).expect("clone"),
        );
        assert_ne!(from.ino(), to.ino(), "its own inode");
        assert_eq!(to.nlink(), 1, "one link");
        assert_eq!(to.mode() & 0o777, 0o640, "the source's permissions");
        assert_eq!(to.modified().expect("time"), then, "the source's time");
        fs::write(&clone, b"changed").expect("written");
        assert_eq!(fs::read(&source).expect("read"), b"video", "untouched");
    }
}

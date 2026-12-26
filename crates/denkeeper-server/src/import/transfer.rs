//! Putting a file in the library (upstream's `EpisodeFileMovingService` and
//! `DiskTransferService`; D28): placed under a temporary name first, given
//! its name once the database has recorded it. Blocking functions, but
//! for [`Staged`], whose steps run them on the blocking pool.

use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};

use denkeeper_db::sqlx;

/// How the file reaches the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Torrents keep seeding: a hardlink, else a copy.
    HardlinkOrCopy,
    /// Usenet: the source goes once the import is recorded.
    Move,
    /// Torrents with hardlinks turned off (D54): always a copy.
    Copy,
    /// Torrents with Hardlinks Only on (D191): a hardlink, never a copy;
    /// the import fails when the library is on another filesystem.
    Hardlink,
}

impl Mode {
    /// With Hardlinks Only on, a hardlink-or-copy becomes a hardlink.
    #[must_use]
    pub fn strict(self, hardlinks_only: bool) -> Self {
        if hardlinks_only && self == Self::HardlinkOrCopy {
            Self::Hardlink
        } else {
            self
        }
    }
}

/// The temporary name next to `destination`; the disk scan skips it.
#[must_use]
pub fn temporary_path(destination: &Path) -> PathBuf {
    let mut name = destination
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(".partial~");
    destination.with_file_name(name)
}

/// Places `source` at the temporary path of `destination` (folders made as
/// needed). Returns that path.
///
/// # Errors
/// The folder can't be made or the file can't be linked or copied.
pub fn place(source: &Path, destination: &Path, mode: Mode) -> io::Result<PathBuf> {
    crate::dry_run::writes_allowed()?;
    if let Some(folder) = destination.parent() {
        fs::create_dir_all(folder)?;
    }
    let temporary = temporary_path(destination);
    if temporary.exists() {
        fs::remove_file(&temporary)?;
    }
    if mode == Mode::Hardlink {
        fs::hard_link(source, &temporary).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("not hardlinked, and Hardlinks Only forbids a copy: {error}"),
            )
        })?;
        return Ok(temporary);
    }
    let linked = mode == Mode::HardlinkOrCopy && fs::hard_link(source, &temporary).is_ok();
    if !linked {
        // A move between filesystems is a copy too; within one, a rename
        // waits until the import is recorded.
        if mode == Mode::Move && fs::hard_link(source, &temporary).is_ok() {
            return Ok(temporary);
        }
        copy_checked(source, &temporary)?;
    }
    Ok(temporary)
}

/// A copy flushed to disk and of the source's size, as upstream checks
/// its transfers, before anything may count on it (a move then deletes
/// the source). A short copy is removed.
fn copy_checked(source: &Path, copy: &Path) -> io::Result<()> {
    let copied = fs::copy(source, copy)?;
    let checked = fs::File::open(copy)
        .and_then(|file| file.sync_all())
        .and_then(|()| fs::metadata(source))
        .and_then(|source| {
            if source.len() == copied && fs::metadata(copy)?.len() == copied {
                Ok(())
            } else {
                Err(io::Error::other(
                    "the copy's size differs from the source's",
                ))
            }
        });
    if checked.is_err() {
        let _ = fs::remove_file(copy);
    }
    checked
}

/// After the import is recorded: the file takes its name (replacing a file
/// there) and, for a move, the source goes.
///
/// # Errors
/// The rename or the removal failed; the caller logs it with both paths.
pub fn finish(temporary: &Path, destination: &Path, source: &Path, mode: Mode) -> io::Result<()> {
    crate::dry_run::writes_allowed()?;
    fs::rename(temporary, destination)?;
    if mode == Mode::Move && source != destination {
        fs::remove_file(source)?;
    }
    Ok(())
}

/// A file that was at an import's destination, set aside in a hidden
/// folder beside it (same filesystem, a rename) while the import's record
/// is uncommitted. Recycled once the record commits; put back if it
/// doesn't. Recycling then, not before naming, keeps a copy to a recycle
/// bin on another filesystem out of the open transaction (D181).
#[derive(Debug)]
#[must_use = "recycle it after the commit, or restore it"]
pub struct SetAside {
    path: PathBuf,
    original: PathBuf,
}

/// The hidden folder replaced files wait in; scans skip dot folders.
const SET_ASIDE_FOLDER: &str = ".replaced~";

impl SetAside {
    /// After the commit: into the recycle bin's `subfolder`, or deleted
    /// without a bin (upstream recycles every replaced file). Logged on
    /// failure, the import standing. Blocking.
    pub fn recycle(self, bin: &str, subfolder: &str) {
        if let Err(error) = crate::import::recycle_bin::recycle_file_to(bin, &self.path, subfolder)
        {
            tracing::warn!(path = %self.original.display(), %error, "replaced file not deleted");
        }
        self.remove_folder();
    }

    /// The import wasn't recorded: the old file back in its place,
    /// replacing the new one. Blocking.
    pub fn restore(self) {
        if let Err(error) = fs::rename(&self.path, &self.original) {
            tracing::error!(
                from = %self.path.display(),
                to = %self.original.display(),
                %error,
                "replaced file not put back"
            );
        }
        self.remove_folder();
    }

    fn remove_folder(&self) {
        if let Some(folder) = self.path.parent() {
            let _ = fs::remove_dir(folder);
        }
    }
}

/// While the import's record is still uncommitted: the placed file takes
/// its name. With `set_aside_old`, a file of that name already there is
/// first set aside ([`SetAside`]), and comes back if the rename fails;
/// without, the rename replaces it. On failure the temporary file is
/// removed too, so the caller rolls back and nothing of the import is
/// left.
///
/// # Errors
/// Setting the old file aside or the rename failed: the new file isn't
/// in place.
pub fn take_name(
    temporary: &Path,
    destination: &Path,
    set_aside_old: bool,
) -> io::Result<Option<SetAside>> {
    let aside = if set_aside_old && destination.is_file() {
        let set_aside = crate::dry_run::writes_allowed().and_then(|()| {
            let folder = destination
                .parent()
                .unwrap_or(Path::new(""))
                .join(SET_ASIDE_FOLDER);
            fs::create_dir_all(&folder)?;
            let path = folder.join(destination.file_name().unwrap_or_default());
            fs::rename(destination, &path)?;
            Ok(SetAside {
                path,
                original: destination.to_path_buf(),
            })
        });
        match set_aside {
            Ok(aside) => Some(aside),
            Err(error) => {
                abandon(temporary);
                return Err(error);
            }
        }
    } else {
        None
    };
    let named = crate::dry_run::writes_allowed().and_then(|()| fs::rename(temporary, destination));
    let Err(error) = named else {
        return Ok(aside);
    };
    abandon(temporary);
    if let Some(aside) = aside {
        aside.restore();
    }
    Err(error)
}

/// After a move's import is committed: the source goes. A failure leaves
/// a copy behind, which is logged rather than undoing the import.
pub fn remove_moved_source(source: &Path, destination: &Path, mode: Mode) {
    if mode != Mode::Move || source == destination {
        return;
    }
    let removed = crate::dry_run::writes_allowed().and_then(|()| fs::remove_file(source));
    if let Err(error) = removed {
        tracing::warn!(path = %source.display(), %error, "moved file's source not removed");
    }
}

/// Undoes [`place`] when the import couldn't be recorded.
pub fn abandon(temporary: &Path) {
    if let Err(error) = fs::remove_file(temporary) {
        tracing::warn!(path = %temporary.display(), %error, "temporary import file not removed");
    }
}

/// An import's file placed under its temporary name, the steps the
/// series', movies' and music imports share up to the commit: placed,
/// recorded (abandoned if the record fails), then named and committed
/// together (D181).
pub(crate) struct Staged {
    temporary: PathBuf,
    destination: PathBuf,
    /// The folders from the root down to the destination's that placing
    /// the file made; they get the permissions after (D93).
    pub made_folders: Vec<PathBuf>,
}

impl Staged {
    /// [`place`] on the blocking pool, the folders it makes under `root`
    /// counted first.
    ///
    /// # Errors
    /// [`place`]'s, or the blocking task's.
    pub(crate) async fn stage(
        root: &Path,
        source: &Path,
        destination: &Path,
        mode: Mode,
    ) -> io::Result<Self> {
        let (root, source, destination) = (
            root.to_path_buf(),
            source.to_path_buf(),
            destination.to_path_buf(),
        );
        tokio::task::spawn_blocking(move || {
            let made_folders = crate::import::file_attributes::missing_folders(&root, &destination);
            place(&source, &destination, mode).map(|temporary| Self {
                temporary,
                destination,
                made_folders,
            })
        })
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error)))
    }

    /// Awaits the import's record; when it fails, the placed file is
    /// abandoned.
    ///
    /// # Errors
    /// The record's.
    pub(crate) async fn recorded<T, F>(&self, record: F) -> Result<T, sqlx::Error>
    where
        F: Future<Output = Result<T, sqlx::Error>>,
    {
        let recorded = record.await;
        if recorded.is_err() {
            abandon(&self.temporary);
        }
        recorded
    }

    /// The file takes its name ([`take_name`], setting aside one there
    /// with `set_aside_old`), then the record commits. `Ok(Err(..))` when
    /// the name couldn't be taken: the transaction is rolled back and
    /// nothing of the import is left. The set-aside file, if any, is the
    /// caller's to recycle.
    ///
    /// # Errors
    /// The commit's, logged with `not_recorded` after the set-aside file
    /// is put back.
    pub(crate) async fn name_and_commit(
        &self,
        set_aside_old: bool,
        transaction: sqlx::Transaction<'static, sqlx::Postgres>,
        not_recorded: &'static str,
    ) -> Result<io::Result<Option<SetAside>>, sqlx::Error> {
        let named = {
            let (temporary, destination) = (self.temporary.clone(), self.destination.clone());
            tokio::task::spawn_blocking(move || take_name(&temporary, &destination, set_aside_old))
                .await
                .unwrap_or_else(|error| Err(io::Error::other(error)))
        };
        let aside = match named {
            Ok(aside) => aside,
            Err(error) => {
                drop(transaction);
                return Ok(Err(error));
            }
        };
        if let Err(error) = transaction.commit().await {
            tracing::error!(path = %self.destination.display(), %error, "{not_recorded}");
            if let Some(aside) = aside {
                let _ = tokio::task::spawn_blocking(move || aside.restore()).await;
            }
            return Err(error);
        }
        Ok(Ok(aside))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_checked() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("a.mkv");
        fs::write(&source, b"video").unwrap();
        let copy = folder.path().join("b.mkv");
        copy_checked(&source, &copy).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"video");
    }
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn hardlinks_only_refuses_a_copy() {
        let root = tempfile::tempdir().expect("temp");
        let source = root.path().join("dl/Show.S01E01.mkv");
        fs::create_dir_all(source.parent().expect("parent")).expect("folder");
        fs::write(&source, b"video").expect("source");
        assert_eq!(Mode::HardlinkOrCopy.strict(true), Mode::Hardlink);
        assert_eq!(Mode::Copy.strict(true), Mode::Copy);
        assert_eq!(Mode::HardlinkOrCopy.strict(false), Mode::HardlinkOrCopy);
        let destination = root.path().join("tv/Show/Show.S01E01.mkv");
        let temporary = place(&source, &destination, Mode::Hardlink).expect("same filesystem");
        finish(&temporary, &destination, &source, Mode::Hardlink).expect("named");
        assert!(source.exists(), "kept seeding");
        // A source that can't be linked (here: gone) isn't copied.
        let missing = root.path().join("dl/gone.mkv");
        let error =
            place(&missing, &root.path().join("tv/x.mkv"), Mode::Hardlink).expect_err("no copy");
        assert!(error.to_string().contains("Hardlinks Only"), "{error}");
    }

    #[test]
    fn hardlinks_then_names_the_file() {
        let root = tempfile::tempdir().expect("folder");
        let source = root.path().join("download/Show.S01E01.mkv");
        fs::create_dir_all(source.parent().expect("parent")).expect("folder");
        fs::write(&source, b"video").expect("file");
        let destination = root.path().join("tv/Show/Season 1/Show.S01E01.mkv");
        let temporary = place(&source, &destination, Mode::HardlinkOrCopy).expect("placed");
        assert!(temporary.ends_with("Show.S01E01.mkv.partial~"));
        assert!(!destination.exists(), "not named before it is recorded");
        finish(&temporary, &destination, &source, Mode::HardlinkOrCopy).expect("named");
        assert_eq!(fs::read(&destination).expect("read"), b"video");
        assert!(source.exists(), "the torrent keeps its file");
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(&source).expect("source").ino(),
            fs::metadata(&destination).expect("destination").ino(),
            "same file: a hardlink"
        );
    }

    #[test]
    fn moves_remove_the_source_and_abandon_cleans_up() {
        let root = tempfile::tempdir().expect("folder");
        let source = root.path().join("Show.S01E02.mkv");
        fs::write(&source, b"video").expect("file");
        let destination = root.path().join("tv/Show.S01E02.mkv");
        let temporary = place(&source, &destination, Mode::Move).expect("placed");
        finish(&temporary, &destination, &source, Mode::Move).expect("named");
        assert!(!source.exists());
        assert!(destination.exists());
        let again = root.path().join("Show.S01E03.mkv");
        fs::write(&again, b"video").expect("file");
        let temporary =
            place(&again, &root.path().join("tv/Show.S01E03.mkv"), Mode::Move).expect("placed");
        abandon(&temporary);
        assert!(!temporary.exists());
        assert!(again.exists(), "the source stays");
    }

    #[test]
    fn taking_the_name_sets_the_old_file_aside_then_recycles_it() {
        let root = tempfile::tempdir().expect("folder");
        let bin = root.path().join("bin");
        let source = root.path().join("Show.S01E01.mkv");
        fs::write(&source, b"new").expect("file");
        let destination = root.path().join("tv/Show/Show.S01E01.mkv");
        fs::create_dir_all(destination.parent().expect("parent")).expect("folder");
        fs::write(&destination, b"old").expect("old file");
        let temporary = place(&source, &destination, Mode::Move).expect("placed");
        let aside = take_name(&temporary, &destination, true)
            .expect("named")
            .expect("set aside");
        assert_eq!(fs::read(&destination).expect("read"), b"new");
        assert!(!bin.exists(), "nothing recycled before the commit");
        aside.recycle(bin.to_str().expect("utf-8"), "Show");
        assert_eq!(
            fs::read(bin.join("Show/Show.S01E01.mkv")).expect("bin"),
            b"old"
        );
        assert!(
            !root.path().join("tv/Show").join(SET_ASIDE_FOLDER).exists(),
            "the hidden folder goes"
        );
        assert!(source.exists(), "the source goes only after the commit");
        remove_moved_source(&source, &destination, Mode::Move);
        assert!(!source.exists());
    }

    #[test]
    fn a_failed_rename_or_commit_puts_the_old_file_back() {
        let root = tempfile::tempdir().expect("folder");
        let source = root.path().join("Show.S01E01.mkv");
        fs::write(&source, b"new").expect("file");
        let destination = root.path().join("tv/Show.S01E01.mkv");
        fs::create_dir_all(destination.parent().expect("parent")).expect("folder");
        fs::write(&destination, b"old").expect("old file");
        let temporary = place(&source, &destination, Mode::Copy).expect("placed");
        // The temporary file gone makes the rename fail.
        fs::remove_file(&temporary).expect("removed");
        take_name(&temporary, &destination, true).expect_err("rename fails");
        assert_eq!(fs::read(&destination).expect("read"), b"old", "put back");
        assert!(source.exists());

        // Named, but the record didn't commit.
        let temporary = place(&source, &destination, Mode::Copy).expect("placed");
        let aside = take_name(&temporary, &destination, true)
            .expect("named")
            .expect("set aside");
        aside.restore();
        assert_eq!(fs::read(&destination).expect("read"), b"old", "put back");
    }
}

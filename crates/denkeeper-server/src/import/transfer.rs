//! Putting a file in the library (upstream's `EpisodeFileMovingService` and
//! `DiskTransferService`; D28): placed under a temporary name first, given
//! its name once the database has recorded it. Blocking functions, but
//! for [`Staged`], whose steps run them on the blocking pool.

use std::ffi::OsStr;
use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};

use denkeeper_db::sqlx;

use crate::import::reflink;
use crate::import::reflink::CloneSource;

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
    place_by(source, destination, mode, None).map(|placed| placed.temporary)
}

/// A file [`place_with`] placed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct Placed {
    /// Where it is: the destination's temporary name.
    pub temporary: PathBuf,
    /// The source as it was before it was cloned, when the file is a
    /// reflink of it; `None` for a hard link or a copy (D216).
    pub reflink_of: Option<CloneSource>,
}

/// [`place`], with Use Reflinks on (D216) a reflink tried first: before
/// the hard link of a hardlink-or-copy and of Hardlinks Only (a reflink
/// takes no space either), and in place of every copy, a move's between
/// filesystems included, which is made only when no reflink can be.
/// Says whether the file is a reflink, so that the caller records it.
///
/// # Errors
/// [`place`]'s.
pub fn place_with(
    source: &Path,
    destination: &Path,
    mode: Mode,
    reflinks: bool,
) -> io::Result<Placed> {
    let clone: reflink::Cloner = reflink::ficlone;
    place_by(source, destination, mode, reflinks.then_some(clone))
}

/// [`place`], reflinks made by `clone` when there is one. The source's
/// identity is read before anything is placed; a clone made of a source
/// that couldn't be read, or for a move (whose source goes), is reported
/// as no reflink, so nothing is recorded for it. A source that already is
/// the destination ([`same_file`]: another spelling of its path, or
/// another hard link of it) is never cloned: the clone would be a new
/// file put in the old one's place, which [`finish`] and [`take_name`]
/// leave untouched when the placed file is the destination's own.
fn place_by(
    source: &Path,
    destination: &Path,
    mode: Mode,
    clone: Option<reflink::Cloner>,
) -> io::Result<Placed> {
    crate::dry_run::writes_allowed()?;
    let clone = match clone {
        Some(_) if same_file(source, destination).unwrap_or(false) => None,
        clone => clone,
    };
    if let Some(folder) = destination.parent() {
        fs::create_dir_all(folder)?;
    }
    let temporary = temporary_path(destination);
    if temporary.exists() {
        fs::remove_file(&temporary)?;
    }
    let source_identity = match clone {
        Some(_) if mode != Mode::Move => fs::metadata(source)
            .ok()
            .map(|metadata| CloneSource::from_metadata(&metadata)),
        _ => None,
    };
    let cloned = || clone.is_some_and(|cloner| reflink::try_clone(source, &temporary, cloner));
    let reflinked = |temporary: PathBuf| Placed {
        reflink_of: source_identity.map(|source| source.made_as(&temporary)),
        temporary,
    };
    let not_reflinked = |temporary: PathBuf| Placed {
        temporary,
        reflink_of: None,
    };
    // A move within a filesystem is a rename once the import is recorded
    // (the link stands in for it until then), so it never reflinks.
    if mode != Mode::Move && cloned() {
        return Ok(reflinked(temporary));
    }
    if mode == Mode::Hardlink {
        fs::hard_link(source, &temporary).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("not hardlinked, and Hardlinks Only forbids a copy: {error}"),
            )
        })?;
        return Ok(not_reflinked(temporary));
    }
    let linked = mode == Mode::HardlinkOrCopy && fs::hard_link(source, &temporary).is_ok();
    if !linked {
        // A move between filesystems is a copy too; within one, a rename
        // waits until the import is recorded.
        if mode == Mode::Move && fs::hard_link(source, &temporary).is_ok() {
            return Ok(not_reflinked(temporary));
        }
        // A move's source goes once the import is recorded: nothing to
        // keep, so its reflink isn't one to record.
        if mode == Mode::Move && cloned() {
            return Ok(not_reflinked(temporary));
        }
        copy_checked(source, &temporary)?;
    }
    Ok(not_reflinked(temporary))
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

/// Whether `a` and `b` are one file, told by device and inode with links
/// followed: the same path spelled through a symlinked or bind-mounted
/// folder, in another letter case on a case-insensitive filesystem, or
/// another hard link. `false` when either is missing.
///
/// # Errors
/// Either can't be read for another reason than being missing.
pub fn same_file(a: &Path, b: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let read = |path: &Path| match fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    };
    Ok(match (read(a)?, read(b)?) {
        (Some(a), Some(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    })
}

/// Whether `a` and `b` are one name in one folder, so removing one removes
/// the other: equal, or in the same folder ([`same_file`]) under the same
/// name, or under names differing only in letter case when they are the
/// same file (a case-insensitive filesystem). Unlike [`same_file`], not a
/// second hard link, whose removal loses nothing: once a move has linked
/// its file into place the destination always is the source's file.
fn same_entry(a: &Path, b: &Path) -> io::Result<bool> {
    if a == b {
        return Ok(true);
    }
    let (Some(folder_a), Some(name_a), Some(folder_b), Some(name_b)) =
        (a.parent(), a.file_name(), b.parent(), b.file_name())
    else {
        return Ok(false);
    };
    if !same_file(folder_a, folder_b)? {
        return Ok(false);
    }
    if name_a == name_b {
        return Ok(true);
    }
    let lowercase = |name: &OsStr| name.to_string_lossy().to_lowercase();
    Ok(lowercase(name_a) == lowercase(name_b) && same_file(a, b)?)
}

/// After the import is recorded: the file takes its name (replacing a file
/// there) and, for a move, the source goes, unless it is the destination
/// itself under another path. A destination that already is the placed
/// file only loses the temporary name: renaming a link onto its own file
/// does nothing (POSIX) and would leave the temporary name behind.
///
/// # Errors
/// The rename or the removal failed; the caller logs it with both paths.
pub fn finish(temporary: &Path, destination: &Path, source: &Path, mode: Mode) -> io::Result<()> {
    crate::dry_run::writes_allowed()?;
    if same_file(temporary, destination)? {
        fs::remove_file(temporary)?;
    } else {
        fs::rename(temporary, destination)?;
    }
    if mode == Mode::Move && !same_entry(source, destination)? {
        fs::remove_file(source)?;
    }
    Ok(())
}

/// Renames `from` to `to`, never over another file: one at `to` (a link
/// counts, even a broken one) fails the rename, as upstream's `MoveFile`
/// refuses an existing destination. `to` that is `from` itself under
/// another spelling (letter case on a case-insensitive filesystem) is
/// renamed. Checked, then renamed: a file made at `to` in between is still
/// replaced.
///
/// # Errors
/// `AlreadyExists` when another file is at `to`; `to` can't be read; the
/// rename's.
pub fn rename_unless_taken(from: &Path, to: &Path) -> io::Result<()> {
    crate::dry_run::writes_allowed()?;
    match fs::symlink_metadata(to) {
        Ok(_) if !same_entry(from, to)? => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} already exists", to.display()),
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::rename(from, to)
}

/// A file that was at an import's destination, set aside in a hidden
/// folder beside it (same filesystem, a rename) while the import's record
/// is uncommitted. Recycled once the record commits; put back if it
/// doesn't. Recycling then, not before naming, keeps a copy to a recycle
/// bin on another filesystem out of the open transaction (D181). Each
/// file set aside has a numbered folder of its own in the hidden one, so
/// a second replace of the same name, or one after a file was left
/// there (a recycle or a restore that failed), never overwrites it.
#[derive(Debug)]
#[must_use = "recycle it after the commit, or restore it"]
pub struct SetAside {
    path: PathBuf,
    original: PathBuf,
}

/// The hidden folder replaced files wait in; scans skip dot folders.
const SET_ASIDE_FOLDER: &str = ".replaced~";

impl SetAside {
    /// Sets aside the file at `destination` ([`SetAside`]). Blocking.
    ///
    /// # Errors
    /// The hidden folder can't be made or the file can't be moved into
    /// it; the file is then where it was.
    fn take(destination: &Path) -> io::Result<Self> {
        crate::dry_run::writes_allowed()?;
        let hidden = destination
            .parent()
            .unwrap_or(Path::new(""))
            .join(SET_ASIDE_FOLDER);
        let folder = own_folder(&hidden)?;
        let path = folder.join(destination.file_name().unwrap_or_default());
        if let Err(error) = fs::rename(destination, &path) {
            let _ = fs::remove_dir(&folder);
            let _ = fs::remove_dir(&hidden);
            return Err(error);
        }
        Ok(Self {
            path,
            original: destination.to_path_buf(),
        })
    }

    /// After the commit: into the recycle bin's `subfolder`, or deleted
    /// without a bin (upstream recycles every replaced file). On failure
    /// the import stands and the file stays where it was set aside,
    /// which the log names. Blocking.
    pub fn recycle(self, bin: &str, subfolder: &str) {
        if let Err(error) = crate::import::recycle_bin::recycle_file_to(bin, &self.path, subfolder)
        {
            tracing::error!(
                path = %self.original.display(),
                kept = %self.path.display(),
                %error,
                "replaced file not deleted"
            );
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

    /// Its own folder, then the hidden one, each only when empty.
    fn remove_folder(&self) {
        if let Some(folder) = self.path.parent() {
            let _ = fs::remove_dir(folder);
            if let Some(hidden) = folder.parent() {
                let _ = fs::remove_dir(hidden);
            }
        }
    }
}

/// A new numbered folder in `hidden` (made when missing: another set-aside
/// file's removal may have just taken it), made here and so no other
/// set-aside file's, another process's included.
fn own_folder(hidden: &Path) -> io::Result<PathBuf> {
    for number in 1..=10_000_u32 {
        let folder = hidden.join(number.to_string());
        let made = fs::create_dir(&folder).or_else(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                fs::create_dir_all(hidden).and_then(|()| fs::create_dir(&folder))
            } else {
                Err(error)
            }
        });
        match made {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(format!(
        "no free folder left in {}: files set aside before are still there",
        hidden.display()
    )))
}

/// While the import's record is still uncommitted: the placed file takes
/// its name. With `set_aside_old`, a file of that name already there is
/// first set aside ([`SetAside`]), and comes back if the rename fails;
/// without, the rename replaces it. A destination that already is the
/// placed file (linked from the destination itself under another path,
/// or from another link to it) is neither set aside nor renamed onto,
/// which would leave it only under the hidden name to be recycled; the
/// temporary name just goes. On failure the temporary file is removed
/// too, so the caller rolls back and nothing of the import is left.
///
/// # Errors
/// Setting the old file aside or the rename failed: the new file isn't
/// in place.
pub fn take_name(
    temporary: &Path,
    destination: &Path,
    set_aside_old: bool,
) -> io::Result<Option<SetAside>> {
    match same_file(temporary, destination) {
        Ok(false) => {}
        Ok(true) => {
            abandon(temporary);
            return Ok(None);
        }
        Err(error) => {
            abandon(temporary);
            return Err(error);
        }
    }
    let aside = if set_aside_old && destination.is_file() {
        match SetAside::take(destination) {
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

/// After a move's import is committed: the source goes, unless it is the
/// destination itself under another path. A failure leaves a copy behind,
/// which is logged rather than undoing the import.
pub fn remove_moved_source(source: &Path, destination: &Path, mode: Mode) {
    if mode != Mode::Move || source == destination {
        return;
    }
    let removed = crate::dry_run::writes_allowed().and_then(|()| {
        if same_entry(source, destination)? {
            return Ok(());
        }
        fs::remove_file(source)
    });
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
    /// What the file is a reflink of, when it is one (D216): recorded
    /// with the import.
    reflink_of: Option<CloneSource>,
    /// The folders from the root down to the destination's that placing
    /// the file made; they get the permissions after (D93).
    pub made_folders: Vec<PathBuf>,
}

impl Staged {
    /// [`place_with`] on the blocking pool, the folders it makes under
    /// `root` counted first; `reflinks` is Use Reflinks (D216).
    ///
    /// # Errors
    /// [`place`]'s, or the blocking task's.
    pub(crate) async fn stage(
        root: &Path,
        source: &Path,
        destination: &Path,
        mode: Mode,
        reflinks: bool,
    ) -> io::Result<Self> {
        let (root, source, destination) = (
            root.to_path_buf(),
            source.to_path_buf(),
            destination.to_path_buf(),
        );
        tokio::task::spawn_blocking(move || {
            let made_folders = crate::import::file_attributes::missing_folders(&root, &destination);
            place_with(&source, &destination, mode, reflinks).map(|placed| Self {
                temporary: placed.temporary,
                destination,
                reflink_of: placed.reflink_of,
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
    /// caller's to recycle. In the same transaction the destination is
    /// recorded as a reflink of its source when it is one, and anything
    /// recorded for it before is forgotten when it isn't (D216).
    ///
    /// # Errors
    /// Recording the reflink failed (the placed file is abandoned), or the
    /// commit's, logged with `not_recorded` after the set-aside file is
    /// put back.
    pub(crate) async fn name_and_commit(
        &self,
        set_aside_old: bool,
        mut transaction: sqlx::Transaction<'static, sqlx::Postgres>,
        not_recorded: &'static str,
    ) -> Result<io::Result<Option<SetAside>>, sqlx::Error> {
        let noted = match self.reflink_of {
            Some(source) => {
                let row = source.recorded_at(&self.destination);
                denkeeper_db::downloads::record_reflinked_source(&mut *transaction, &row).await
            }
            None => {
                let path = self.destination.to_string_lossy().into_owned();
                denkeeper_db::downloads::forget_reflinked_sources(&mut *transaction, &[path])
                    .await
                    .map(|_forgotten| ())
            }
        };
        if let Err(error) = noted {
            abandon(&self.temporary);
            return Err(error);
        }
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
                crate::blocking::run("restore file set aside", move || aside.restore()).await;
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

    /// Use Reflinks on (D216) where no reflink can be made: each mode goes
    /// on as it would without it.
    #[test]
    fn without_reflinks_each_mode_takes_its_next_way() {
        let root = tempfile::tempdir().expect("folder");
        let source = root.path().join("dl/Show.S01E01.mkv");
        fs::create_dir_all(source.parent().expect("parent")).expect("folder");
        fs::write(&source, b"video").expect("file");
        let ino = fs::metadata(&source).expect("source").ino();
        let failing: Option<reflink::Cloner> = Some(reflink::tests::no_reflinks);
        let placed = |name: &str, mode: Mode| {
            let placed = place_by(&source, &root.path().join(name), mode, failing).expect("placed");
            assert_eq!(placed.reflink_of, None, "{name}: no reflink");
            let temporary = placed.temporary;
            let metadata = fs::metadata(&temporary).expect("placed");
            assert_eq!(fs::read(&temporary).expect("read"), b"video", "{name}");
            metadata.ino() == ino
        };
        assert!(placed("tv/a.mkv", Mode::HardlinkOrCopy), "hardlinked");
        assert!(
            placed("tv/b.mkv", Mode::Hardlink),
            "Hardlinks Only: hardlinked"
        );
        assert!(!placed("tv/c.mkv", Mode::Copy), "copied");
        assert!(placed("tv/d.mkv", Mode::Move), "a move links first");
        assert_eq!(
            fs::metadata(&source).expect("source").nlink(),
            4,
            "three hardlinks and the move's link"
        );
    }

    /// Use Reflinks on, wherever the test runs: a filesystem that makes
    /// reflinks gives a hardlink-or-copy and a copy a file of its own,
    /// which can be written without touching the source; one that makes
    /// none hardlinks and copies as before (D216).
    #[test]
    fn with_reflinks_the_clone_comes_first_where_it_can() {
        let root = tempfile::tempdir().expect("folder");
        let supported = reflink::tests::reflinks_in(root.path());
        let source = root.path().join("dl/Show.S01E01.mkv");
        fs::create_dir_all(source.parent().expect("parent")).expect("folder");
        fs::write(&source, b"video").expect("file");
        let ino = fs::metadata(&source).expect("source").ino();
        for (name, mode) in [("tv/a.mkv", Mode::HardlinkOrCopy), ("tv/b.mkv", Mode::Copy)] {
            let destination = root.path().join(name);
            let made = place_with(&source, &destination, mode, true).expect("placed");
            finish(&made.temporary, &destination, &source, mode).expect("named");
            let placed = fs::metadata(&destination).expect("placed");
            assert_eq!(fs::read(&destination).expect("read"), b"video", "{name}");
            // Only a reflink is reported, with the source's identity.
            let source_now = fs::metadata(&source).expect("source");
            let expected = supported.then(|| CloneSource::from_metadata(&source_now));
            assert_eq!(made.reflink_of, expected, "{name}: supported {supported}");
            let linked = mode == Mode::HardlinkOrCopy && !supported;
            assert_eq!(placed.ino() == ino, linked, "{name}: supported {supported}");
            if !linked {
                assert_eq!(placed.nlink(), 1, "{name}: a file of its own");
                fs::write(&destination, b"retagged").expect("written");
                assert_eq!(fs::read(&source).expect("read"), b"video", "{name}");
            }
        }
    }

    #[test]
    fn hardlinks_then_names_the_file() {
        let root = tempfile::tempdir().expect("folder");
        let source = root.path().join("download/Show.S01E01.mkv");
        fs::create_dir_all(source.parent().expect("parent")).expect("folder");
        fs::write(&source, b"video").expect("file");
        let destination = root.path().join("tv/Show/Season 1/Show.S01E01.mkv");
        let temporary = place(&source, &destination, Mode::HardlinkOrCopy).expect("placed");
        assert!(
            temporary.ends_with("Show.S01E01.mkv.partial~"),
            "the file is placed under a temporary name first: {temporary:?}"
        );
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
        assert!(!source.exists(), "a move removes the source");
        assert!(
            destination.exists(),
            "a move leaves the file at its destination"
        );
        let again = root.path().join("Show.S01E03.mkv");
        fs::write(&again, b"video").expect("file");
        let temporary =
            place(&again, &root.path().join("tv/Show.S01E03.mkv"), Mode::Move).expect("placed");
        abandon(&temporary);
        assert!(
            !temporary.exists(),
            "abandoning a placement removes its temporary file"
        );
        assert!(again.exists(), "the source stays");
    }

    #[test]
    fn a_destination_that_is_the_source_keeps_its_file() {
        let root = tempfile::tempdir().expect("folder");
        let real = root.path().join("real");
        fs::create_dir_all(&real).expect("folder");
        let destination = real.join("Show.S01E01.mkv");
        fs::write(&destination, b"video").expect("file");
        let alias = root.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).expect("linked");
        let source = alias.join("Show.S01E01.mkv");
        for mode in [Mode::Move, Mode::HardlinkOrCopy, Mode::Copy] {
            let temporary = place(&source, &destination, mode).expect("placed");
            finish(&temporary, &destination, &source, mode).expect("named");
            assert_eq!(
                fs::read(&destination).expect("kept"),
                b"video",
                "{mode:?} keeps the file"
            );
            assert!(!temporary.exists(), "{mode:?} leaves no temporary name");
        }

        // An import's steps: not set aside, not removed as its own source.
        let temporary = place(&source, &destination, Mode::Move).expect("placed");
        let aside = take_name(&temporary, &destination, true).expect("named");
        assert!(aside.is_none(), "not set aside: {aside:?}");
        assert!(!temporary.exists(), "no temporary name left");
        remove_moved_source(&source, &destination, Mode::Move);
        assert_eq!(
            fs::read(&destination).expect("kept"),
            b"video",
            "the source was the destination"
        );

        // Another hard link at the destination is another name: a move
        // removes it, the file stays.
        let download = root.path().join("Show.S01E01.mkv");
        fs::hard_link(&destination, &download).expect("linked");
        let temporary = place(&download, &destination, Mode::Move).expect("placed");
        finish(&temporary, &destination, &download, Mode::Move).expect("named");
        assert!(!download.exists(), "the moved link goes");
        assert!(!temporary.exists(), "no temporary name left");
        assert_eq!(
            fs::read(&destination).expect("kept"),
            b"video",
            "the file stays"
        );
    }

    /// Use Reflinks on (D216), a destination that is the source under
    /// another path: a hardlink-or-copy and Hardlinks Only link it as
    /// before, so the file keeps its inode and nothing is recorded; no
    /// clone takes its place.
    #[test]
    fn a_destination_that_is_the_source_is_not_cloned() {
        let root = tempfile::tempdir().expect("folder");
        let real = root.path().join("real");
        fs::create_dir_all(&real).expect("folder");
        let destination = real.join("Show.S01E01.mkv");
        fs::write(&destination, b"video").expect("file");
        let alias = root.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).expect("linked");
        let source = alias.join("Show.S01E01.mkv");
        let ino = fs::metadata(&destination).expect("file").ino();
        let cloner: Option<reflink::Cloner> = Some(reflink::tests::copying);
        for mode in [Mode::HardlinkOrCopy, Mode::Hardlink] {
            let placed = place_by(&source, &destination, mode, cloner).expect("placed");
            assert_eq!(placed.reflink_of, None, "{mode:?}: no reflink");
            let aside = take_name(&placed.temporary, &destination, true).expect("named");
            assert!(aside.is_none(), "{mode:?}: not set aside: {aside:?}");
            assert!(!placed.temporary.exists(), "{mode:?}: no temporary name");
            let kept = fs::metadata(&destination).expect("kept");
            assert_eq!(kept.ino(), ino, "{mode:?}: the same file");
            assert_eq!(kept.nlink(), 1, "{mode:?}: no link left");
        }
        // Another file is still cloned.
        let other = root.path().join("dl/Show.S01E02.mkv");
        fs::create_dir_all(other.parent().expect("parent")).expect("folder");
        fs::write(&other, b"video").expect("file");
        let placed = place_by(
            &other,
            &real.join("Show.S01E02.mkv"),
            Mode::HardlinkOrCopy,
            cloner,
        )
        .expect("placed");
        assert!(placed.reflink_of.is_some(), "cloned: {placed:?}");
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
        assert!(
            !source.exists(),
            "a move's source goes once the import is committed"
        );
    }

    #[test]
    fn a_file_set_aside_is_never_overwritten() {
        let root = tempfile::tempdir().expect("folder");
        let bin = root.path().join("bin");
        let destination = root.path().join("tv/Show/Show.S01E01.mkv");
        let hidden = root.path().join("tv/Show").join(SET_ASIDE_FOLDER);
        fs::create_dir_all(&hidden).expect("folder");
        // Left by an earlier replace whose recycle failed.
        let left = hidden.join("Show.S01E01.mkv");
        fs::write(&left, b"left").expect("left file");
        fs::write(&destination, b"first").expect("old file");
        let replace = |content: &[u8]| {
            let source = root.path().join("new.mkv");
            fs::write(&source, content).expect("file");
            let temporary = place(&source, &destination, Mode::Copy).expect("placed");
            take_name(&temporary, &destination, true)
                .expect("named")
                .expect("set aside")
        };
        // Two replaces of the same name before either is recycled.
        let first = replace(b"second");
        let second = replace(b"third");
        assert_eq!(fs::read(&destination).expect("read"), b"third");
        let bin_name = bin.to_str().expect("utf-8");
        first.recycle(bin_name, "first");
        second.recycle(bin_name, "second");
        assert_eq!(
            fs::read(bin.join("first/Show.S01E01.mkv")).expect("bin"),
            b"first",
            "the first replace's file is recycled, not overwritten by the second's"
        );
        assert_eq!(
            fs::read(bin.join("second/Show.S01E01.mkv")).expect("bin"),
            b"second"
        );
        assert_eq!(
            fs::read(&left).expect("still there"),
            b"left",
            "a file left set aside before stays"
        );
        assert_eq!(
            fs::read_dir(&hidden).expect("listed").count(),
            1,
            "only the file left before is in the hidden folder"
        );
    }

    #[test]
    fn a_rename_never_replaces_another_file() {
        let root = tempfile::tempdir().expect("folder");
        let from = root.path().join("Old.en.srt");
        fs::write(&from, b"tracked").expect("file");
        let taken = root.path().join("New.en.srt");
        fs::write(&taken, b"untracked").expect("file");
        let error = rename_unless_taken(&from, &taken).expect_err("taken");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(fs::read(&taken).expect("kept"), b"untracked");
        assert_eq!(fs::read(&from).expect("stays"), b"tracked");

        // A broken link at the name counts as a file there.
        let link = root.path().join("Linked.en.srt");
        std::os::unix::fs::symlink(root.path().join("gone"), &link).expect("linked");
        rename_unless_taken(&from, &link).expect_err("a link is there");
        assert!(
            fs::symlink_metadata(&link).expect("link").is_symlink(),
            "the link stays"
        );

        let free = root.path().join("Free.en.srt");
        rename_unless_taken(&from, &free).expect("renamed");
        assert_eq!(fs::read(&free).expect("moved"), b"tracked");
        assert!(!from.exists(), "the old name goes");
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
        assert!(source.exists(), "a failed copy leaves its source");

        // Named, but the record didn't commit.
        let temporary = place(&source, &destination, Mode::Copy).expect("placed");
        let aside = take_name(&temporary, &destination, true)
            .expect("named")
            .expect("set aside");
        aside.restore();
        assert_eq!(fs::read(&destination).expect("read"), b"old", "put back");
    }
}

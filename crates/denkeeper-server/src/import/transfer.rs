//! Putting a file in the library (upstream's `EpisodeFileMovingService` and
//! `DiskTransferService`; D28): placed under a temporary name first, given
//! its name once the database has recorded it. Blocking functions.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// How the file reaches the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Torrents keep seeding: a hardlink, else a copy.
    HardlinkOrCopy,
    /// Usenet: the source goes once the import is recorded.
    Move,
    /// Torrents with hardlinks turned off (D54): always a copy.
    Copy,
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

/// A file already at the destination, recycled before the new one takes
/// its name: the recycle bin and the folder in it.
#[derive(Debug, Clone, Copy)]
pub struct RecycleFirst<'a> {
    pub bin: &'a str,
    pub subfolder: &'a str,
}

/// While the import's record is still uncommitted: the placed file takes
/// its name. A file of that name already there goes to the recycle bin
/// first when one is set (upstream recycles every replaced file before
/// moving the new one in), and comes back if the rename fails; without a
/// bin the rename replaces it. On failure the temporary file is removed
/// too, so the caller rolls back and nothing of the import is left.
///
/// # Errors
/// Recycling the old file or the rename failed: the new file isn't in
/// place.
pub fn take_name(
    temporary: &Path,
    destination: &Path,
    recycle_first: Option<RecycleFirst<'_>>,
) -> io::Result<()> {
    let recycled = match recycle_first {
        Some(first) if !first.bin.trim().is_empty() && destination.is_file() => {
            match crate::import::recycle_bin::recycle_file_to(
                first.bin,
                destination,
                first.subfolder,
            ) {
                Ok(recycled) => recycled,
                Err(error) => {
                    abandon(temporary);
                    return Err(error);
                }
            }
        }
        _ => None,
    };
    let named = crate::dry_run::writes_allowed().and_then(|()| fs::rename(temporary, destination));
    let Err(error) = named else {
        return Ok(());
    };
    abandon(temporary);
    if let Some(recycled) = recycled {
        let restored = place(&recycled, destination, Mode::Move)
            .and_then(|back| finish(&back, destination, &recycled, Mode::Move));
        if let Err(restore_error) = restored {
            tracing::error!(
                from = %recycled.display(),
                to = %destination.display(),
                error = %restore_error,
                "recycled file not put back"
            );
        }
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
    fn taking_the_name_recycles_the_old_file_first() {
        let root = tempfile::tempdir().expect("folder");
        let bin = root.path().join("bin");
        let source = root.path().join("Show.S01E01.mkv");
        fs::write(&source, b"new").expect("file");
        let destination = root.path().join("tv/Show/Show.S01E01.mkv");
        fs::create_dir_all(destination.parent().expect("parent")).expect("folder");
        fs::write(&destination, b"old").expect("old file");
        let temporary = place(&source, &destination, Mode::Move).expect("placed");
        let first = RecycleFirst {
            bin: bin.to_str().expect("utf-8"),
            subfolder: "Show",
        };
        take_name(&temporary, &destination, Some(first)).expect("named");
        assert_eq!(fs::read(&destination).expect("read"), b"new");
        assert_eq!(
            fs::read(bin.join("Show/Show.S01E01.mkv")).expect("bin"),
            b"old"
        );
        assert!(source.exists(), "the source goes only after the commit");
        remove_moved_source(&source, &destination, Mode::Move);
        assert!(!source.exists());
    }

    #[test]
    fn a_failed_rename_puts_the_old_file_back() {
        let root = tempfile::tempdir().expect("folder");
        let bin = root.path().join("bin");
        let source = root.path().join("Show.S01E01.mkv");
        fs::write(&source, b"new").expect("file");
        let destination = root.path().join("tv/Show.S01E01.mkv");
        fs::create_dir_all(destination.parent().expect("parent")).expect("folder");
        fs::write(&destination, b"old").expect("old file");
        let temporary = place(&source, &destination, Mode::Copy).expect("placed");
        // The temporary file gone makes the rename fail.
        fs::remove_file(&temporary).expect("removed");
        let first = RecycleFirst {
            bin: bin.to_str().expect("utf-8"),
            subfolder: "Show",
        };
        take_name(&temporary, &destination, Some(first)).expect_err("rename fails");
        assert_eq!(fs::read(&destination).expect("read"), b"old", "put back");
        assert!(!bin.join("Show/Show.S01E01.mkv").exists());
        assert!(source.exists());
    }
}

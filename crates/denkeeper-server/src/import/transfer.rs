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
        fs::copy(source, &temporary)?;
    }
    Ok(temporary)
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

/// Undoes [`place`] when the import couldn't be recorded.
pub fn abandon(temporary: &Path) {
    if let Err(error) = fs::remove_file(temporary) {
        tracing::warn!(path = %temporary.display(), %error, "temporary import file not removed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}

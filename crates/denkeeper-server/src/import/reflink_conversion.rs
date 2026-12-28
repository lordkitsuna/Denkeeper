//! `ConvertHardlinksToReflinks` (D216), Denkeeper's own command: each
//! recorded library file with another hard link (a download still
//! seeding it) is replaced by a reflink of itself, so the library's copy
//! and the download's are files of their own sharing their blocks. The
//! other link keeps its inode and is never touched. A disk command, so
//! it runs under `DISK_ACCESS`; the file work runs on the blocking pool.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use denkeeper_db::commands::{CommandError, HandlerResult};
use denkeeper_db::sqlx::{self, PgPool};

use crate::dry_run::{self, Planned, PlannedKind};
use crate::import::reflink::{self, CloneSource, Cloner};
use crate::import::transfer;

/// What a conversion did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Conversion {
    pub converted: usize,
    /// Hardlinked files left as they were: their filesystem makes no
    /// reflinks.
    pub skipped: usize,
    /// The filesystems (by device) found to make no reflinks; each is
    /// tried once, its other files skipped.
    pub filesystems_without: usize,
    pub failed: usize,
    /// In dry run mode, the files that would have been converted.
    pub planned: Vec<PathBuf>,
    /// Each converted file and its original as it was before the clone:
    /// the download's file, which keeps that inode. Recorded after the
    /// conversion for Activity > Cleanup (D216).
    pub reflinked: Vec<(PathBuf, CloneSource)>,
}

impl Conversion {
    /// The command's message.
    #[must_use]
    pub fn message(&self) -> String {
        format!(
            "{} files converted to reflinks, {} skipped ({} filesystems without reflinks), {} failed",
            self.converted, self.skipped, self.filesystems_without, self.failed
        )
    }
}

/// The command: every recorded episode, movie and track file, extra
/// versions' files included ([`convert_files`]). Nothing is done while
/// Use Reflinks is off; in dry run mode each conversion is planned.
///
/// # Errors
/// The database's, or the blocking task's.
pub async fn convert_hardlinks_to_reflinks(pool: &PgPool) -> HandlerResult {
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    if !crate::media_settings::use_reflinks(pool)
        .await
        .map_err(database)?
    {
        return Ok(Some("Use Reflinks is off: nothing converted".to_owned()));
    }
    let paths = denkeeper_db::downloads::library_file_paths(pool)
        .await
        .map_err(database)?;
    let planning = dry_run::active();
    let done =
        tokio::task::spawn_blocking(move || convert_files(&paths, planning, reflink::ficlone))
            .await
            .map_err(|error| CommandError::new(format!("The conversion stopped: {error}")))?;
    if planning {
        for path in &done.planned {
            let path = path.to_string_lossy();
            let planned = Planned {
                library: None,
                kind: PlannedKind::ReflinkFile,
                subject: "Hardlinked library file",
                source: &path,
                target: "",
            };
            dry_run::plan(pool, &planned).await;
        }
        return Ok(Some(format!(
            "{} hardlinked files to convert to reflinks. {}",
            done.planned.len(),
            dry_run::NOT_DONE
        )));
    }
    reflink::record_made(pool, &done.reflinked).await;
    tracing::info!(
        converted = done.converted,
        skipped = done.skipped,
        filesystems_without = done.filesystems_without,
        failed = done.failed,
        "hardlinked library files converted to reflinks"
    );
    Ok(Some(done.message()))
}

/// Converts each of `paths` that is a regular file with more than one
/// link, by `clone`; with `planning`, lists them instead and changes
/// nothing. A file that fails is logged and counted, and left as it was.
/// Blocking.
#[must_use]
pub(crate) fn convert_files(paths: &[String], planning: bool, clone: Cloner) -> Conversion {
    let mut done = Conversion::default();
    let mut without: HashSet<u64> = HashSet::new();
    for path in paths.iter().map(Path::new) {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "library file not converted to a reflink");
                done.failed += 1;
                continue;
            }
        };
        // A link in the library is left as it is: replacing it would
        // turn it into a file.
        if !metadata.is_file() || metadata.nlink() < 2 {
            continue;
        }
        if without.contains(&metadata.dev()) {
            done.skipped += 1;
            continue;
        }
        if planning {
            done.planned.push(path.to_path_buf());
            continue;
        }
        match convert(path, &metadata, clone) {
            Ok(()) => {
                done.converted += 1;
                done.reflinked.push((
                    path.to_path_buf(),
                    CloneSource::from_metadata(&metadata).made_as(path),
                ));
            }
            Err(error) if reflink::unsupported(&error) => {
                tracing::info!(
                    path = %path.display(),
                    %error,
                    "this filesystem makes no reflinks: its other files are skipped"
                );
                without.insert(metadata.dev());
                done.skipped += 1;
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "library file not converted to a reflink");
                done.failed += 1;
            }
        }
    }
    done.filesystems_without = without.len();
    done
}

/// One file: cloned beside itself under the temporary name an import
/// uses (the disk scan skips it), its owner and group kept where the
/// server may set them, then renamed over the original. On failure the
/// clone is removed and the original stays.
fn convert(path: &Path, original: &fs::Metadata, clone: Cloner) -> io::Result<()> {
    let temporary = transfer::temporary_path(path);
    if fs::symlink_metadata(&temporary).is_ok() {
        fs::remove_file(&temporary)?;
    }
    reflink::clone_file_with(path, &temporary, clone)?;
    keep_owner(&temporary, original);
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// The original's owner and group on the clone, or its group alone when
/// the server may not give a file away; logged when neither can be kept.
fn keep_owner(clone: &Path, original: &fs::Metadata) {
    use std::os::unix::fs::chown;
    let Ok(made) = fs::metadata(clone) else {
        return;
    };
    if made.uid() == original.uid() && made.gid() == original.gid() {
        return;
    }
    let kept = chown(clone, Some(original.uid()), Some(original.gid()))
        .or_else(|_| chown(clone, None, Some(original.gid())));
    if let Err(error) = kept {
        tracing::warn!(
            path = %clone.display(),
            %error,
            "the reflink keeps the server's owner and group, not the file's"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::reflink::tests::{no_reflinks, reflinks_in};

    /// A library file hardlinked to a download's in `root`: the library's
    /// path and the download's.
    fn linked(root: &Path, name: &str) -> (PathBuf, PathBuf) {
        let library = root.join("tv").join(name);
        let download = root.join("downloads").join(name);
        fs::create_dir_all(root.join("tv")).expect("library folder");
        fs::create_dir_all(root.join("downloads")).expect("download folder");
        fs::write(&download, b"video").expect("download");
        fs::hard_link(&download, &library).expect("linked");
        (library, download)
    }

    fn paths<P: AsRef<Path>>(files: &[P]) -> Vec<String> {
        files
            .iter()
            .map(|path| path.as_ref().to_string_lossy().into_owned())
            .collect()
    }

    fn ino(path: &Path) -> u64 {
        fs::metadata(path).expect("read").ino()
    }

    #[test]
    fn a_filesystem_without_reflinks_is_tried_once_and_nothing_changes() {
        let root = tempfile::tempdir().expect("folder");
        let (first, first_download) = linked(root.path(), "a.mkv");
        let (second, _) = linked(root.path(), "b.mkv");
        let single = root.path().join("tv/c.mkv");
        fs::write(&single, b"video").expect("single");
        let missing = root.path().join("tv/gone.mkv");
        let done = convert_files(
            &paths(&[&first, &second, &single, &missing]),
            false,
            no_reflinks,
        );
        assert_eq!(
            done.message(),
            "0 files converted to reflinks, 2 skipped (1 filesystems without reflinks), 0 failed",
            "{done:?}"
        );
        assert_eq!(ino(&first), ino(&first_download), "still one file");
        assert!(
            !transfer::temporary_path(&first).exists(),
            "no clone left behind"
        );
    }

    #[test]
    fn a_failed_conversion_leaves_the_original_and_goes_on() {
        fn full(_: &fs::File, _: &fs::File) -> io::Result<()> {
            Err(rustix::io::Errno::NOSPC.into())
        }
        let root = tempfile::tempdir().expect("folder");
        let (first, download) = linked(root.path(), "a.mkv");
        let (second, _) = linked(root.path(), "b.mkv");
        let done = convert_files(&paths(&[&first, &second]), false, full);
        assert_eq!(done.failed, 2, "each file tried: {done:?}");
        assert_eq!(
            done.filesystems_without, 0,
            "the disk's error, not the filesystem's"
        );
        assert_eq!(ino(&first), ino(&download), "the original stays");
        assert_eq!(fs::read(&first).expect("read"), b"video", "intact");
        assert!(
            !transfer::temporary_path(&first).exists(),
            "no clone left behind"
        );
    }

    #[test]
    fn planning_lists_the_hardlinked_files_and_changes_nothing() {
        let root = tempfile::tempdir().expect("folder");
        let (first, download) = linked(root.path(), "a.mkv");
        let single = root.path().join("tv/c.mkv");
        fs::write(&single, b"video").expect("single");
        let done = convert_files(&paths(&[&first, &single]), true, reflink::ficlone);
        assert_eq!(
            done.planned,
            std::slice::from_ref(&first),
            "only the hardlinked one"
        );
        assert_eq!(done.converted, 0, "nothing done");
        assert_eq!(ino(&first), ino(&download), "unchanged");
    }

    /// Wherever the test runs: with reflinks the library's path becomes a
    /// file of its own and the download's keeps its inode; without, both
    /// stay one file.
    #[test]
    fn a_hardlinked_file_becomes_a_reflink_where_the_filesystem_makes_them() {
        let root = tempfile::tempdir().expect("folder");
        let supported = reflinks_in(root.path());
        let (library, download) = linked(root.path(), "a.mkv");
        let before = ino(&download);
        let done = convert_files(&paths(&[&library]), false, reflink::ficlone);
        assert_eq!(done.converted, usize::from(supported), "{done:?}");
        assert_eq!(done.skipped, usize::from(!supported), "{done:?}");
        assert_eq!(ino(&download), before, "the download's file is untouched");
        // The conversion reports the original's identity, the download's,
        // for the record Activity > Cleanup reads (D216).
        let expected = if supported {
            let download = CloneSource::from_metadata(&fs::metadata(&download).expect("read"));
            vec![(library.clone(), download)]
        } else {
            Vec::new()
        };
        assert_eq!(done.reflinked, expected, "supported {supported}");
        assert_eq!(fs::read(&library).expect("read"), b"video", "same bytes");
        let links = fs::metadata(&library).expect("read").nlink();
        assert_eq!(
            links,
            if supported { 1 } else { 2 },
            "supported {supported}"
        );
    }
}

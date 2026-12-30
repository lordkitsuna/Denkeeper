//! `ConvertHardlinksToReflinks` (D216), Denkeeper's own command: each
//! recorded library file with another hard link (a download still
//! seeding it) is replaced by a reflink of itself, so the library's copy
//! and the download's are files of their own sharing their blocks. The
//! other link keeps its inode and is never touched. A disk command, so
//! it runs under `DISK_ACCESS`; the file work runs on the blocking pool a
//! few files at a time, each batch's reflinks recorded before the next is
//! converted.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::future::Future;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use denkeeper_db::commands::{CommandError, HandlerResult};
use denkeeper_db::sqlx::{self, PgPool};

use crate::dry_run::{self, Planned, PlannedKind};
use crate::import::reflink::{self, CloneSource, Cloner};
use crate::import::transfer;

/// The most files one batch tries to convert: a run stopped (a restart,
/// an abort, a lost lease) leaves at most these converted and not yet
/// recorded.
const BATCH_CONVERSIONS: usize = 4;

/// The most library paths one batch reads, so a batch of files that need
/// no conversion still hands back to the async side now and then.
const BATCH_PATHS: usize = 512;

/// `EINVAL`s in a row on a filesystem where nothing was cloned yet in this
/// run, after which it counts as one without reflinks: btrfs answers one
/// for a single file ([`reflink::invalid`]).
const INVALID_IN_A_ROW: usize = 3;

/// The extended attribute that holds a file's POSIX access ACL.
const ACL_ACCESS: &[u8] = b"system.posix_acl_access";

/// What a conversion did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Conversion {
    pub converted: usize,
    /// Hardlinked files left as they were: their filesystem makes no
    /// reflinks.
    pub skipped: usize,
    /// The filesystems (by device) found to make no reflinks; each is
    /// tried once (a few times when it answers `EINVAL`), its other files
    /// skipped.
    pub filesystems_without: usize,
    pub failed: usize,
    /// In dry run mode, the files that would have been converted.
    pub planned: Vec<PathBuf>,
    /// Each converted file and its original as it was before the clone:
    /// the download's file, which keeps that inode. Recorded batch by
    /// batch for Activity > Cleanup (D216).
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
/// versions' files included ([`convert_in_batches`]). Nothing is done
/// while Use Reflinks is off; in dry run mode each conversion is planned.
///
/// # Errors
/// The database's, or a blocking task's.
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
    let done = convert_in_batches(
        paths,
        planning,
        reflink::ficlone,
        move |made: Vec<(PathBuf, CloneSource)>| async move {
            reflink::record_made(pool, &made).await;
        },
    )
    .await?;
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
///
/// The files go a batch at a time ([`BATCH_CONVERSIONS`]), each batch on
/// the blocking pool, and each batch's reflinks are handed to `record`
/// before the next batch starts. So a run stopped (the future dropped by
/// an abort, a lost lease or a shutdown) leaves at most one batch's
/// conversions unrecorded, and its blocking work ends with the batch in
/// hand: none goes on beside a retry.
///
/// # Errors
/// A batch's blocking task failed; the batches before it are recorded.
pub(crate) async fn convert_in_batches<F, Fut>(
    paths: Vec<String>,
    planning: bool,
    clone: Cloner,
    mut record: F,
) -> Result<Conversion, CommandError>
where
    F: FnMut(Vec<(PathBuf, CloneSource)>) -> Fut,
    Fut: Future<Output = ()>,
{
    let paths: Arc<[String]> = paths.into();
    let mut run = Run::default();
    let mut next = 0;
    while next < paths.len() {
        let batch = Arc::clone(&paths);
        let recorded = run.done.reflinked.len();
        let mut state = std::mem::take(&mut run);
        let (state, read) = tokio::task::spawn_blocking(move || {
            let read = state.convert_some(&batch[next..], planning, clone);
            (state, read)
        })
        .await
        .map_err(|error| CommandError::new(format!("The conversion stopped: {error}")))?;
        run = state;
        next += read;
        let made = run.done.reflinked[recorded..].to_vec();
        if !made.is_empty() {
            record(made).await;
        }
    }
    Ok(run.finish())
}

/// A conversion under way: what it did so far, and what it found of each
/// filesystem, by device.
#[derive(Debug, Default)]
struct Run {
    done: Conversion,
    /// The filesystems found to make no reflinks: their other files are
    /// skipped.
    without: HashSet<u64>,
    /// The filesystems where a file was cloned: an `EINVAL` there is the
    /// file's.
    cloned: HashSet<u64>,
    /// `EINVAL`s in a row on a filesystem where nothing was cloned yet.
    invalid_in_a_row: HashMap<u64, usize>,
}

impl Run {
    /// Goes through `paths` from the start until [`BATCH_CONVERSIONS`]
    /// files were tried or [`BATCH_PATHS`] paths read. Returns how many
    /// paths it read: at least one when there is one. Blocking.
    fn convert_some(&mut self, paths: &[String], planning: bool, clone: Cloner) -> usize {
        let mut tried = 0;
        for (read, path) in paths.iter().take(BATCH_PATHS).enumerate() {
            if tried == BATCH_CONVERSIONS {
                return read;
            }
            if self.convert_path(Path::new(path), planning, clone) {
                tried += 1;
            }
        }
        paths.len().min(BATCH_PATHS)
    }

    /// One library path: converted when it is a hardlinked file on a
    /// filesystem not yet found without reflinks, or listed when
    /// `planning`. Whether a conversion was tried.
    fn convert_path(&mut self, path: &Path, planning: bool, clone: Cloner) -> bool {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "library file not converted to a reflink");
                self.done.failed += 1;
                return false;
            }
        };
        // A link in the library is left as it is: replacing it would
        // turn it into a file.
        if !metadata.is_file() || metadata.nlink() < 2 {
            return false;
        }
        let dev = metadata.dev();
        if self.without.contains(&dev) {
            self.done.skipped += 1;
            return false;
        }
        if planning {
            self.done.planned.push(path.to_path_buf());
            return false;
        }
        match convert(path, &metadata, clone) {
            Ok(()) => {
                self.cloned.insert(dev);
                self.invalid_in_a_row.remove(&dev);
                self.done.converted += 1;
                self.done.reflinked.push((
                    path.to_path_buf(),
                    CloneSource::from_metadata(&metadata).made_as(path),
                ));
            }
            Err(error) => self.not_converted(path, dev, &error),
        }
        true
    }

    /// Counts a conversion that failed with `error`: the filesystem's
    /// when it makes no reflinks ([`reflink::unsupported`], or
    /// [`INVALID_IN_A_ROW`] `EINVAL`s with nothing cloned there, the
    /// earlier ones then counted skipped too), else the file's.
    fn not_converted(&mut self, path: &Path, dev: u64, error: &io::Error) {
        if reflink::unsupported(error) {
            tracing::info!(
                path = %path.display(),
                %error,
                "this filesystem makes no reflinks: its other files are skipped"
            );
            self.without.insert(dev);
            self.done.skipped += 1;
            return;
        }
        if reflink::invalid(error) && !self.cloned.contains(&dev) {
            let in_a_row = {
                let count = self.invalid_in_a_row.entry(dev).or_default();
                *count += 1;
                *count
            };
            if in_a_row >= INVALID_IN_A_ROW {
                tracing::info!(
                    path = %path.display(),
                    %error,
                    in_a_row,
                    "this filesystem clones none of its files: its other files are skipped"
                );
                // The ones before were the filesystem's too.
                let earlier = in_a_row - 1;
                self.done.failed = self.done.failed.saturating_sub(earlier);
                self.done.skipped += in_a_row;
                self.without.insert(dev);
                self.invalid_in_a_row.remove(&dev);
                return;
            }
        }
        tracing::warn!(path = %path.display(), %error, "library file not converted to a reflink");
        self.done.failed += 1;
    }

    fn finish(mut self) -> Conversion {
        self.done.filesystems_without = self.without.len();
        self.done
    }
}

/// One file: cloned beside itself under the temporary name an import
/// uses (the disk scan skips it), its owner and group kept where the
/// server may set them, its extended attributes and ACLs copied
/// ([`keep_attributes`]), then renamed over the original. On failure the
/// clone is removed and the original stays.
fn convert(path: &Path, original: &fs::Metadata, clone: Cloner) -> io::Result<()> {
    let temporary = transfer::temporary_path(path);
    if fs::symlink_metadata(&temporary).is_ok() {
        fs::remove_file(&temporary)?;
    }
    reflink::clone_file_with(path, &temporary, clone)?;
    keep_owner(&temporary, original);
    let placed = keep_attributes(path, &temporary).and_then(|()| fs::rename(&temporary, path));
    if let Err(error) = placed {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

/// The original's extended attributes on the clone, which a rename onto
/// it would otherwise lose with the original's inode: `user.*` tags, a
/// POSIX ACL (`system.posix_acl_access`), what else the server may read.
/// One that can't be copied is logged and left out, but for the access
/// ACL: without it the file would be open to others than before, so the
/// conversion of that file fails and the original stays. A filesystem
/// without extended attributes has none to keep.
///
/// # Errors
/// The files can't be opened, the original's attributes can't be listed,
/// or its access ACL can't be copied.
fn keep_attributes(original: &Path, clone: &Path) -> io::Result<()> {
    use rustix::io::Errno;
    let from = fs::File::open(original)?;
    let to = fs::File::open(clone)?;
    let names = match attribute_names(&from) {
        Ok(names) => names,
        Err(error) if Errno::from_io_error(&error) == Some(Errno::OPNOTSUPP) => return Ok(()),
        Err(error) => return Err(error),
    };
    for name in names.split(|&byte| byte == 0) {
        if name.is_empty() {
            continue;
        }
        let copied = attribute_value(&from, name).and_then(|value| {
            rustix::fs::fsetxattr(&to, name, &value, rustix::fs::XattrFlags::empty())
                .map_err(io::Error::from)
        });
        match copied {
            Ok(()) => {}
            Err(error) if name == ACL_ACCESS => {
                return Err(io::Error::new(
                    error.kind(),
                    format!("the file's access ACL can't be kept on the reflink: {error}"),
                ));
            }
            Err(error) => tracing::debug!(
                path = %original.display(),
                attribute = %String::from_utf8_lossy(name),
                %error,
                "an extended attribute not kept on the reflink"
            ),
        }
    }
    Ok(())
}

/// The names of `file`'s extended attributes, each ended by a NUL.
fn attribute_names(file: &fs::File) -> io::Result<Vec<u8>> {
    read_sized(
        || rustix::fs::flistxattr_query(file),
        |buffer| rustix::fs::flistxattr(file, buffer),
    )
}

/// The value of `file`'s extended attribute `name`.
fn attribute_value(file: &fs::File, name: &[u8]) -> io::Result<Vec<u8>> {
    read_sized(
        || rustix::fs::fgetxattr_query(file, name),
        |buffer| rustix::fs::fgetxattr(file, name, buffer),
    )
}

/// A list or value read into a buffer of the size `size` answers, asked
/// again when it grew in between (`ERANGE`), up to three times.
fn read_sized(
    size: impl Fn() -> rustix::io::Result<usize>,
    read: impl Fn(&mut [u8]) -> rustix::io::Result<usize>,
) -> io::Result<Vec<u8>> {
    for _ in 0..3 {
        let mut buffer = vec![0_u8; size()?];
        if buffer.is_empty() {
            return Ok(buffer);
        }
        match read(&mut buffer) {
            Ok(length) => {
                buffer.truncate(length);
                return Ok(buffer);
            }
            Err(error) if error == rustix::io::Errno::RANGE => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(io::Error::other(
        "the extended attributes changed while they were read",
    ))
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
    use crate::import::reflink::tests::{copying, no_reflinks, not_these_files, reflinks_in};

    /// The whole run at once on this thread, as the command's batches
    /// would make it, with nothing recorded.
    fn convert_files(paths: &[String], planning: bool, clone: Cloner) -> Conversion {
        let mut run = Run::default();
        let mut next = 0;
        while next < paths.len() {
            next += run.convert_some(&paths[next..], planning, clone);
        }
        run.finish()
    }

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

    /// Each batch's reflinks reach the record before the next batch is
    /// converted; a run stopped while it records converts nothing more.
    #[tokio::test]
    async fn each_batch_is_recorded_before_the_next_and_a_stop_ends_the_work() {
        use std::cell::RefCell;
        let root = tempfile::tempdir().expect("folder");
        let files: Vec<(PathBuf, PathBuf)> = (0..BATCH_CONVERSIONS * 3)
            .map(|number| linked(root.path(), &format!("{number:02}.mkv")))
            .collect();
        let library: Vec<&PathBuf> = files.iter().map(|(library, _)| library).collect();
        let recorded: RefCell<Vec<Vec<PathBuf>>> = RefCell::new(Vec::new());
        let (stopping, stopped) = tokio::sync::oneshot::channel::<()>();
        let stopping = RefCell::new(Some(stopping));
        let conversion = convert_in_batches(
            paths(&library),
            false,
            copying,
            |made: Vec<(PathBuf, CloneSource)>| {
                let batch: Vec<PathBuf> = made.into_iter().map(|(path, _)| path).collect();
                let through = recorded.borrow().iter().map(Vec::len).sum::<usize>() + batch.len();
                for later in &library[through..] {
                    assert_eq!(
                        fs::metadata(later).expect("read").nlink(),
                        2,
                        "{later:?} converted before {batch:?} was recorded"
                    );
                }
                recorded.borrow_mut().push(batch);
                // The second record never returns: the run is dropped
                // there, as an abort or a lost lease drops it.
                let hang = recorded.borrow().len() == 2;
                if hang && let Some(sender) = stopping.borrow_mut().take() {
                    let _ = sender.send(());
                }
                async move {
                    if hang {
                        std::future::pending::<()>().await;
                    }
                }
            },
        );
        tokio::select! {
            _ = conversion => panic!("the second record never returns"),
            _ = stopped => {}
        }
        let recorded = recorded.into_inner();
        let sizes: Vec<usize> = recorded.iter().map(Vec::len).collect();
        assert_eq!(sizes, [BATCH_CONVERSIONS, BATCH_CONVERSIONS], "two batches");
        let converted = BATCH_CONVERSIONS * 2;
        let expected: Vec<PathBuf> = files[..converted]
            .iter()
            .map(|(library, _)| library.clone())
            .collect();
        assert_eq!(recorded.concat(), expected, "recorded in order");
        for (library, download) in &files[..converted] {
            assert_ne!(ino(library), ino(download), "{library:?} converted");
        }
        for (library, download) in &files[converted..] {
            assert_eq!(
                ino(library),
                ino(download),
                "{library:?} not converted after the stop"
            );
        }
    }

    /// `EINVAL` is one file's (btrfs, `chattr +C`) until the filesystem
    /// has answered it [`INVALID_IN_A_ROW`] times with nothing cloned.
    #[test]
    fn einval_marks_a_filesystem_only_when_it_clones_nothing() {
        let root = tempfile::tempdir().expect("folder");
        let files: Vec<PathBuf> = (0..INVALID_IN_A_ROW + 2)
            .map(|number| linked(root.path(), &format!("{number}.mkv")).0)
            .collect();
        let few = convert_files(
            &paths(&files[..INVALID_IN_A_ROW - 1]),
            false,
            not_these_files,
        );
        assert_eq!(
            (few.failed, few.skipped, few.filesystems_without),
            (INVALID_IN_A_ROW - 1, 0, 0),
            "too few to judge the filesystem: {few:?}"
        );
        let all = convert_files(&paths(&files), false, not_these_files);
        assert_eq!(
            all.message(),
            format!(
                "0 files converted to reflinks, {} skipped (1 filesystems without reflinks), 0 failed",
                files.len()
            ),
            "{all:?}"
        );

        // Once a file of the filesystem was cloned, each EINVAL is its
        // file's: the others are still tried.
        fn short_files_only(destination: &fs::File, source: &fs::File) -> io::Result<()> {
            if source.metadata()?.len() <= 5 {
                copying(destination, source)
            } else {
                Err(rustix::io::Errno::INVAL.into())
            }
        }
        let other = tempfile::tempdir().expect("folder");
        let (first, _) = linked(other.path(), "a.mkv");
        let mut tried = vec![first];
        for number in 0..INVALID_IN_A_ROW + 1 {
            let (library, download) = linked(other.path(), &format!("{number}.mkv"));
            fs::write(&download, b"a longer video").expect("rewritten");
            tried.push(library);
        }
        let mixed = convert_files(&paths(&tried), false, short_files_only);
        assert_eq!(
            (mixed.converted, mixed.failed, mixed.filesystems_without),
            (1, INVALID_IN_A_ROW + 1, 0),
            "each tried as a file of its own: {mixed:?}"
        );
    }

    /// The original's extended attributes stay with the library's path,
    /// where the filesystem takes `user.*` ones.
    #[test]
    fn the_extended_attributes_are_kept() {
        let root = tempfile::tempdir().expect("folder");
        let (library, download) = linked(root.path(), "a.mkv");
        let flags = rustix::fs::XattrFlags::empty();
        if rustix::fs::setxattr(&download, "user.denkeeper", b"tagged", flags).is_err() {
            // No user attributes on this filesystem: nothing to keep.
            return;
        }
        let done = convert_files(&paths(&[&library]), false, copying);
        assert_eq!(done.converted, 1, "{done:?}");
        assert_ne!(ino(&library), ino(&download), "a file of its own");
        let mut value = [0_u8; 16];
        let length =
            rustix::fs::getxattr(&library, "user.denkeeper", &mut value).expect("attribute kept");
        assert_eq!(&value[..length], b"tagged", "its value too");
    }
}

//! The recycle bin (upstream's `RecycleBinProvider`; D54): deleted series
//! folders and episode files go there when the media management settings
//! name one, else they are deleted permanently. `CleanUpRecycleBin` empties
//! it of what has been there longer than the cleanup days.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use denkeeper_db::commands::{CommandError, HandlerResult};
use denkeeper_db::sqlx::PgPool;

use crate::import::series_folder::move_folder_into_bin;
use crate::media_settings;

/// Marks a file as recycled now: the cleanup counts from this time. Only
/// a file's owner may set its time, and a library file is often the
/// download client's, so failing is logged, not an error: the file is in
/// the bin already, and the cleanup also reads its change time, which the
/// move set.
fn touch(path: &Path) {
    let touched = fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(SystemTime::now()));
    if let Err(error) = touched {
        tracing::debug!(path = %path.display(), %error, "recycled file's time not set");
    }
}

/// When a file under the bin was recycled, at the latest: its own
/// modification and change times, and the change times of the folders
/// between it and the bin (`folders`), since a folder recycled whole is
/// renamed into the bin without changing the files in it.
fn recycled_at(file: &Path, folders: SystemTime) -> io::Result<SystemTime> {
    let meta = fs::metadata(file)?;
    Ok(meta.modified()?.max(changed_at(&meta)).max(folders))
}

/// A file's or folder's change time (ctime): set by a rename or link too.
fn changed_at(meta: &fs::Metadata) -> SystemTime {
    use std::os::unix::fs::MetadataExt;
    let seconds = u64::try_from(meta.ctime()).unwrap_or(0);
    let nanos = u32::try_from(meta.ctime_nsec()).unwrap_or(0);
    SystemTime::UNIX_EPOCH + Duration::new(seconds, nanos)
}

/// The files below `folder` with the latest change time of the folders
/// they are in, from `folder` down.
fn files_with_folder_times(
    folder: &Path,
    above: SystemTime,
    found: &mut Vec<(PathBuf, SystemTime)>,
) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            let here =
                fs::metadata(entry.path()).map_or(above, |meta| changed_at(&meta).max(above));
            files_with_folder_times(&entry.path(), here, found)?;
        } else if kind.is_file() {
            found.push((entry.path(), above));
        }
    }
    Ok(())
}

fn files_under(folder: &Path, found: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            files_under(&entry.path(), found)?;
        } else if kind.is_file() {
            found.push(entry.path());
        }
    }
    Ok(())
}

/// Refuses a `bin` that stands for media management settings that can't
/// be read ([`media_settings::UNREADABLE_BIN`]): which bin was meant is
/// unknown, and deleting without one would be permanent.
fn bin_known(bin: &str) -> io::Result<()> {
    if media_settings::is_unreadable_bin(bin) {
        return Err(io::Error::other(
            "media management settings unreadable; nothing deleted",
        ));
    }
    Ok(())
}

/// Upstream's `DeleteFolder`: into `bin/<folder name>` (merged with one
/// there, a file landing on one there numbered as [`recycle_file`]'s), or
/// gone when `bin` is empty. Blocking.
///
/// # Errors
/// The move or the delete failing; the settings' recycle bin unreadable
/// (nothing is moved or deleted).
pub fn recycle_folder(bin: &str, path: &Path) -> io::Result<()> {
    crate::dry_run::writes_allowed()?;
    bin_known(bin)?;
    if bin.trim().is_empty() {
        return fs::remove_dir_all(path);
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other(format!("{} has no folder name", path.display())))?;
    let destination = move_folder_into_bin(path, &Path::new(bin).join(name))?;
    let mut files = Vec::new();
    files_under(&destination, &mut files)?;
    for file in files {
        touch(&file);
    }
    Ok(())
}

/// Upstream's `DeleteFile`: into `bin/<subfolder>/`, numbered `_2`, `_3`…
/// when a file of that name is there, or gone when `bin` is empty.
/// Blocking.
///
/// # Errors
/// The folder can't be made, or the move or the delete failing; the
/// settings' recycle bin unreadable (nothing is moved or deleted).
pub fn recycle_file(bin: &str, path: &Path, subfolder: &str) -> io::Result<()> {
    recycle_file_to(bin, path, subfolder).map(drop)
}

/// [`recycle_file`], saying where the file went: `None` when it was
/// deleted (no bin). Blocking.
///
/// # Errors
/// As [`recycle_file`].
pub fn recycle_file_to(bin: &str, path: &Path, subfolder: &str) -> io::Result<Option<PathBuf>> {
    crate::dry_run::writes_allowed()?;
    bin_known(bin)?;
    if bin.trim().is_empty() {
        return fs::remove_file(path).map(|()| None);
    }
    // Plain names only: an absolute subfolder or one climbing out would
    // put the file outside the bin (`join` of an absolute path is that
    // path), even back in its own folder under another name.
    let mut folder = PathBuf::from(bin);
    for part in Path::new(subfolder).components() {
        if let std::path::Component::Normal(name) = part {
            folder.push(name);
        }
    }
    fs::create_dir_all(&folder)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other(format!("{} has no file name", path.display())))?;
    let destination = free_name(&folder.join(name));
    let temporary =
        crate::import::transfer::place(path, &destination, crate::import::transfer::Mode::Move)?;
    crate::import::transfer::finish(
        &temporary,
        &destination,
        path,
        crate::import::transfer::Mode::Move,
    )?;
    touch(&destination);
    Ok(Some(destination))
}

/// `wanted` when nothing is there, else the first of `stem_2.ext`,
/// `stem_3.ext`… beside it that is free (a link there counts, even a
/// broken one): upstream's `DeleteFile` numbering, so a recycled file
/// never replaces one in the bin.
pub(crate) fn free_name(wanted: &Path) -> PathBuf {
    let folder = wanted.parent().unwrap_or(Path::new(""));
    let name = wanted.file_name().unwrap_or_default();
    let stem = wanted
        .file_stem()
        .unwrap_or(name)
        .to_string_lossy()
        .into_owned();
    let extension = wanted
        .extension()
        .map(|ext| ext.to_string_lossy().into_owned());
    let mut destination = wanted.to_path_buf();
    let mut index = 1;
    while fs::symlink_metadata(&destination).is_ok() {
        index += 1;
        destination = folder.join(match &extension {
            Some(extension) => format!("{stem}_{index}.{extension}"),
            None => format!("{stem}_{index}"),
        });
    }
    destination
}

/// The folder recycled files of a series go under: the series folder's
/// name and the file's folders below it (upstream's subfolder, relative to
/// the series folder's parent).
#[must_use]
pub fn subfolder(series_path: &Path, relative_path: &str) -> String {
    let series = series_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match Path::new(relative_path).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => Path::new(&series)
            .join(parent)
            .to_string_lossy()
            .into_owned(),
        _ => series,
    }
}

/// A file in the recycle bin, for System > Recycle Bin (D191).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinFile {
    /// Below the bin, `/`-separated.
    pub relative: String,
    pub size: u64,
    pub recycled: SystemTime,
}

/// Every file in `bin`, most recently recycled first. Blocking.
///
/// # Errors
/// The bin can't be read (`NotFound` when it doesn't exist yet).
pub fn bin_files(bin: &Path) -> io::Result<Vec<BinFile>> {
    let mut found = Vec::new();
    files_with_folder_times(bin, SystemTime::UNIX_EPOCH, &mut found)?;
    let mut files: Vec<BinFile> = found
        .into_iter()
        .filter_map(|(path, folders)| {
            let relative = path.strip_prefix(bin).ok()?.to_string_lossy().into_owned();
            let size = fs::symlink_metadata(&path).ok()?.len();
            let recycled = recycled_at(&path, folders).ok()?;
            Some(BinFile {
                relative,
                size,
                recycled,
            })
        })
        .collect();
    files.sort_by(|a, b| {
        b.recycled
            .cmp(&a.recycled)
            .then_with(|| a.relative.cmp(&b.relative))
    });
    Ok(files)
}

/// The bin file at `relative`: plain names only (no `..`, no root), each
/// folder on the way a real folder (a link to one could lead out of the
/// bin, D192), and a regular file, not a link or folder.
fn bin_file(bin: &Path, relative: &str) -> io::Result<PathBuf> {
    let path = Path::new(relative);
    if relative.is_empty()
        || !path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a path in the recycle bin",
        ));
    }
    let mut file = bin.to_path_buf();
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        file.push(part);
        let kind = fs::symlink_metadata(&file)?.file_type();
        let expected = if parts.peek().is_some() {
            kind.is_dir()
        } else {
            kind.is_file()
        };
        if !expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a file in the recycle bin",
            ));
        }
    }
    Ok(file)
}

/// Moves the bin file at `relative` to `target` (folders made as needed),
/// never over a file there; emptied bin folders go. Blocking.
///
/// # Errors
/// Not a bin file, `target` taken, or the move failing.
pub fn restore(bin: &Path, relative: &str, target: &Path) -> io::Result<()> {
    crate::dry_run::writes_allowed()?;
    let file = bin_file(bin, relative)?;
    if fs::symlink_metadata(target).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", target.display()),
        ));
    }
    let mode = crate::import::transfer::Mode::Move;
    let temporary = crate::import::transfer::place(&file, target, mode)?;
    if let Err(error) = crate::import::transfer::finish(&temporary, target, &file, mode) {
        crate::import::transfer::abandon(&temporary);
        return Err(error);
    }
    remove_empty_folders(bin, true)?;
    Ok(())
}

/// Deletes the bin file at `relative`; emptied bin folders go. Blocking.
///
/// # Errors
/// Not a bin file, or the delete failing.
pub fn delete(bin: &Path, relative: &str) -> io::Result<()> {
    crate::dry_run::writes_allowed()?;
    fs::remove_file(bin_file(bin, relative)?)?;
    remove_empty_folders(bin, true)?;
    Ok(())
}

/// A library, item or download client folder at or inside `bin`, if
/// any: a bin saved before the validators knew every library (D181) or
/// the clients' folders may hold one, and nothing may empty it then.
///
/// # Errors
/// The database's.
pub async fn library_folder_in(
    pool: &PgPool,
    bin: &str,
) -> Result<Option<String>, denkeeper_db::sqlx::Error> {
    let clean_bin = crate::disk::clean_path(bin);
    let mut library_folders = crate::import::series_folder::all_root_folders(pool).await?;
    library_folders.extend(crate::import::series_folder::folders_in_use(pool).await?);
    // And the download clients': the cleanup would delete old downloads
    // and seeding files (the audit's J3).
    library_folders.extend(crate::import::source_folder::client_folders(pool).await?);
    Ok(library_folders.into_iter().find(|folder| {
        let folder = crate::disk::clean_path(folder);
        folder == clean_bin || crate::disk::is_parent_path(&clean_bin, &folder)
    }))
}

/// Upstream's `Cleanup`: files recycled more than `days` ago go, then
/// emptied folders. Returns how many files went. Blocking.
///
/// # Errors
/// The recycle bin can't be read.
pub fn clean_up(bin: &Path, days: u32, now: SystemTime) -> io::Result<usize> {
    crate::dry_run::writes_allowed()?;
    let keep = Duration::from_secs(u64::from(days) * 24 * 60 * 60);
    let mut files = Vec::new();
    files_with_folder_times(bin, SystemTime::UNIX_EPOCH, &mut files)?;
    let mut removed = 0;
    for (file, folders) in files {
        let recycled = recycled_at(&file, folders);
        let old = recycled.is_ok_and(|at| at + keep <= now);
        if old && fs::remove_file(&file).is_ok() {
            removed += 1;
        }
    }
    remove_empty_folders(bin, true)?;
    Ok(removed)
}

/// Removes emptied folders below `folder` (and `folder` itself unless it is
/// the top); `true` when `folder` is empty afterwards.
fn remove_empty_folders(folder: &Path, top: bool) -> io::Result<bool> {
    let mut empty = true;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            if !remove_empty_folders(&entry.path(), false)? {
                empty = false;
            }
        } else {
            empty = false;
        }
    }
    if empty && !top {
        fs::remove_dir(folder)?;
    }
    Ok(empty)
}

/// `CleanUpRecycleBin`, daily as upstream's: nothing without a recycle bin
/// or with 0 cleanup days.
///
/// # Errors
/// The settings can't be read or the recycle bin can't be read.
pub async fn clean_up_recycle_bin(pool: &PgPool) -> HandlerResult {
    let settings = media_settings::media_management(pool)
        .await
        .map_err(|error| CommandError::new(format!("Database error: {error}")))?;
    if media_settings::is_unreadable_bin(&settings.recycle_bin) {
        return Err(CommandError::new(
            "Media management settings unreadable: the recycle bin isn't cleaned up. Save them again."
                .to_owned(),
        ));
    }
    let bin = settings.recycle_bin.trim().to_owned();
    let Ok(days) = u32::try_from(settings.recycle_bin_cleanup_days) else {
        return Ok(Some("Recycle bin cleanup is off".to_owned()));
    };
    if bin.is_empty() || days == 0 {
        return Ok(Some("Recycle bin cleanup is off".to_owned()));
    }
    let planned = crate::dry_run::Planned {
        library: None,
        kind: crate::dry_run::PlannedKind::EmptyRecycleBin,
        subject: &format!("Files older than {days} day(s)"),
        source: &bin,
        target: "",
    };
    if crate::dry_run::instead(pool, &planned).await {
        return Ok(Some(crate::dry_run::NOT_DONE.to_owned()));
    }
    // A bin saved before the validators knew every library (D181) may
    // hold one: never clean that.
    if let Some(folder) = library_folder_in(pool, &bin)
        .await
        .map_err(|error| CommandError::new(format!("Database error: {error}")))?
    {
        return Err(CommandError::new(format!(
            "The recycle bin {bin} holds the library folder {folder}: not cleaning it up. Choose another recycle bin."
        )));
    }
    let removed =
        tokio::task::spawn_blocking(move || clean_up(Path::new(&bin), days, SystemTime::now()))
            .await
            .map_err(|error| CommandError::new(format!("The cleanup stopped: {error}")))?
            .map_err(|error| {
                CommandError::new(format!("Unable to clean up the recycle bin: {error}"))
            })?;
    Ok(Some(format!(
        "Removed {removed} file(s) from the recycle bin"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_folders_are_recycled_numbered_and_cleaned_up() {
        let disk = tempfile::tempdir().expect("a temporary folder");
        let bin = disk.path().join("bin");
        let bin_text = bin.to_string_lossy().into_owned();
        let series = disk.path().join("tv/Show");
        fs::create_dir_all(series.join("Season 1")).expect("made");
        for _ in 0..2 {
            fs::write(series.join("Season 1/e1.mkv"), b"video").expect("written");
            recycle_file(
                &bin_text,
                &series.join("Season 1/e1.mkv"),
                &subfolder(&series, "Season 1/e1.mkv"),
            )
            .expect("recycled");
        }
        assert!(
            bin.join("Show/Season 1/e1.mkv").is_file(),
            "a recycled file keeps its path under the series' name in the bin"
        );
        assert!(bin.join("Show/Season 1/e1_2.mkv").is_file(), "numbered");
        fs::write(series.join("Season 1/e2.mkv"), b"video").expect("written");
        recycle_folder(&bin_text, &series).expect("recycled");
        assert!(
            !series.exists(),
            "a recycled folder leaves the library: {series:?}"
        );
        assert!(bin.join("Show/Season 1/e2.mkv").is_file(), "merged");

        let later = SystemTime::now() + Duration::from_secs(8 * 24 * 60 * 60);
        assert_eq!(
            clean_up(&bin, 30, later).expect("cleaned"),
            0,
            "kept 30 days"
        );
        assert_eq!(clean_up(&bin, 7, later).expect("cleaned"), 3);
        assert!(
            bin.is_dir() && fs::read_dir(&bin).expect("read").next().is_none(),
            "emptied, kept"
        );

        // Without a recycle bin: gone.
        fs::create_dir_all(series.join("Season 1")).expect("made");
        fs::write(series.join("Season 1/e3.mkv"), b"video").expect("written");
        recycle_file("", &series.join("Season 1/e3.mkv"), "").expect("deleted");
        recycle_folder(" ", &series).expect("deleted");
        assert!(
            !series.exists(),
            "without a recycle bin the folder is deleted: {series:?}"
        );
    }

    #[test]
    fn a_subfolder_never_leads_out_of_the_bin() {
        let disk = tempfile::tempdir().expect("a temporary folder");
        let bin = disk.path().join("bin");
        let folder = disk.path().join("elsewhere");
        fs::create_dir_all(&folder).expect("made");
        let file = folder.join("01.flac");
        fs::write(&file, b"x").expect("written");
        let absolute = folder.to_string_lossy().into_owned();
        let went = recycle_file_to(&bin.to_string_lossy(), &file, &absolute)
            .expect("recycled")
            .expect("into the bin");
        assert!(went.starts_with(&bin), "in the bin: {}", went.display());
        assert!(!folder.join("01_2.flac").exists(), "not renamed in place");
        fs::write(&file, b"y").expect("written");
        let went = recycle_file_to(&bin.to_string_lossy(), &file, "../../up")
            .expect("recycled")
            .expect("into the bin");
        assert_eq!(went, bin.join("up/01.flac"), "climbing dropped");
    }

    #[test]
    fn a_folder_recycled_onto_recycled_files_numbers_its_own() {
        let disk = tempfile::tempdir().expect("a temporary folder");
        let bin = disk.path().join("bin");
        let bin_text = bin.to_string_lossy().into_owned();
        let series = disk.path().join("tv/Show");
        fs::create_dir_all(series.join("Season 1")).expect("made");
        // An upgrade recycled the old copy first.
        fs::write(series.join("Season 1/e1.mkv"), b"old").expect("written");
        recycle_file(
            &bin_text,
            &series.join("Season 1/e1.mkv"),
            &subfolder(&series, "Season 1/e1.mkv"),
        )
        .expect("recycled");
        fs::write(series.join("Season 1/e1.mkv"), b"current").expect("written");
        fs::write(series.join("Season 1/e2.mkv"), b"two").expect("written");
        recycle_folder(&bin_text, &series).expect("recycled");
        assert!(!series.exists(), "the folder went");
        let read = |relative: &str| fs::read(bin.join(relative)).expect(relative);
        assert_eq!(read("Show/Season 1/e1.mkv"), b"old", "kept");
        assert_eq!(read("Show/Season 1/e1_2.mkv"), b"current", "numbered");
        assert_eq!(read("Show/Season 1/e2.mkv"), b"two", "merged");

        // Another root's folder of the same name, a broken link in the bin
        // counting as taken, and a file in the bin where a folder goes.
        let movie = disk.path().join("movies/Show");
        fs::create_dir_all(movie.join("Season 1")).expect("made");
        fs::create_dir_all(movie.join("extras")).expect("made");
        fs::write(movie.join("Season 1/e1.mkv"), b"other root").expect("written");
        fs::write(movie.join("Season 1/e3.mkv"), b"three").expect("written");
        fs::write(movie.join("extras/a.mkv"), b"extra").expect("written");
        std::os::unix::fs::symlink(disk.path().join("gone"), bin.join("Show/Season 1/e3.mkv"))
            .expect("linked");
        fs::write(bin.join("Show/extras"), b"a file").expect("written");
        recycle_folder(&bin_text, &movie).expect("recycled");
        assert_eq!(read("Show/Season 1/e1.mkv"), b"old", "still kept");
        assert_eq!(read("Show/Season 1/e1_3.mkv"), b"other root");
        assert_eq!(read("Show/Season 1/e3_2.mkv"), b"three");
        assert!(
            fs::symlink_metadata(bin.join("Show/Season 1/e3.mkv"))
                .expect("there")
                .is_symlink(),
            "the link stays"
        );
        assert_eq!(read("Show/extras"), b"a file", "the file stays");
        assert_eq!(read("Show/extras_2/a.mkv"), b"extra", "the folder numbered");
    }

    #[test]
    fn bin_files_are_listed_restored_and_deleted() {
        let root = tempfile::tempdir().expect("temp");
        let bin = root.path().join("bin");
        fs::create_dir_all(bin.join("Show/Season 1")).expect("bin");
        fs::write(bin.join("Show/Season 1/Show - S01E01.mkv"), b"one").expect("file");
        fs::write(bin.join("Show/Season 1/Show - S01E02.mkv"), b"two!").expect("file");
        let files = bin_files(&bin).expect("listed");
        let mut names: Vec<(&str, u64)> = files
            .iter()
            .map(|file| (file.relative.as_str(), file.size))
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                ("Show/Season 1/Show - S01E01.mkv", 3),
                ("Show/Season 1/Show - S01E02.mkv", 4)
            ]
        );

        let target = root.path().join("tv/Show/Season 1/Show - S01E01.mkv");
        restore(&bin, "Show/Season 1/Show - S01E01.mkv", &target).expect("restored");
        assert_eq!(fs::read(&target).expect("back"), b"one");
        let taken = restore(&bin, "Show/Season 1/Show - S01E02.mkv", &target);
        assert_eq!(
            taken.expect_err("taken").kind(),
            io::ErrorKind::AlreadyExists
        );
        for bad in ["../outside.mkv", "/etc/passwd", "Show", ""] {
            assert!(delete(&bin, bad).is_err(), "{bad}");
        }
        delete(&bin, "Show/Season 1/Show - S01E02.mkv").expect("deleted");
        assert!(
            bin.is_dir() && !bin.join("Show").exists(),
            "emptied folders go, the bin stays"
        );
    }

    /// D192: a linked folder inside the bin never leads a restore or a
    /// delete to a file outside it.
    #[cfg(unix)]
    #[test]
    fn a_linked_folder_in_the_bin_leads_nowhere() {
        let root = tempfile::tempdir().expect("temp");
        let bin = root.path().join("bin");
        let outside = root.path().join("library/Show");
        fs::create_dir_all(&bin).expect("bin");
        fs::create_dir_all(&outside).expect("outside");
        fs::write(outside.join("e01.mkv"), b"keep").expect("file");
        std::os::unix::fs::symlink(&outside, bin.join("Show")).expect("linked");
        assert!(delete(&bin, "Show/e01.mkv").is_err(), "through the link");
        let target = root.path().join("elsewhere/e01.mkv");
        assert!(
            restore(&bin, "Show/e01.mkv", &target).is_err(),
            "through the link"
        );
        assert_eq!(
            fs::read(outside.join("e01.mkv")).expect("still there"),
            b"keep"
        );
        assert!(!target.exists(), "nothing moved");
    }

    #[test]
    fn a_file_whose_time_cant_be_set_is_recycled_and_kept() {
        use std::os::unix::fs::PermissionsExt;
        let disk = tempfile::tempdir().expect("a temporary folder");
        let bin = disk.path().join("bin");
        let bin_text = bin.to_string_lossy().into_owned();
        let series = disk.path().join("tv/Show");
        fs::create_dir_all(&series).expect("made");
        let file = series.join("e1.mkv");
        fs::write(&file, b"video").expect("written");
        let year_ago = SystemTime::now() - Duration::from_secs(365 * 24 * 60 * 60);
        fs::File::options()
            .write(true)
            .open(&file)
            .and_then(|open| open.set_modified(year_ago))
            .expect("dated");
        // Not writable: opening it to set the time fails, as for a file
        // another user owns.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).expect("read-only");
        let recycled = recycle_file_to(&bin_text, &file, "Show")
            .expect("recycled, though its time isn't set")
            .expect("into the bin");
        assert!(
            recycled.is_file() && !file.exists(),
            "the file is moved into the bin though its time isn't set: {recycled:?}"
        );
        let tomorrow = SystemTime::now() + Duration::from_secs(24 * 60 * 60);
        assert_eq!(
            clean_up(&bin, 7, tomorrow).expect("cleaned"),
            0,
            "kept by the time it was moved in, not its old one"
        );

        // A folder recycled whole: its files' times aren't changed by
        // the rename, the folder's is.
        let other = disk.path().join("tv/Other");
        fs::create_dir_all(&other).expect("made");
        fs::write(other.join("e1.mkv"), b"video").expect("written");
        fs::File::options()
            .write(true)
            .open(other.join("e1.mkv"))
            .and_then(|open| open.set_modified(year_ago))
            .expect("dated");
        fs::set_permissions(other.join("e1.mkv"), fs::Permissions::from_mode(0o444))
            .expect("read-only");
        recycle_folder(&bin_text, &other).expect("recycled");
        assert_eq!(clean_up(&bin, 7, tomorrow).expect("cleaned"), 0, "kept");
        let later = SystemTime::now() + Duration::from_secs(8 * 24 * 60 * 60);
        assert_eq!(clean_up(&bin, 7, later).expect("cleaned"), 2, "then gone");
    }
}

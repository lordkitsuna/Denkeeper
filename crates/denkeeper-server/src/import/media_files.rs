//! Video files on disk: which files count (upstream's
//! `MediaFileExtensions` and `DiskScanService` exclusions), samples by name
//! (D28).

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Utc};

/// Upstream's video extensions.
const VIDEO_EXTENSIONS: [&str; 44] = [
    "webm", "m4v", "3gp", "nsv", "ty", "strm", "rm", "rmvb", "m3u", "ifo", "mov", "qt", "divx",
    "xvid", "bivx", "nrg", "pva", "wmv", "asf", "asx", "ogm", "ogv", "m2v", "avi", "bin", "dat",
    "mpg", "mpeg", "mp4", "avc", "vp3", "svq3", "nuv", "viv", "dv", "fli", "flv", "wpl", "img",
    "iso", "vob", "mkv", "ts", "wtv",
];

/// Folders upstream's disk scan skips (case ignored); names starting with a
/// dot are skipped too.
const EXCLUDED_FOLDERS: [&str; 13] = [
    "extras",
    "@eadir",
    "extrafanart",
    "plex versions",
    "behind the scenes",
    "deleted scenes",
    "featurettes",
    "interviews",
    "scenes",
    "shorts",
    "trailers",
    "other",
    "sample",
];

/// Folders Lidarr's disk scan skips (its `ExcludedSubFoldersRegex`, case
/// ignored); names starting with a dot too. Fewer than upstream's video
/// list: a music library's "Other" or "Interviews" folder holds tracks.
const MUSIC_EXCLUDED_FOLDERS: [&str; 4] = ["extras", "@eadir", "extrafanart", "plex versions"];

/// A video file found under a root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFile {
    pub path: PathBuf,
    /// Relative to the root, `/`-separated; '' when the root is the file.
    pub relative_path: String,
    pub size: i64,
    pub modified: Option<DateTime<Utc>>,
}

/// A library folder's listing: its files, and the paths under it that
/// couldn't be read.
#[derive(Debug, Default)]
pub struct LibraryListing {
    pub files: Vec<FoundFile>,
    /// What lies out of reach, not gone: links, to files or to folders,
    /// pointing nowhere or at something that can't be read (a mount
    /// offline?), and files and folders the listing couldn't read or
    /// look at (permissions, an I/O error), whatever under them included.
    /// Something gone while it was listed isn't here.
    pub unreadable: Vec<PathBuf>,
}

impl LibraryListing {
    /// Whether `path` is one of the unreadable paths or lies under one.
    #[must_use]
    pub fn hides(&self, path: &Path) -> bool {
        self.unreadable
            .iter()
            .any(|unreadable| path.starts_with(unreadable))
    }

    /// The files found, with each recorded file (`known`: its path
    /// relative to `root`, and its size) that an unreadable path hides
    /// added at its recorded size and with no date. Upstream's `GetFiles`
    /// lists a broken link without reading it, so its
    /// `MediaFileTableCleanupService` keeps the record rather than
    /// deleting it as missing from disk; a file or folder that can't be
    /// read is out of reach the same way. An unrecorded file there is
    /// left out, never imported.
    #[must_use]
    pub fn into_files_keeping<'a>(
        mut self,
        root: &Path,
        known: impl IntoIterator<Item = (&'a str, i64)>,
    ) -> Vec<FoundFile> {
        for (relative_path, size) in known {
            let path = root.join(relative_path);
            if self.hides(&path)
                && !self
                    .files
                    .iter()
                    .any(|file| file.relative_path == relative_path)
            {
                self.files.push(FoundFile {
                    path,
                    relative_path: relative_path.to_owned(),
                    size,
                    modified: None,
                });
            }
        }
        self.files
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        self.files
    }
}

/// Whether `path` is a symbolic link whose target can't be read: a
/// library folder that is one isn't gone, so its files' records stay.
#[must_use]
pub fn is_unreadable_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
        && fs::metadata(path).is_err()
}

#[must_use]
pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            VIDEO_EXTENSIONS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
                || extension.eq_ignore_ascii_case("m2ts")
        })
}

fn excluded_file(name: &str) -> bool {
    name.starts_with("._")
        || name.eq_ignore_ascii_case("Thumbs.db")
        || name.eq_ignore_ascii_case(".DS_Store")
        || name.ends_with(".partial~")
}

fn excluded_folder(name: &str, excluded: &[&str]) -> bool {
    name.starts_with('.')
        || excluded
            .iter()
            .any(|excluded| excluded.eq_ignore_ascii_case(name))
}

fn found(path: PathBuf, relative_path: String, metadata: &fs::Metadata) -> FoundFile {
    FoundFile {
        path,
        relative_path,
        size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
        modified: metadata
            .modified()
            .ok()
            .filter(|modified| *modified > SystemTime::UNIX_EPOCH)
            .map(DateTime::<Utc>::from),
    }
}

/// The video files at `root` (a file or a folder walked to any depth),
/// sorted by path. Blocking: run it on a blocking thread.
///
/// # Errors
/// `root` can't be read.
pub fn list_video_files(root: &Path) -> io::Result<Vec<FoundFile>> {
    list_library_video_files(root).map(|listing| listing.files)
}

/// [`list_video_files`] with what it couldn't read, for the disk scans
/// that forget files gone from disk.
///
/// # Errors
/// `root` can't be read.
pub fn list_library_video_files(root: &Path) -> io::Result<LibraryListing> {
    list_files_where(root, is_video, &EXCLUDED_FOLDERS, Links::Follow).map(|walk| walk.listing)
}

/// [`list_video_files`] in a download client's folder, symbolic links
/// left out: a torrent can carry links (BEP 47), and importing one would
/// copy or link whatever it points at into the library (D181). Library
/// scans still follow links, which some libraries are made of.
///
/// # Errors
/// `root`, or a file or folder under it, can't be read: a download isn't
/// imported in part.
pub fn list_downloaded_video_files(root: &Path) -> io::Result<Vec<FoundFile>> {
    list_files_where(root, is_video, &EXCLUDED_FOLDERS, Links::Skip).and_then(Walk::into_whole)
}

/// [`list_audio_files`] in a download client's folder, links left out as
/// [`list_downloaded_video_files`] leaves them.
///
/// # Errors
/// As [`list_downloaded_video_files`].
pub fn list_downloaded_audio_files(root: &Path) -> io::Result<Vec<FoundFile>> {
    list_files_where(root, is_audio, &MUSIC_EXCLUDED_FOLDERS, Links::Skip)
        .and_then(Walk::into_whole)
}

/// The cue sheets (`.cue`) under `root`, as [`list_downloaded_audio_files`]
/// walks it (D191, 21e).
///
/// # Errors
/// As [`list_downloaded_video_files`].
pub fn list_cue_sheets(root: &Path) -> io::Result<Vec<PathBuf>> {
    let is_cue = |path: &Path| {
        path.extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("cue"))
    };
    Ok(
        list_files_where(root, is_cue, &MUSIC_EXCLUDED_FOLDERS, Links::Skip)
            .and_then(Walk::into_whole)?
            .into_iter()
            .map(|file| file.path)
            .collect(),
    )
}

/// Whether a listing follows symbolic links, to files and to folders.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Links {
    Follow,
    Skip,
}

/// Lidarr's audio files at `root` (a file or a folder walked to any
/// depth, its `FilterPaths` folders and files left out), sorted by path.
/// Blocking.
///
/// # Errors
/// `root` can't be read.
pub fn list_audio_files(root: &Path) -> io::Result<Vec<FoundFile>> {
    list_library_audio_files(root).map(|listing| listing.files)
}

/// [`list_audio_files`] with what it couldn't read, as
/// [`list_library_video_files`].
///
/// # Errors
/// `root` can't be read.
pub fn list_library_audio_files(root: &Path) -> io::Result<LibraryListing> {
    list_files_where(root, is_audio, &MUSIC_EXCLUDED_FOLDERS, Links::Follow)
        .map(|walk| walk.listing)
}

/// Whether Lidarr treats the file as audio, by its extension.
#[must_use]
pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            denkeeper_parser::music_quality_parser::is_music_extension(&format!(".{extension}"))
        })
}

/// A walk's listing, and the first read error it passed over.
#[derive(Debug, Default)]
struct Walk {
    listing: LibraryListing,
    /// With the path it is about.
    first_error: Option<io::Error>,
}

impl Walk {
    /// Notes `path`, which couldn't be read or looked at, as out of
    /// reach. Something gone while it was listed (`NotFound`) is gone,
    /// not out of reach.
    fn unreadable(&mut self, path: PathBuf, error: io::Error) {
        if error.kind() == io::ErrorKind::NotFound {
            tracing::debug!(path = %path.display(), "gone while listed");
            return;
        }
        tracing::warn!(path = %path.display(), %error, "can't be read; what is under it is out of reach");
        if self.first_error.is_none() {
            self.first_error = Some(io::Error::new(
                error.kind(),
                format!("{}: {error}", path.display()),
            ));
        }
        self.listing.unreadable.push(path);
    }

    /// The files, when everything under the root could be read.
    fn into_whole(self) -> io::Result<Vec<FoundFile>> {
        match self.first_error {
            Some(error) => Err(error),
            None => Ok(self.listing.files),
        }
    }
}

/// The files under `root` that `keep` takes, folders of `excluded`'s
/// names and hidden ones left out. What can't be read under `root` (a
/// folder, an entry, a file's or a folder's metadata, a link's target)
/// is noted in the listing's `unreadable` and passed over, so a library
/// scan forgets nothing there.
fn list_files_where(
    root: &Path,
    keep: fn(&Path) -> bool,
    excluded: &[&str],
    links: Links,
) -> io::Result<Walk> {
    let metadata = fs::metadata(root)?;
    if metadata.is_file() {
        let files = if keep(root) {
            vec![found(root.to_path_buf(), String::new(), &metadata)]
        } else {
            Vec::new()
        };
        return Ok(Walk {
            listing: LibraryListing {
                files,
                unreadable: Vec::new(),
            },
            first_error: None,
        });
    }
    let mut walk = Walk::default();
    // Folders walked, by device and inode: a link back up the tree is
    // walked once.
    let mut walked = HashSet::from([(metadata.dev(), metadata.ino())]);
    let mut folders = vec![(root.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            // The root unreadable is the caller's to handle.
            Err(error) if prefix.is_empty() => return Err(error),
            Err(error) => {
                walk.unreadable(folder, error);
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    // The rest of the folder can't be read.
                    walk.unreadable(folder, error);
                    break;
                }
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) => {
                    walk.unreadable(entry.path(), error);
                    continue;
                }
            };
            if kind.is_symlink() && links == Links::Skip {
                continue;
            }
            let is_folder = if kind.is_symlink() {
                // Read as what it points at; a link pointing nowhere is
                // passed over rather than failing the listing, and noted.
                match fs::metadata(entry.path()) {
                    Ok(target) => target.is_dir(),
                    Err(_) => {
                        walk.listing.unreadable.push(entry.path());
                        continue;
                    }
                }
            } else {
                kind.is_dir()
            };
            if is_folder {
                if excluded_folder(&name, excluded) {
                    continue;
                }
                match fs::metadata(entry.path()) {
                    Ok(target) => {
                        if walked.insert((target.dev(), target.ino())) {
                            folders.push((entry.path(), relative));
                        }
                    }
                    Err(error) => walk.unreadable(entry.path(), error),
                }
            } else if !excluded_file(&name) && keep(&entry.path()) {
                match fs::metadata(entry.path()) {
                    Ok(metadata) if metadata.is_file() => {
                        walk.listing
                            .files
                            .push(found(entry.path(), relative, &metadata));
                    }
                    Ok(_) => {}
                    Err(error) => walk.unreadable(entry.path(), error),
                }
            }
        }
    }
    walk.listing
        .files
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(walk)
}

/// The files under the series folder that aren't videos, `/`-separated
/// relative paths, sorted (upstream's `GetNonVideoFiles` with
/// `FilterPaths`: the same folders and files left out as for videos).
/// Blocking.
///
/// # Errors
/// `root` can't be read.
pub fn list_other_files(root: &Path) -> io::Result<Vec<String>> {
    list_relative_files_except(root, is_video, &EXCLUDED_FOLDERS)
}

/// The files under the artist folder that aren't audio, as
/// [`list_other_files`] (Lidarr's `GetNonAudioFiles` with `FilterPaths`).
/// Blocking.
///
/// # Errors
/// `root` can't be read.
pub fn list_non_audio_files(root: &Path) -> io::Result<Vec<String>> {
    list_relative_files_except(root, is_audio, &MUSIC_EXCLUDED_FOLDERS)
}

/// [`list_non_audio_files`] for a library scan, as
/// [`list_library_audio_files`] lists the audio: links to files and to
/// folders followed, and what couldn't be read (a broken link, a mount
/// offline) noted, so the records of the extras there are kept.
/// Blocking.
///
/// # Errors
/// `root` can't be read.
pub fn list_library_non_audio_files(root: &Path) -> io::Result<LibraryListing> {
    list_files_where(
        root,
        |path| !is_audio(path),
        &MUSIC_EXCLUDED_FOLDERS,
        Links::Follow,
    )
    .map(|walk| walk.listing)
}

fn list_relative_files_except(
    root: &Path,
    skip: fn(&Path) -> bool,
    excluded: &[&str],
) -> io::Result<Vec<String>> {
    let mut files = Vec::new();
    let mut folders = vec![(root.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                if !excluded_folder(&name, excluded) {
                    folders.push((entry.path(), relative));
                }
            } else if kind.is_file() && !excluded_file(&name) && !skip(&entry.path()) {
                files.push(relative);
            }
        }
    }
    files.sort();
    Ok(files)
}

/// D28: without media info, a file is a sample when a word of its name or
/// of its folders is "sample". Specials never are, as upstream.
#[must_use]
pub fn is_sample(relative_path: &str, special: bool) -> bool {
    if special {
        return false;
    }
    relative_path
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| word.eq_ignore_ascii_case("sample"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_are_listed_without_their_links() {
        let folder = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("config.toml");
        fs::write(&secret, b"secret").unwrap();
        fs::write(folder.path().join("Show.S01E01.mkv"), b"video").unwrap();
        std::os::unix::fs::symlink(&secret, folder.path().join("Show.S01E02.mkv")).unwrap();
        std::os::unix::fs::symlink(&secret, folder.path().join("02 Two.flac")).unwrap();
        let names = |files: Vec<FoundFile>| -> Vec<String> {
            files.into_iter().map(|file| file.relative_path).collect()
        };
        assert_eq!(
            names(list_downloaded_video_files(folder.path()).unwrap()),
            ["Show.S01E01.mkv"]
        );
        assert!(
            list_downloaded_audio_files(folder.path())
                .unwrap()
                .is_empty(),
            "a link in a download is never listed as audio"
        );
        // Lidarr's folders, not the videos' (D181).
        fs::create_dir_all(folder.path().join("Other")).unwrap();
        fs::write(folder.path().join("Other/01 One.flac"), b"audio").unwrap();
        fs::write(folder.path().join("Other/Show.S01E03.mkv"), b"video").unwrap();
        assert_eq!(
            names(list_audio_files(folder.path()).unwrap()),
            ["02 Two.flac", "Other/01 One.flac"],
            "the library's link followed, \"Other\" read"
        );
        assert!(
            !names(list_video_files(folder.path()).unwrap())
                .contains(&"Other/Show.S01E03.mkv".to_owned()),
            "the video listing leaves out a video in the music folder"
        );
        assert_eq!(
            names(list_video_files(folder.path()).unwrap()),
            ["Show.S01E01.mkv", "Show.S01E02.mkv"],
            "a library's links are followed"
        );
    }

    #[test]
    fn library_scans_walk_linked_folders_once_and_pass_dangling_links() {
        // D182: an artist folder on another disk, linked into the root.
        let root = tempfile::tempdir().unwrap();
        let other_disk = tempfile::tempdir().unwrap();
        let artist = other_disk.path().join("Artist");
        fs::create_dir_all(artist.join("Album")).unwrap();
        fs::write(artist.join("Album/01 One.flac"), b"audio").unwrap();
        std::os::unix::fs::symlink(&artist, root.path().join("Artist")).unwrap();
        // A link back up the tree, and one pointing nowhere.
        std::os::unix::fs::symlink(root.path(), artist.join("Album/loop")).unwrap();
        std::os::unix::fs::symlink(
            root.path().join("gone.flac"),
            root.path().join("02 Two.flac"),
        )
        .unwrap();
        let names: Vec<String> = list_audio_files(root.path())
            .unwrap()
            .into_iter()
            .map(|file| file.relative_path)
            .collect();
        assert_eq!(names, ["Artist/Album/01 One.flac"]);
        assert!(
            list_downloaded_audio_files(root.path()).unwrap().is_empty(),
            "a download's linked folder isn't walked"
        );
    }

    #[test]
    fn a_library_listing_keeps_the_records_behind_broken_links() {
        // A library of links whose disk is offline: a file link and a
        // season folder link pointing nowhere.
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("Show.S01E03.mkv"), b"video").unwrap();
        std::os::unix::fs::symlink("/missing/e01.mkv", root.path().join("Show.S01E01.mkv"))
            .unwrap();
        std::os::unix::fs::symlink("/missing/Season 2", root.path().join("Season 2")).unwrap();
        let listing = list_library_video_files(root.path()).unwrap();
        let mut links = listing.unreadable.clone();
        links.sort();
        assert_eq!(
            links,
            [
                root.path().join("Season 2"),
                root.path().join("Show.S01E01.mkv")
            ],
            "both broken links noted"
        );
        assert!(
            listing.hides(&root.path().join("Season 2/Show.S02E01.mkv")),
            "a file under a broken folder link is hidden"
        );
        assert!(
            !listing.hides(&root.path().join("Show.S01E03.mkv")),
            "a readable file isn't"
        );
        let files = listing.into_files_keeping(
            root.path(),
            [
                ("Show.S01E01.mkv", 700),
                ("Season 2/Show.S02E01.mkv", 800),
                ("Show.S01E02.mkv", 900),
                ("Show.S01E03.mkv", 5),
            ],
        );
        let found: Vec<(&str, i64)> = files
            .iter()
            .map(|file| (file.relative_path.as_str(), file.size))
            .collect();
        assert_eq!(
            found,
            [
                ("Season 2/Show.S02E01.mkv", 800),
                ("Show.S01E01.mkv", 700),
                ("Show.S01E03.mkv", 5),
            ],
            "the hidden records kept at their size; the one truly gone isn't, nothing doubled"
        );
        assert!(
            list_video_files(root.path())
                .unwrap()
                .iter()
                .all(|file| file.relative_path == "Show.S01E03.mkv"),
            "the plain listing still passes broken links over"
        );
        assert!(
            is_unreadable_link(&root.path().join("Season 2")),
            "a broken folder link"
        );
        assert!(
            !is_unreadable_link(root.path()),
            "a folder that is there isn't one"
        );
    }

    #[test]
    fn a_library_listing_keeps_the_records_it_cant_read() {
        use std::os::unix::fs::PermissionsExt;
        // A folder that can be listed but not entered (no search right):
        // neither its file nor its subfolder can be looked at.
        let root = tempfile::tempdir().unwrap();
        let locked = root.path().join("Locked");
        fs::create_dir_all(locked.join("Season 2")).unwrap();
        fs::write(locked.join("Show.S01E01.mkv"), b"video").unwrap();
        fs::write(locked.join("Season 2/Show.S02E01.mkv"), b"video").unwrap();
        fs::write(root.path().join("Show.S01E03.mkv"), b"video").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).unwrap();
        let blocked = fs::metadata(locked.join("Show.S01E01.mkv")).is_err();
        let listing = list_library_video_files(root.path());
        let downloaded = list_downloaded_video_files(root.path());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            blocked,
            "the test needs file permissions to apply: run it as a user without CAP_DAC_OVERRIDE"
        );
        let listing = listing.unwrap();
        let mut unreadable = listing.unreadable.clone();
        unreadable.sort();
        assert_eq!(
            unreadable,
            [locked.join("Season 2"), locked.join("Show.S01E01.mkv")],
            "the folder and the file that can't be looked at are noted"
        );
        let files = listing.into_files_keeping(
            root.path(),
            [
                ("Locked/Show.S01E01.mkv", 700),
                ("Locked/Season 2/Show.S02E01.mkv", 800),
                ("Show.S01E02.mkv", 900),
                ("Show.S01E03.mkv", 5),
            ],
        );
        let found: Vec<(&str, i64)> = files
            .iter()
            .map(|file| (file.relative_path.as_str(), file.size))
            .collect();
        assert_eq!(
            found,
            [
                ("Locked/Season 2/Show.S02E01.mkv", 800),
                ("Locked/Show.S01E01.mkv", 700),
                ("Show.S01E03.mkv", 5),
            ],
            "the records out of reach kept at their size; the one truly gone isn't"
        );
        assert!(
            downloaded.is_err(),
            "a download isn't listed in part: {downloaded:?}"
        );
    }

    #[test]
    fn video_files_and_exclusions() {
        let root = tempfile::tempdir().expect("temporary folder");
        let make = |path: &str| {
            let full = root.path().join(path);
            fs::create_dir_all(full.parent().expect("parent")).expect("folders");
            fs::write(full, b"video").expect("file");
        };
        make("Show.S01E01.mkv");
        make("Season 01/Show.S01E02.MP4");
        make("Show.S01E01.nfo");
        make("Sample/Show.S01E01.sample.mkv");
        make("extras/Making.Of.mkv");
        make(".hidden/Show.S01E03.mkv");
        make("._Show.S01E04.mkv");
        let found = list_video_files(root.path()).expect("listed");
        let names: Vec<&str> = found
            .iter()
            .map(|file| file.relative_path.as_str())
            .collect();
        assert_eq!(names, ["Season 01/Show.S01E02.MP4", "Show.S01E01.mkv"]);
        assert_eq!(found[0].size, 5);
        let single = list_video_files(&root.path().join("Show.S01E01.mkv")).expect("listed");
        assert_eq!(single[0].relative_path, "");
    }

    #[test]
    fn samples_and_folders() {
        assert!(
            is_sample("Show.S01E01.720p-GRP-sample.mkv", false),
            "a name ending in -sample is a sample"
        );
        assert!(
            is_sample("Sample/Show.S01E01.mkv", false),
            "a file in a Sample folder is a sample"
        );
        assert!(
            !is_sample("Show.S01E01.Samples.Of.Life.mkv", false),
            "a word, not a part"
        );
        assert!(!is_sample("Show.S00E01.Sample.mkv", true), "specials never");
    }
}

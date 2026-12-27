//! An album folder's files besides its audio (D198, step 23c): which go
//! with the album to its new folder (images, a scans or artwork folder,
//! logs, cue sheets, notes) and which don't (playlists, checksum files,
//! system files and Windows Media Player's thumbnails, which name or show
//! the old files), the folder's front image, moving the ones that go,
//! and removing a folder once only files that don't go are left in it.
//! Every change on disk goes through dry run mode's checks (D178).

use std::cmp::Reverse;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_profiles::Library;

use crate::dry_run::{self, Planned, PlannedKind};
use crate::import::media_files;
use crate::import::transfer::{self, Mode};
use crate::music_artists;

const IMAGE_EXTENSIONS: [&str; 8] = ["jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff"];
/// Logs, cue sheets and notes: kept with the album.
const NOTE_EXTENSIONS: [&str; 5] = ["log", "cue", "nfo", "txt", "pdf"];
/// Playlists and checksum files name the old files.
const NAMING_EXTENSIONS: [&str; 4] = ["m3u", "m3u8", "sfv", "md5"];
const SYSTEM_FILES: [&str; 3] = ["desktop.ini", "thumbs.db", ".ds_store"];
/// Subfolders of scanned booklets and artwork, moved as they are (case
/// ignored).
const ARTWORK_FOLDERS: [&str; 2] = ["scans", "artwork"];
/// A front image's names, in the order they're taken.
const FRONT_NAMES: [&str; 3] = ["cover", "folder", "front"];

/// What becomes of a file of an album folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFate {
    /// Imported, or left as a copy.
    Audio,
    /// Goes with the album.
    Goes,
    /// Never goes, and doesn't keep its folder.
    DoesNotGo,
    /// Anything else: stays where it is, and keeps its folder.
    Stays,
}

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn stem(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

#[must_use]
pub fn is_image(name: &str) -> bool {
    IMAGE_EXTENSIONS.contains(&extension(name).as_str())
}

/// Windows Media Player's small thumbnails: `AlbumArtSmall.jpg` and
/// `AlbumArt_{GUID}_Small.jpg`.
fn is_small_thumbnail(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower == "albumartsmall.jpg"
        || (lower.starts_with("albumart_{") && lower.ends_with("}_small.jpg"))
}

/// Windows Media Player's thumbnails, small and large.
fn is_player_thumbnail(name: &str) -> bool {
    let lower = name.to_lowercase();
    is_small_thumbnail(&lower)
        || (lower.starts_with("albumart_{") && lower.ends_with("}_large.jpg"))
}

/// What becomes of the file `name` when its album moves.
#[must_use]
pub fn fate_of(name: &str) -> FileFate {
    let extension = extension(name);
    if media_files::is_audio(Path::new(name)) {
        FileFate::Audio
    } else if SYSTEM_FILES.contains(&name.to_lowercase().as_str())
        || is_player_thumbnail(name)
        || NAMING_EXTENSIONS.contains(&extension.as_str())
    {
        FileFate::DoesNotGo
    } else if is_image(name) || NOTE_EXTENSIONS.contains(&extension.as_str()) {
        FileFate::Goes
    } else {
        FileFate::Stays
    }
}

/// Whether a subfolder named `name` holds scans or artwork.
#[must_use]
pub fn is_artwork_folder(name: &str) -> bool {
    ARTWORK_FOLDERS.contains(&name.to_lowercase().as_str())
}

/// A file under an album folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedFile {
    /// Relative to the album folder.
    pub relative: PathBuf,
    /// Bytes.
    pub size: u64,
}

impl ListedFile {
    fn name(&self) -> String {
        self.relative
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Its folder under the album folder; empty for the album folder's
    /// own files.
    fn folder(&self) -> &Path {
        self.relative.parent().unwrap_or(Path::new(""))
    }
}

/// What is under an album folder, all of it, relative to it.
#[derive(Debug, Default)]
struct FolderListing {
    /// Sorted.
    files: Vec<ListedFile>,
    /// Its subfolders, at any depth.
    folders: Vec<PathBuf>,
}

/// Blocking: [`FolderListing`] of `folder`. Links are listed as files and
/// not followed.
///
/// # Errors
/// `folder`, a folder under it or an entry can't be read: what can't be
/// seen can't be counted.
fn walk(folder: &Path) -> io::Result<FolderListing> {
    let mut listing = FolderListing::default();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        for entry in fs::read_dir(folder.join(&relative))? {
            let entry = entry?;
            let path = relative.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                listing.folders.push(path.clone());
                pending.push(path);
            } else {
                listing.files.push(ListedFile {
                    // Only the front image's pick reads it.
                    size: entry.metadata().map_or(0, |metadata| metadata.len()),
                    relative: path,
                });
            }
        }
    }
    listing
        .files
        .sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(listing)
}

/// Blocking: every file under `folder`, relative to it, sorted. Links are
/// listed as files and not followed.
///
/// # Errors
/// `folder`, a folder under it or an entry can't be read.
pub fn list_folder(folder: &Path) -> io::Result<Vec<ListedFile>> {
    walk(folder).map(|listing| listing.files)
}

/// The disc folders of an album folder: the folders under `folder`
/// holding its `files` (full paths), relative, sorted.
#[must_use]
pub fn disc_folders(folder: &Path, files: &[String]) -> Vec<PathBuf> {
    let mut discs: Vec<PathBuf> = files
        .iter()
        .filter_map(|file| Path::new(file).strip_prefix(folder).ok())
        .filter_map(Path::parent)
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .collect();
    discs.sort();
    discs.dedup();
    discs
}

/// Where a file sits, for the front image's order.
fn place_rank(file: &ListedFile, disc_folders: &[PathBuf]) -> Option<usize> {
    let folder = file.folder();
    if folder.as_os_str().is_empty() {
        Some(0)
    } else if disc_folders.iter().any(|disc| disc == folder) {
        Some(1)
    } else {
        None
    }
}

/// Whether the file sits in a scans or artwork folder of the album
/// folder (or of a disc folder).
fn in_artwork_folder(file: &ListedFile) -> bool {
    file.folder()
        .components()
        .any(|component| is_artwork_folder(&component.as_os_str().to_string_lossy()))
}

/// The album folder's front image, relative: `cover.*`, `folder.*`,
/// `front.*` (in that order) in the folder, then in a disc folder; then
/// a name with `front` in it there; then a scans or artwork folder's
/// front; then the largest image anywhere. Windows Media Player's small
/// thumbnails never.
#[must_use]
pub fn front_image(files: &[ListedFile], disc_folders: &[PathBuf]) -> Option<PathBuf> {
    let images: Vec<&ListedFile> = files
        .iter()
        .filter(|file| {
            let name = file.name();
            is_image(&name) && !is_small_thumbnail(&name) && file.size > 0
        })
        .collect();
    let named = images
        .iter()
        .filter_map(|file| {
            let place = place_rank(file, disc_folders)?;
            let order = FRONT_NAMES
                .iter()
                .position(|front| *front == stem(&file.name()))?;
            Some(((place, order), *file))
        })
        .min_by_key(|(rank, _)| *rank);
    if let Some((_, file)) = named {
        return Some(file.relative.clone());
    }
    let fronted = images
        .iter()
        .filter(|file| stem(&file.name()).contains("front"))
        .filter_map(|file| place_rank(file, disc_folders).map(|place| (place, *file)))
        .min_by_key(|(place, _)| *place);
    if let Some((_, file)) = fronted {
        return Some(file.relative.clone());
    }
    let scanned = images
        .iter()
        .find(|file| in_artwork_folder(file) && stem(&file.name()).contains("front"));
    if let Some(file) = scanned {
        return Some(file.relative.clone());
    }
    images
        .iter()
        .max_by(|left, right| {
            left.size
                .cmp(&right.size)
                .then_with(|| right.relative.cmp(&left.relative))
        })
        .map(|file| file.relative.clone())
}

/// One file to move with the album, both paths relative: from the old
/// album folder, to the new one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carry {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Which of the old album folder's `files` go to the new folder, and as
/// what: the folder's own that go; a scans or artwork subfolder's as
/// they are; a disc folder's images by their names and its other files
/// with the disc folder's name before theirs (`Disc 1 - rip.log`). A
/// name `taken` in the new folder (relative paths, case ignored), or by
/// a file planned before, isn't overwritten: that file stays.
#[must_use]
pub fn carry_plan(files: &[ListedFile], disc_folders: &[PathBuf], taken: &[String]) -> Vec<Carry> {
    let mut used: Vec<String> = taken.iter().map(|name| name.to_lowercase()).collect();
    let mut plan = Vec::new();
    for file in files {
        let name = file.name();
        let fate = fate_of(&name);
        let folder = file.folder();
        let to = if folder.as_os_str().is_empty() {
            (fate == FileFate::Goes).then(|| PathBuf::from(&name))
        } else if disc_folders.iter().any(|disc| disc == folder) {
            match fate {
                FileFate::Goes if is_image(&name) => Some(PathBuf::from(&name)),
                FileFate::Goes => {
                    let disc = folder.to_string_lossy().replace('/', " - ");
                    Some(PathBuf::from(format!("{disc} - {name}")))
                }
                _ => None,
            }
        } else {
            let top = folder
                .components()
                .next()
                .map(|component| component.as_os_str().to_string_lossy().into_owned())
                .unwrap_or_default();
            (is_artwork_folder(&top) && matches!(fate, FileFate::Goes | FileFate::Stays))
                .then(|| file.relative.clone())
        };
        let Some(to) = to else {
            continue;
        };
        let key = to.to_string_lossy().to_lowercase();
        if used.contains(&key) {
            continue;
        }
        used.push(key);
        plan.push(Carry {
            from: file.relative.clone(),
            to,
        });
    }
    plan
}

/// Whether only files that don't go are left (nothing at all counts).
#[must_use]
pub fn is_spent(files: &[ListedFile]) -> bool {
    files
        .iter()
        .all(|file| fate_of(&file.name()) == FileFate::DoesNotGo)
}

/// Moves the planned files from `from` to `to`, folders made as needed;
/// in dry run mode each is planned instead. A file that can't be moved
/// is logged and stays. The number moved.
pub async fn carry_files(
    pool: &PgPool,
    subject: &str,
    from: &Path,
    to: &Path,
    plan: &[Carry],
) -> usize {
    if dry_run::active() {
        for carry in plan {
            dry_run::plan_paths(
                pool,
                Library::Music,
                PlannedKind::Import,
                subject,
                &from.join(&carry.from),
                &to.join(&carry.to),
            )
            .await;
        }
        return 0;
    }
    let moves: Vec<(PathBuf, PathBuf)> = plan
        .iter()
        .map(|carry| (from.join(&carry.from), to.join(&carry.to)))
        .collect();
    tokio::task::spawn_blocking(move || {
        let mut moved = 0;
        for (source, destination) in moves {
            let done = transfer::place(&source, &destination, Mode::Move).and_then(|temporary| {
                transfer::finish(&temporary, &destination, &source, Mode::Move)
            });
            match done {
                Ok(()) => moved += 1,
                Err(error) => tracing::warn!(
                    from = %source.display(),
                    to = %destination.display(),
                    %error,
                    "music library import: file not moved with its album"
                ),
            }
        }
        moved
    })
    .await
    .unwrap_or(0)
}

/// The folders never removed: root folders, artists' folders and what
/// holds them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeptFolders {
    pub roots: Vec<PathBuf>,
    pub artists: Vec<PathBuf>,
}

impl KeptFolders {
    /// The library's, as they are now.
    ///
    /// # Errors
    /// The database's.
    pub async fn of_library(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let roots = music_artists::all_root_paths(pool)
            .await?
            .iter()
            .map(|root| PathBuf::from(crate::disk::clean_path(root)))
            .collect();
        let artists = music_artists::artist_paths(pool)
            .await?
            .into_iter()
            .map(|(_, path)| PathBuf::from(path))
            .collect();
        Ok(Self { roots, artists })
    }

    /// Inside a root folder, and neither a root folder, an artist's
    /// folder, nor above one.
    #[must_use]
    pub fn may_remove(&self, folder: &Path) -> bool {
        let inside_root = self
            .roots
            .iter()
            .any(|root| folder != root && folder.starts_with(root));
        let holds_kept = self
            .roots
            .iter()
            .chain(&self.artists)
            .any(|kept| kept.starts_with(folder));
        inside_root && !holds_kept
    }
}

/// Blocking: removes the files of `listing` (taken of `folder`), then its
/// folders deepest first, then `folder`, each folder only while empty: a
/// file that came after the listing keeps its folder, and fails the
/// removal. Something already gone is passed over. Nothing is followed:
/// a link goes as itself.
///
/// # Errors
/// A file or a folder that can't be removed, or a folder no longer empty.
fn remove_listed(folder: &Path, listing: FolderListing) -> io::Result<()> {
    let passed_gone = |done: io::Result<()>| match done {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    };
    for file in &listing.files {
        passed_gone(fs::remove_file(folder.join(&file.relative)))?;
    }
    let mut folders = listing.folders;
    folders.sort_by_key(|inner| Reverse(inner.components().count()));
    for inner in folders {
        passed_gone(fs::remove_dir(folder.join(inner)))?;
    }
    passed_gone(fs::remove_dir(folder))
}

/// Removes `start` with what was listed in it when only files that don't
/// go are left, then its parents the same way, up to a folder that holds
/// anything else, can't be read whole, or is kept
/// ([`KeptFolders::may_remove`]). Only the files listed go, file by file,
/// and each folder only once empty, so nothing that came meanwhile is
/// lost; nothing goes to the recycle bin. A folder already gone is passed
/// over. In dry run mode the first removal is planned instead. The
/// folders removed.
pub async fn remove_if_spent(pool: &PgPool, start: &Path, kept: &KeptFolders) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    let mut folder = start.to_path_buf();
    while kept.may_remove(&folder) {
        let listed = {
            let folder = folder.clone();
            tokio::task::spawn_blocking(move || folder.is_dir().then(|| walk(&folder))).await
        };
        let Ok(listed) = listed else {
            break;
        };
        if let Some(listing) = listed {
            let listing = match listing {
                Ok(listing) => listing,
                Err(error) => {
                    tracing::warn!(folder = %folder.display(), %error, "music library import: folder not removed, it can't be read whole");
                    break;
                }
            };
            if !is_spent(&listing.files) {
                break;
            }
            let source = folder.to_string_lossy().into_owned();
            let planned = Planned {
                library: Some(Library::Music),
                kind: PlannedKind::DeleteFolder,
                subject: "Library Import",
                source: &source,
                target: "",
            };
            if dry_run::instead(pool, &planned).await {
                break;
            }
            let gone = {
                let folder = folder.clone();
                tokio::task::spawn_blocking(move || {
                    dry_run::writes_allowed().and_then(|()| remove_listed(&folder, listing))
                })
                .await
                .unwrap_or_else(|error| Err(io::Error::other(error)))
            };
            if let Err(error) = gone {
                tracing::warn!(folder = %folder.display(), %error, "music library import: folder not removed");
                break;
            }
            tracing::info!(folder = %folder.display(), "music library import: emptied folder removed");
            removed.push(folder.clone());
        }
        let Some(parent) = folder.parent() else {
            break;
        };
        folder = parent.to_path_buf();
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(relative: &str, size: u64) -> ListedFile {
        ListedFile {
            relative: PathBuf::from(relative),
            size,
        }
    }

    #[test]
    fn files_go_with_the_album_or_stay() {
        let cases = [
            ("01 - Overture.flac", FileFate::Audio),
            ("cover.JPG", FileFate::Goes),
            ("folder.png", FileFate::Goes),
            ("rip.log", FileFate::Goes),
            ("album.cue", FileFate::Goes),
            ("info.nfo", FileFate::Goes),
            ("notes.txt", FileFate::Goes),
            ("booklet.pdf", FileFate::Goes),
            ("album.m3u", FileFate::DoesNotGo),
            ("album.m3u8", FileFate::DoesNotGo),
            ("album.sfv", FileFate::DoesNotGo),
            ("album.md5", FileFate::DoesNotGo),
            ("desktop.ini", FileFate::DoesNotGo),
            ("Thumbs.db", FileFate::DoesNotGo),
            (".DS_Store", FileFate::DoesNotGo),
            ("AlbumArtSmall.jpg", FileFate::DoesNotGo),
            (
                "AlbumArt_{9F5A0E83-1C2B-4D3E-8F70-0123456789AB}_Small.jpg",
                FileFate::DoesNotGo,
            ),
            (
                "AlbumArt_{9F5A0E83-1C2B-4D3E-8F70-0123456789AB}_Large.jpg",
                FileFate::DoesNotGo,
            ),
            ("setup.exe", FileFate::Stays),
            ("video.mkv", FileFate::Stays),
        ];
        for (name, fate) in cases {
            assert_eq!(fate_of(name), fate, "{name}");
        }
    }

    #[test]
    fn the_front_image_is_named_then_fronted_then_scanned_then_largest() {
        let discs = [PathBuf::from("Disc 1")];
        let pick = |files: &[ListedFile]| front_image(files, &discs);
        let all = [
            listed("AlbumArtSmall.jpg", 900),
            listed("Disc 1/cover.jpg", 50),
            listed("front.jpg", 40),
            listed("folder.jpg", 30),
            listed("Scans/Front.png", 80),
            listed("back.jpg", 100),
        ];
        assert_eq!(
            pick(&all),
            Some(PathBuf::from("folder.jpg")),
            "folder.* before front.*, the folder's own before a disc's"
        );
        assert_eq!(
            pick(&all[1..2]),
            Some(PathBuf::from("Disc 1/cover.jpg")),
            "a disc folder's cover"
        );
        let fronted = [
            listed("Album - Front Cover.jpg", 10),
            listed("back.jpg", 90),
        ];
        assert_eq!(
            pick(&fronted),
            Some(PathBuf::from("Album - Front Cover.jpg"))
        );
        let scanned = [listed("Scans/front.jpg", 10), listed("Scans/back.jpg", 90)];
        assert_eq!(pick(&scanned), Some(PathBuf::from("Scans/front.jpg")));
        let others = [
            listed("AlbumArt_{X}_Small.jpg", 5000),
            listed("a.jpg", 10),
            listed("Artwork/b.jpg", 90),
        ];
        assert_eq!(
            pick(&others),
            Some(PathBuf::from("Artwork/b.jpg")),
            "the largest, never a small thumbnail"
        );
        assert_eq!(pick(&[listed("rip.log", 10)]), None, "no image");
    }

    #[test]
    fn extras_are_planned_by_where_they_are() {
        let discs = [PathBuf::from("Disc 1"), PathBuf::from("Disc 2")];
        let files = [
            listed("01.flac", 1),
            listed("cover.jpg", 1),
            listed("rip.log", 1),
            listed("album.m3u", 1),
            listed("Thumbs.db", 1),
            listed("setup.exe", 1),
            listed("Disc 1/disc.jpg", 1),
            listed("Disc 1/rip.log", 1),
            listed("Disc 2/cover.jpg", 1),
            listed("Disc 2/rip.log", 1),
            listed("Scans/back.jpg", 1),
            listed("Scans/sub/inlay.tif", 1),
            listed("Scans/Thumbs.db", 1),
            listed("Other/notes.txt", 1),
        ];
        let plan = carry_plan(&files, &discs, &["COVER.jpg".to_owned()]);
        let moves: Vec<(&str, &str)> = plan
            .iter()
            .map(|carry| (carry.from.to_str().unwrap(), carry.to.to_str().unwrap()))
            .collect();
        assert_eq!(
            moves,
            [
                ("rip.log", "rip.log"),
                ("Disc 1/disc.jpg", "disc.jpg"),
                ("Disc 1/rip.log", "Disc 1 - rip.log"),
                ("Disc 2/rip.log", "Disc 2 - rip.log"),
                ("Scans/back.jpg", "Scans/back.jpg"),
                ("Scans/sub/inlay.tif", "Scans/sub/inlay.tif"),
            ],
            "a taken name stays, as do files that don't go and unknown folders"
        );
    }

    #[test]
    fn a_folder_is_spent_with_only_files_that_dont_go() {
        assert!(is_spent(&[]), "an empty folder");
        assert!(
            is_spent(&[listed("a.m3u", 1), listed("Disc 1/Thumbs.db", 1)]),
            "a folder of only a playlist and Thumbs.db is spent"
        );
        assert!(
            !is_spent(&[listed("a.m3u", 1), listed("01.opus", 1)]),
            "a copy"
        );
        assert!(!is_spent(&[listed("setup.exe", 1)]), "an unknown file");
        assert!(!is_spent(&[listed("cover.jpg", 1)]), "an image not moved");
    }

    #[test]
    fn roots_and_artist_folders_are_never_removed() {
        let kept = KeptFolders {
            roots: vec![PathBuf::from("/music")],
            artists: vec![PathBuf::from("/music/Band")],
        };
        assert!(
            kept.may_remove(Path::new("/music/Some Album")),
            "an album folder in the root"
        );
        assert!(
            kept.may_remove(Path::new("/music/Band/Old Rip")),
            "inside an artist's"
        );
        assert!(!kept.may_remove(Path::new("/music")), "the root");
        assert!(!kept.may_remove(Path::new("/music/Band")), "an artist's");
        assert!(
            !kept.may_remove(Path::new("/elsewhere/x")),
            "outside any root"
        );
        let nested = KeptFolders {
            roots: vec![PathBuf::from("/music")],
            artists: vec![PathBuf::from("/music/Container/Band")],
        };
        assert!(
            !nested.may_remove(Path::new("/music/Container")),
            "above an artist's"
        );
    }

    fn unused_pool() -> PgPool {
        // Never reached: dry run mode is off, so nothing is planned.
        denkeeper_db::sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://127.0.0.1:1/unused")
            .unwrap()
    }

    #[tokio::test]
    async fn a_spent_folder_goes_folder_by_folder() {
        let music = tempfile::tempdir().unwrap();
        let album = music.path().join("Band/Old Rip");
        fs::create_dir_all(album.join("Disc 1/Empty")).unwrap();
        fs::write(album.join("album.m3u"), b"01.flac").unwrap();
        fs::write(album.join("Disc 1/Thumbs.db"), b"x").unwrap();
        let kept = KeptFolders {
            roots: vec![music.path().to_path_buf()],
            artists: Vec::new(),
        };
        let removed = remove_if_spent(&unused_pool(), &album, &kept).await;
        assert_eq!(
            removed,
            [album.clone(), music.path().join("Band")],
            "the album folder goes, then its emptied parent, never the root"
        );
        assert!(music.path().is_dir(), "the root folder stays");
    }

    #[tokio::test]
    async fn a_folder_that_cant_be_read_whole_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let music = tempfile::tempdir().unwrap();
        let album = music.path().join("Old Rip");
        fs::create_dir_all(&album).unwrap();
        // Playlists around a folder that can't be listed: whatever order
        // a removal of the whole folder took, it would reach some first.
        let locked = album.join("Disc 2");
        for number in 0..20 {
            if number == 10 {
                fs::create_dir(&locked).unwrap();
                fs::write(locked.join("01 Track.flac"), b"audio").unwrap();
            }
            fs::write(album.join(format!("{number:02}.m3u")), b"x").unwrap();
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o300)).unwrap();
        let blocked = fs::read_dir(&locked).is_err();
        let kept = KeptFolders {
            roots: vec![music.path().to_path_buf()],
            artists: Vec::new(),
        };
        let removed = remove_if_spent(&unused_pool(), &album, &kept).await;
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            blocked,
            "the test needs file permissions to apply: run it as a user without CAP_DAC_OVERRIDE"
        );
        assert!(removed.is_empty(), "nothing removed: {removed:?}");
        for number in 0..20 {
            assert!(
                album.join(format!("{number:02}.m3u")).is_file(),
                "{number:02}.m3u stays"
            );
        }
        assert!(
            locked.join("01 Track.flac").is_file(),
            "the track in the unreadable folder stays"
        );
    }

    #[test]
    fn a_listing_with_a_part_out_of_reach_fails() {
        use std::os::unix::fs::PermissionsExt;
        let music = tempfile::tempdir().unwrap();
        let locked = music.path().join("Old Rip/Disc 2");
        fs::create_dir_all(&locked).unwrap();
        fs::write(music.path().join("Old Rip/album.m3u"), b"x").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o300)).unwrap();
        let blocked = fs::read_dir(&locked).is_err();
        let listed = list_folder(&music.path().join("Old Rip"));
        let gone = list_folder(&music.path().join("Gone"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            blocked,
            "the test needs file permissions to apply: run it as a user without CAP_DAC_OVERRIDE"
        );
        assert!(
            listed.is_err(),
            "a folder with a part that can't be read isn't listed: {listed:?}"
        );
        assert!(gone.is_err(), "a folder that isn't there: {gone:?}");
    }

    #[test]
    fn only_what_was_listed_is_removed() {
        let music = tempfile::tempdir().unwrap();
        let album = music.path().join("Old Rip");
        fs::create_dir_all(album.join("Disc 1")).unwrap();
        fs::write(album.join("album.m3u"), b"x").unwrap();
        let listing = walk(&album).unwrap();
        // A file arriving after the listing.
        fs::write(album.join("Disc 1/01 New.flac"), b"audio").unwrap();
        let removed = remove_listed(&album, listing);
        assert!(removed.is_err(), "the folder isn't empty: {removed:?}");
        assert!(
            album.join("Disc 1/01 New.flac").is_file(),
            "the file that came after the listing stays"
        );
        assert!(
            !album.join("album.m3u").exists(),
            "the listed file is removed"
        );
    }

    #[test]
    fn disc_folders_are_where_the_files_are() {
        let files = [
            "/music/Album/Disc 2/01.flac".to_owned(),
            "/music/Album/Disc 1/01.flac".to_owned(),
            "/music/Album/Disc 1/02.flac".to_owned(),
            "/music/Album/bonus.flac".to_owned(),
        ];
        assert_eq!(
            disc_folders(Path::new("/music/Album"), &files),
            [PathBuf::from("Disc 1"), PathBuf::from("Disc 2")]
        );
    }
}

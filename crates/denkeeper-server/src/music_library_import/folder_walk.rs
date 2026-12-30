//! The albums in a music root folder (D198, step 23), as they are on
//! disk. A folder with audio files in it is an album folder; one without
//! whose audio-holding folders all name a disc (`Disc 1`, `CD2`) is one
//! album with those discs; any other folder without audio files is a
//! container whose folders are looked at in turn (a folder with audio
//! files and album folders is both). In a container, folders whose names
//! match once their disc marker is off (`Sky Fort 3 (Disc 1)`, `Sky Fort 3
//! (Disc 2)`) are one album. Hidden folders are skipped, and files the
//! library already has left out. Each album's files are then grouped as
//! an import groups them, and a group holding the same tracks in two
//! formats split into one group per format. A folder that can't be read
//! whole is passed over and named, so the albums listed under it aren't
//! taken for gone; a link pointing nowhere is no such folder. Blocking:
//! run on the blocking pool.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use denkeeper_db::music::FoundFolderAlbum;
use denkeeper_matching::music_distance::LocalTrack;
use denkeeper_matching::music_filename::aggregate_filename_info;
use denkeeper_matching::music_grouping::{group_tracks, is_various_artists};

use crate::import::media_files;
use crate::music_import::audio_tag::{file_track_info, read_audio_tag};
use crate::music_import::identification::country_name;
use crate::music_library_import::folder_names::{self, VARIOUS_ARTISTS};

/// Folders never looked in (case ignored), besides hidden ones: a
/// Synology's thumbnails, a library's extras.
const SKIPPED_FOLDERS: [&str; 3] = ["@eadir", "#recycle", "extrafanart"];

/// An album the walk found, before its files are grouped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumUnit {
    /// The album folder's full path; for discs in sibling folders, the
    /// first disc's.
    pub folder: String,
    /// As shown: relative to the root folder (sibling discs without
    /// their marker).
    pub name: String,
    /// The name its title, artist and year are read from when the tags
    /// don't say.
    pub title_name: String,
    /// The name of the folder it sits in, unless that's the root folder.
    pub container: Option<String>,
    /// Its audio files the library doesn't have, full paths, disc by
    /// disc.
    pub files: Vec<String>,
}

/// One group of an album's files.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumGroup {
    pub tracks: Vec<LocalTrack>,
    /// The extension (`flac`) when the group is one format's copy of
    /// tracks the folder holds twice.
    pub format: Option<String>,
}

/// What a group's tags say of its album.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupTags {
    pub album: Option<String>,
    /// Various Artists when the files' artists differ widely.
    pub artist: Option<String>,
    pub year: Option<i32>,
    /// MusicBrainz Album Ids (releases', as Picard writes them), most
    /// files' first.
    pub release_ids: Vec<String>,
    /// MusicBrainz Release Group Ids, most files' first.
    pub release_group_ids: Vec<String>,
}

/// A folder's entries the walk reads.
struct Listing {
    audio: Vec<PathBuf>,
    /// By name.
    folders: Vec<(String, PathBuf)>,
    /// Entries that couldn't be looked at (not a link pointing nowhere):
    /// what they are isn't known, so they may be folders of albums.
    unreadable: Vec<PathBuf>,
}

/// The album units [`album_units`] found, and the folders it couldn't
/// read whole.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WalkedUnits {
    pub units: Vec<AlbumUnit>,
    /// Full paths: folders that couldn't be listed or looked at, and
    /// entries that couldn't be. What was at or under them is unknown.
    pub unreadable: Vec<String>,
}

/// The album groups [`walk_root`] found, and the folders it couldn't
/// read whole.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RootWalk {
    pub found: Vec<FoundFolderAlbum>,
    /// As [`WalkedUnits::unreadable`].
    pub unreadable: Vec<String>,
}

/// A subfolder, listed.
struct Child {
    name: String,
    path: PathBuf,
    listing: Listing,
}

fn list(folder: &Path) -> io::Result<Listing> {
    let mut audio = Vec::new();
    let mut folders = Vec::new();
    let mut unreadable = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        // Links are read as what they point at; one pointing nowhere is
        // passed over. Anything else that can't be looked at is named.
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "music library import: entry unreadable");
                unreadable.push(path);
                continue;
            }
        };
        if metadata.is_dir() {
            if !SKIPPED_FOLDERS
                .iter()
                .any(|skipped| skipped.eq_ignore_ascii_case(&name))
            {
                folders.push((name, path));
            }
        } else if metadata.is_file() && media_files::is_audio(&path) {
            audio.push(path);
        }
    }
    audio.sort();
    folders.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(Listing {
        audio,
        folders,
        unreadable,
    })
}

struct Walker<'a> {
    root: PathBuf,
    in_library: &'a HashSet<String>,
    /// Folders walked, by device and inode: a link back up is walked once.
    walked: HashSet<(u64, u64)>,
    units: Vec<AlbumUnit>,
    /// Folders and entries that couldn't be read.
    unreadable: Vec<PathBuf>,
}

impl Walker<'_> {
    /// Whether `path` wasn't walked yet. One that can't be looked at any
    /// more is named unreadable (one gone since it was listed isn't).
    fn first_visit(&mut self, path: &Path) -> bool {
        match fs::metadata(path) {
            Ok(metadata) => self.walked.insert((metadata.dev(), metadata.ino())),
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(folder = %path.display(), %error, "music library import: folder unreadable");
                    self.unreadable.push(path.to_path_buf());
                }
                false
            }
        }
    }

    /// `path` relative to the root folder, `/`-separated; the root
    /// folder's own name for itself.
    fn relative(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(relative) if !relative.as_os_str().is_empty() => {
                relative.to_string_lossy().into_owned()
            }
            _ => base_name(&self.root),
        }
    }

    /// The name of the folder `path` is in, unless that's the root.
    fn container_of(&self, path: &Path) -> Option<String> {
        let parent = path.parent()?;
        (path != self.root && parent != self.root).then(|| base_name(parent))
    }

    fn list_children(&mut self, folders: Vec<(String, PathBuf)>) -> Vec<Child> {
        let mut children = Vec::new();
        for (name, path) in folders {
            if !self.first_visit(&path) {
                continue;
            }
            match list(&path) {
                Ok(mut listing) => {
                    self.unreadable.append(&mut listing.unreadable);
                    children.push(Child {
                        name,
                        path,
                        listing,
                    });
                }
                Err(error) => {
                    tracing::warn!(folder = %path.display(), %error, "music library import: folder unreadable");
                    if error.kind() != io::ErrorKind::NotFound {
                        self.unreadable.push(path);
                    }
                }
            }
        }
        children
    }

    fn push_unit(
        &mut self,
        folder: &Path,
        name: String,
        title_name: String,
        container: Option<String>,
        files: &[PathBuf],
    ) {
        let files: Vec<String> = files
            .iter()
            .filter_map(|file| {
                let text = file.to_str();
                if text.is_none() {
                    tracing::warn!(file = %file.display(), "music library import: a file name that isn't UTF-8 is left out");
                }
                text.map(str::to_owned)
            })
            .filter(|file| !self.in_library.contains(file))
            .collect();
        let Some(folder) = folder.to_str() else {
            return;
        };
        if files.is_empty() {
            return;
        }
        self.units.push(AlbumUnit {
            folder: folder.to_owned(),
            name,
            title_name,
            container,
            files,
        });
    }

    /// A folder, listed: an album, an album of discs, or a container.
    fn walk(&mut self, folder: &Path, listing: Listing) {
        if !listing.audio.is_empty() {
            let name = self.relative(folder);
            let container = self.container_of(folder);
            self.push_unit(folder, name, base_name(folder), container, &listing.audio);
            let children = self.list_children(listing.folders);
            self.walk_listed(folder, children);
            return;
        }
        let children = self.list_children(listing.folders);
        let holding: Vec<&Child> = children
            .iter()
            .filter(|child| !child.listing.audio.is_empty())
            .collect();
        let all_discs = !holding.is_empty()
            && holding
                .iter()
                .all(|child| folder_names::disc_marker(&child.name).is_some());
        if !all_discs {
            self.walk_listed(folder, children);
            return;
        }
        let files = disc_files(&holding);
        let name = self.relative(folder);
        let container = self.container_of(folder);
        self.push_unit(folder, name, base_name(folder), container, &files);
        for child in children {
            if child.listing.audio.is_empty() {
                self.walk(&child.path, child.listing);
            } else {
                let grandchildren = self.list_children(child.listing.folders);
                self.walk_listed(&child.path, grandchildren);
            }
        }
    }

    /// A folder's subfolders, listed: sibling discs of one album joined,
    /// the others walked.
    fn walk_listed(&mut self, parent: &Path, children: Vec<Child>) {
        let key = |child: &Child| {
            (!child.listing.audio.is_empty() && folder_names::disc_marker(&child.name).is_some())
                .then(|| folder_names::without_disc_marker(&child.name).to_lowercase())
        };
        let keys: Vec<Option<String>> = children.iter().map(key).collect();
        let joined = |at: usize| {
            keys[at].as_deref().is_some_and(|mine| {
                keys.iter()
                    .filter(|key| key.as_deref() == Some(mine))
                    .count()
                    > 1
            })
        };
        let mut done: HashSet<String> = HashSet::new();
        for (at, child) in children.iter().enumerate() {
            let Some(mine) = keys[at].as_deref().filter(|_| joined(at)) else {
                continue;
            };
            if !done.insert(mine.to_owned()) {
                continue;
            }
            let discs: Vec<&Child> = children
                .iter()
                .zip(&keys)
                .filter(|(_, key)| key.as_deref() == Some(mine))
                .map(|(child, _)| child)
                .collect();
            let files = disc_files(&discs);
            let stripped = folder_names::without_disc_marker(&child.name);
            let first = discs
                .first()
                .map_or(child.path.as_path(), |disc| disc.path.as_path());
            if stripped.is_empty() {
                let name = self.relative(parent);
                let container = self.container_of(parent);
                self.push_unit(first, name, base_name(parent), container, &files);
            } else {
                let parent_name = self.relative(parent);
                let name = if parent == self.root {
                    stripped.clone()
                } else {
                    format!("{parent_name}/{stripped}")
                };
                let container = self.container_of(first);
                self.push_unit(first, name, stripped, container, &files);
            }
        }
        for (at, child) in children.into_iter().enumerate() {
            if keys[at].is_some() && joined(at) {
                let grandchildren = self.list_children(child.listing.folders);
                self.walk_listed(&child.path, grandchildren);
            } else {
                self.walk(&child.path, child.listing);
            }
        }
    }
}

/// The discs' audio files, disc by disc (by number, then name).
fn disc_files(discs: &[&Child]) -> Vec<PathBuf> {
    let mut ordered: Vec<&&Child> = discs.iter().collect();
    ordered.sort_by_key(|child| {
        (
            folder_names::disc_marker(&child.name).map_or(0, |marker| marker.number),
            child.name.clone(),
        )
    });
    ordered
        .into_iter()
        .flat_map(|child| child.listing.audio.iter().cloned())
        .collect()
}

fn base_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.to_string_lossy().into_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The albums under `root`, by the rules above, without the files
/// `in_library` (full paths) holds; an album left without files isn't
/// listed. Blocking.
///
/// # Errors
/// `root` can't be read; a folder under it that can't is passed over and
/// named in [`WalkedUnits::unreadable`].
pub fn album_units(root: &Path, in_library: &HashSet<String>) -> io::Result<WalkedUnits> {
    let mut listing = list(root)?;
    let mut walker = Walker {
        root: root.to_path_buf(),
        in_library,
        walked: HashSet::new(),
        units: Vec::new(),
        unreadable: std::mem::take(&mut listing.unreadable),
    };
    walker.first_visit(root);
    walker.walk(root, listing);
    let mut unreadable: Vec<String> = walker
        .unreadable
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    unreadable.sort();
    unreadable.dedup();
    Ok(WalkedUnits {
        units: walker.units,
        unreadable,
    })
}

/// The file's extension, lowercase; empty without one.
fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// The files' tags as identification reads them; files whose tags can't
/// be read with none. Blocking.
#[must_use]
pub fn read_tracks(files: &[String]) -> Vec<LocalTrack> {
    files
        .iter()
        .map(|path| LocalTrack {
            path: path.clone(),
            info: file_track_info(&read_audio_tag(Path::new(path)), country_name),
            acoust_id_results: None,
        })
        .collect()
}

/// An album's tracks grouped as an import groups them (Lidarr's
/// `GroupTracks`, the album's folders taken as one so its discs stay
/// together, then its filename augmenters), each group holding the same
/// tracks in two formats split by format.
#[must_use]
pub fn album_groups(folder: &str, tracks: Vec<LocalTrack>) -> Vec<AlbumGroup> {
    // Grouping by folder would part discs in folders `GroupTracks`
    // doesn't take for discs (`Disc II`): every file is put in the
    // album's folder, by its index, for grouping only.
    let flat: Vec<LocalTrack> = tracks
        .iter()
        .enumerate()
        .map(|(index, track)| LocalTrack {
            path: format!("{folder}/{index}"),
            ..track.clone()
        })
        .collect();
    let mut groups = Vec::new();
    for flat_group in group_tracks(flat) {
        let mut group: Vec<LocalTrack> = flat_group
            .iter()
            .filter_map(|track| track.path.rsplit('/').next()?.parse::<usize>().ok())
            .filter_map(|index| tracks.get(index).cloned())
            .collect();
        aggregate_filename_info(&mut group);
        groups.extend(split_copies(group));
    }
    groups
}

/// The same track, as two copies of it are: the same disc and track
/// number, or the same title.
fn same_track(one: &LocalTrack, other: &LocalTrack) -> bool {
    let number = |track: &LocalTrack| track.info.track_numbers.first().copied().unwrap_or(0);
    let disc = |track: &LocalTrack| track.info.disc_number.max(1);
    let title = |track: &LocalTrack| {
        track
            .info
            .title
            .as_deref()
            .map(|title| title.trim().to_lowercase())
            .filter(|title| !title.is_empty())
    };
    (number(one) > 0 && number(one) == number(other) && disc(one) == disc(other))
        || title(one).is_some_and(|mine| title(other) == Some(mine))
}

/// A group with tracks in two formats that hold the same tracks, split
/// into one group per format (in the order the formats come); any other
/// group as it is.
fn split_copies(group: Vec<LocalTrack>) -> Vec<AlbumGroup> {
    let mut formats: Vec<(String, Vec<LocalTrack>)> = Vec::new();
    for track in &group {
        let format = extension(&track.path);
        match formats.iter_mut().find(|(known, _)| *known == format) {
            Some((_, tracks)) => tracks.push(track.clone()),
            None => formats.push((format, vec![track.clone()])),
        }
    }
    let twice = formats.iter().enumerate().any(|(at, (_, tracks))| {
        formats[at + 1..].iter().any(|(_, others)| {
            tracks
                .iter()
                .any(|track| others.iter().any(|other| same_track(track, other)))
        })
    });
    if !twice {
        return vec![AlbumGroup {
            tracks: group,
            format: None,
        }];
    }
    formats
        .into_iter()
        .map(|(format, tracks)| AlbumGroup {
            tracks,
            format: Some(format),
        })
        .collect()
}

/// The value most of `values` give (case ignored, the first spelling
/// kept), blanks aside; ties to the first seen.
fn plurality<'a>(values: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for value in values.map(str::trim).filter(|value| !value.is_empty()) {
        match counts
            .iter_mut()
            .find(|(seen, _)| seen.to_lowercase() == value.to_lowercase())
        {
            Some((_, count)) => *count += 1,
            None => counts.push((value.to_owned(), 1)),
        }
    }
    let best = counts.iter().map(|(_, count)| *count).max()?;
    counts
        .into_iter()
        .find(|(_, count)| *count == best)
        .map(|(value, _)| value)
}

/// What the group's tags say: the album, album artist (else artist) and
/// year most files give, Various Artists when the files' artists differ
/// widely (Lidarr's `IsVariousArtists`), the MusicBrainz ids most give
/// first.
#[must_use]
pub fn group_tags(tracks: &[LocalTrack]) -> GroupTags {
    let infos = || tracks.iter().map(|track| &track.info);
    let named = infos().any(|info| {
        info.artist_title
            .as_deref()
            .is_some_and(|artist| !artist.trim().is_empty())
    });
    let artist = if named && is_various_artists(tracks) {
        Some(VARIOUS_ARTISTS.to_owned())
    } else {
        plurality(infos().filter_map(|info| info.artist_title.as_deref()))
    };
    let years: Vec<String> = infos()
        .filter(|info| info.year > 0)
        .map(|info| info.year.to_string())
        .collect();
    GroupTags {
        album: plurality(infos().filter_map(|info| info.album_title.as_deref())),
        artist,
        year: plurality(years.iter().map(String::as_str)).and_then(|year| year.parse::<i32>().ok()),
        release_ids: ids_by_count(infos().filter_map(|info| info.release_mb_id.as_deref())),
        release_group_ids: ids_by_count(infos().filter_map(|info| info.album_mb_id.as_deref())),
    }
}

/// The MusicBrainz ids in `values` (Picard writes several apart, `id1;
/// id2`), lowercase, the most common first.
fn ids_by_count<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for value in values {
        let Some(id) = value
            .split([';', '/', ',', ' '])
            .map(str::trim)
            .find(|part| is_mbid(part))
            .map(str::to_lowercase)
        else {
            continue;
        };
        match counts.iter_mut().find(|(seen, _)| *seen == id) {
            Some((_, count)) => *count += 1,
            None => counts.push((id, 1)),
        }
    }
    // Stable: ties keep the order first seen.
    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    counts.into_iter().map(|(id, _)| id).collect()
}

/// A UUID's 8-4-4-4-12 hex digits.
#[must_use]
pub fn is_mbid(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(part, len)| part.len() == len && part.chars().all(|c| c.is_ascii_hexdigit()))
}

/// The rows for an album's groups: `group_key` empty for an album of
/// one group, else the group's album tag and format (made unique within
/// the folder); each group's album, artist and year from its tags, else
/// from the folders' names.
#[must_use]
pub fn found_albums(unit: &AlbumUnit, groups: Vec<AlbumGroup>) -> Vec<FoundFolderAlbum> {
    let named = folder_names::parse_folder_name(&unit.title_name, unit.container.as_deref());
    let single = groups.len() == 1;
    let mut keys: Vec<String> = Vec::new();
    let mut found = Vec::new();
    for group in groups {
        if group.tracks.is_empty() {
            continue;
        }
        let tags = group_tags(&group.tracks);
        let mut key = String::new();
        if !single {
            let base = format!(
                "{}|{}",
                tags.album.as_deref().unwrap_or_default().to_lowercase(),
                group.format.as_deref().unwrap_or_default()
            );
            key.clone_from(&base);
            let mut count = 2;
            while keys.contains(&key) {
                key = format!("{base}#{count}");
                count += 1;
            }
        }
        keys.push(key.clone());
        found.push(FoundFolderAlbum {
            folder: unit.folder.clone(),
            name: unit.name.clone(),
            group_key: key,
            files: group
                .tracks
                .iter()
                .map(|track| track.path.clone())
                .collect(),
            tag_album: tags.album.or_else(|| Some(named.album.clone())),
            tag_artist: tags.artist.or_else(|| named.artist.clone()),
            tag_year: tags.year.or(named.year),
        });
    }
    found
}

/// Every album group under `root` (see [`album_units`]), its files'
/// tags read, and the folders that couldn't be read. Blocking: a large
/// root folder takes a while.
///
/// # Errors
/// `root` can't be read.
pub fn walk_root(root: &Path, in_library: &HashSet<String>) -> io::Result<RootWalk> {
    let walked = album_units(root, in_library)?;
    let mut found = Vec::new();
    for unit in walked.units {
        let tracks = read_tracks(&unit.files);
        let groups = album_groups(&unit.folder, tracks);
        found.extend(found_albums(&unit, groups));
    }
    Ok(RootWalk {
        found,
        unreadable: walked.unreadable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_matching::music_distance::FileTrackInfo;

    fn touch(root: &Path, relative: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("a parent")).expect("the folder is made");
        fs::write(&path, b"").expect("the file is written");
    }

    fn track(path: &str, number: i32, title: &str) -> LocalTrack {
        LocalTrack {
            path: path.to_owned(),
            info: FileTrackInfo {
                title: Some(title.to_owned()),
                track_numbers: vec![number],
                disc_number: 1,
                ..FileTrackInfo::default()
            },
            acoust_id_results: None,
        }
    }

    /// A folder that can't be read is named, so its albums aren't taken
    /// for gone; a link pointing nowhere is passed over without a word.
    #[test]
    fn unreadable_folders_are_named_and_dangling_links_are_not() {
        use std::os::unix::fs::PermissionsExt;
        let disk = tempfile::tempdir().expect("a temporary folder");
        let root = disk.path();
        touch(root, "Readable/01.flac");
        touch(root, "Locked/Album/01.flac");
        std::os::unix::fs::symlink(root.join("nowhere"), root.join("Dangling"))
            .expect("the link is made");
        let locked = root.join("Locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))
            .expect("the folder is locked");
        let readable_anyway = fs::read_dir(&locked).is_ok();
        let walked = album_units(root, &HashSet::new()).expect("the walk");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755))
            .expect("the folder is unlocked");
        if readable_anyway {
            eprintln!("skipped: running with rights that read a folder of mode 000");
            return;
        }
        let names: Vec<&str> = walked.units.iter().map(|unit| unit.name.as_str()).collect();
        assert_eq!(names, ["Readable"], "only the readable album is found");
        assert_eq!(
            walked.unreadable,
            [locked.to_string_lossy().into_owned()],
            "the locked folder is named, the dangling link isn't"
        );
    }

    /// A tree shaped like a real collection: albums in a container, an
    /// album of `Disc I` and `Disc II` folders, discs as sibling folders,
    /// a folder with audio files and an album folder, a folder holding
    /// its album twice, a hidden folder, and files the library has.
    #[test]
    fn the_walk_finds_albums_as_they_are() {
        let disk = tempfile::tempdir().expect("a temporary folder");
        let root = disk.path();
        for file in [
            "Container A/Album One/01 - One.flac",
            "Container A/Album One/02 - Two.flac",
            "Container A/Album Two (2010)/01.mp3",
            "Container A/Album Two (2010)/cover.jpg",
            "Two Discs/Disc I/01.flac",
            "Two Discs/Disc II/01.flac",
            "Two Discs/Scans/front.jpg",
            "Games/Sky Fort 3 (Disc 2) (2007) [v0]/01.mp3",
            "Games/Sky Fort 3 (Disc 1) (2007) [v0]/01.mp3",
            "Games/Other Game/01.wma",
            "Both/01.flac",
            "Both/Inner Album/01.flac",
            "Copies/01 - One.flac",
            "Copies/02 - Two.flac",
            "Copies/01 - One.opus",
            "Copies/02 - Two.opus",
            ".SyncTrash/Old/01.flac",
            "Owned/01.flac",
            "Half Owned/01.flac",
            "Half Owned/02.flac",
        ] {
            touch(root, file);
        }
        let at = |relative: &str| root.join(relative).to_str().expect("UTF-8").to_owned();
        let in_library = HashSet::from([at("Owned/01.flac"), at("Half Owned/01.flac")]);
        let mut units = album_units(root, &in_library).expect("the walk").units;
        units.sort_by(|a, b| a.name.cmp(&b.name));
        let listed: Vec<(&str, usize)> = units
            .iter()
            .map(|unit| (unit.name.as_str(), unit.files.len()))
            .collect();
        assert_eq!(
            listed,
            [
                ("Both", 1),
                ("Both/Inner Album", 1),
                ("Container A/Album One", 2),
                ("Container A/Album Two (2010)", 1),
                ("Copies", 4),
                ("Games/Other Game", 1),
                ("Games/Sky Fort 3 (2007) [v0]", 2),
                ("Half Owned", 1),
                ("Two Discs", 2),
            ],
            "hidden folders and owned files left out"
        );
        let by_name = |name: &str| {
            units
                .iter()
                .find(|unit| unit.name == name)
                .unwrap_or_else(|| panic!("{name} is found"))
        };
        assert_eq!(
            by_name("Two Discs").files,
            [
                at("Two Discs/Disc I/01.flac"),
                at("Two Discs/Disc II/01.flac")
            ],
            "the discs in order"
        );
        let fort = by_name("Games/Sky Fort 3 (2007) [v0]");
        assert_eq!(
            (fort.folder.clone(), fort.files.clone()),
            (
                at("Games/Sky Fort 3 (Disc 1) (2007) [v0]"),
                vec![
                    at("Games/Sky Fort 3 (Disc 1) (2007) [v0]/01.mp3"),
                    at("Games/Sky Fort 3 (Disc 2) (2007) [v0]/01.mp3")
                ]
            ),
            "sibling discs joined, the first disc's folder kept"
        );
        assert_eq!(
            (fort.title_name.as_str(), fort.container.as_deref()),
            ("Sky Fort 3 (2007) [v0]", Some("Games")),
            "named without the marker, in its container"
        );
        assert_eq!(
            by_name("Container A/Album One").container.as_deref(),
            Some("Container A"),
            "the container's name"
        );
        assert_eq!(by_name("Both").container, None, "the root is no container");

        let copies = by_name("Copies");
        let groups = album_groups(&copies.folder, read_tracks(&copies.files));
        let formats: Vec<(Option<&str>, usize)> = groups
            .iter()
            .map(|group| (group.format.as_deref(), group.tracks.len()))
            .collect();
        assert_eq!(
            formats,
            [(Some("flac"), 2), (Some("opus"), 2)],
            "the same tracks twice, split by format"
        );
        let found = found_albums(copies, groups);
        let keys: Vec<&str> = found.iter().map(|album| album.group_key.as_str()).collect();
        assert_eq!(keys, ["|flac", "|opus"], "a key per copy");
        assert_eq!(
            found[0].tag_album.as_deref(),
            Some("Copies"),
            "no tags: the folder's name"
        );
        let one = by_name("Container A/Album One");
        let found = found_albums(one, album_groups(&one.folder, read_tracks(&one.files)));
        assert_eq!(
            (
                found.len(),
                found[0].group_key.as_str(),
                found[0].tag_artist.as_deref()
            ),
            (1, "", Some("Container A")),
            "one group, no key; the container as the artist"
        );
    }

    #[test]
    fn a_folder_of_one_format_isnt_split() {
        let mixed = vec![
            track("/m/a/01.flac", 1, "One"),
            track("/m/a/02.flac", 2, "Two"),
            track("/m/a/03.mp3", 3, "Bonus"),
        ];
        let groups = split_copies(mixed.clone());
        assert_eq!(
            groups,
            [AlbumGroup {
                tracks: mixed,
                format: None
            }],
            "different tracks in two formats stay one album"
        );
        let titled = vec![
            track("/m/a/x.flac", 0, "Song"),
            track("/m/a/y.ogg", 0, " song "),
        ];
        assert_eq!(
            split_copies(titled).len(),
            2,
            "the same title in two formats"
        );
    }

    #[test]
    fn tags_say_the_album_by_most_files() {
        let mut tracks = vec![track("/m/1.flac", 1, "A"), track("/m/2.flac", 2, "B")];
        for (track, album) in tracks.iter_mut().zip(["First", "first"]) {
            track.info.artist_title = Some("Made Up Band".to_owned());
            track.info.album_title = Some(album.to_owned());
            track.info.year = 2001;
            track.info.release_mb_id = Some(format!(
                "AAAAAAAA-2222-3333-4444-555555555555; {}",
                "bbbbbbbb-2222-3333-4444-555555555555"
            ));
        }
        let tags = group_tags(&tracks);
        assert_eq!(
            (
                tags.album.as_deref(),
                tags.artist.as_deref(),
                tags.year,
                tags.release_ids.as_slice()
            ),
            (
                Some("First"),
                Some("Made Up Band"),
                Some(2001),
                ["aaaaaaaa-2222-3333-4444-555555555555".to_owned()].as_slice()
            ),
            "the album's first spelling, case ignored; the first id of several, lowercase"
        );
        let various: Vec<LocalTrack> = ["One", "Two", "Three", "Four"]
            .iter()
            .enumerate()
            .map(|(at, artist)| {
                let mut track = track(&format!("/m/{at}.flac"), 1, "x");
                track.info.artist_title = Some((*artist).to_owned());
                track
            })
            .collect();
        assert_eq!(
            group_tags(&various).artist.as_deref(),
            Some(VARIOUS_ARTISTS),
            "artists differing widely"
        );
        assert_eq!(
            group_tags(&[track("/m/x.wma", 0, "")]),
            GroupTags::default(),
            "no tags, nothing said"
        );
    }
}

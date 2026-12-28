//! A track file's extra files (Lidarr's `ExtraService`, `LyricService`,
//! `OtherExtraService` and their existing file importers; D177): lyrics
//! and the other files the media management settings name, imported with
//! the track file and named after it, moved with it on a rename and
//! recycled with it; a scan forgets the ones no longer on disk.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::music::{self, MusicExtraFile, NewMusicExtraFile, TrackFileSelection};
use denkeeper_db::sqlx::{self, PgPool};

use crate::import::extra_files::{extension_of, stem_of, wanted_extensions};
use crate::import::media_files::{LibraryListing, list_library_non_audio_files};
use crate::import::recycle_bin;
use crate::import::reflink;
use crate::import::reflink::CloneSource;
use crate::import::transfer::{self, Mode};

/// Lidarr's `LyricFileExtensions`, case ignored.
const LYRIC_EXTENSIONS: [&str; 5] = [".lrc", ".txt", ".utf", ".utf8", ".utf-8"];

pub(crate) fn is_lyric(extension: &str) -> bool {
    LYRIC_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(extension))
}

/// What an imported track file brings to its extras.
#[derive(Debug, Clone)]
pub(crate) struct TrackExtrasSource {
    pub artist_id: i32,
    pub artist_path: PathBuf,
    pub album_id: Option<i32>,
    pub track_file_id: i32,
    /// The track file's new path.
    pub track_file_path: PathBuf,
    /// Where the audio came from.
    pub source: PathBuf,
    /// The source stays (Lidarr's `copyOnly`): extras are copied,
    /// hardlinked when hardlinks are on, instead of moved.
    pub read_only: bool,
}

/// One extra to bring in.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Planned {
    source: PathBuf,
    destination: PathBuf,
    kind: &'static str,
    extension: String,
}

/// Lidarr's `ImportExtraFiles` choice among the files of the audio's
/// folder (not below it): a name starting with the audio's (case
/// ignored), the first `.nfo` only, ending with a wanted extension (case
/// kept, as Lidarr's `EndsWith`). Lyrics by their extension, the rest
/// other; each named after the track file with its own extension. Two or
/// more with one extension are numbered before it (`.1.lrc`, `.2.lrc`),
/// as a rename numbers lyrics, instead of landing on one name where
/// Lidarr's overwriting transfer keeps only the last.
fn plan(files: &[PathBuf], source: &Path, track_file: &Path, wanted: &[String]) -> Vec<Planned> {
    let source_stem = stem_of(source).to_lowercase();
    let folder = track_file.parent().unwrap_or(Path::new(""));
    let track_stem = stem_of(track_file);
    let mut has_nfo = false;
    let mut matched: Vec<(&PathBuf, String)> = Vec::new();
    for file in files {
        if !stem_of(file).to_lowercase().starts_with(&source_stem) {
            continue;
        }
        let name = file.to_string_lossy();
        if name.to_lowercase().ends_with(".nfo") {
            if has_nfo {
                continue;
            }
            has_nfo = true;
        }
        if !wanted
            .iter()
            .any(|extension| name.ends_with(extension.as_str()))
        {
            continue;
        }
        matched.push((file, extension_of(file)));
    }
    let mut copies: HashMap<&str, usize> = HashMap::new();
    let mut planned = Vec::with_capacity(matched.len());
    for (file, extension) in &matched {
        let total = matched
            .iter()
            .filter(|(_, other)| other == extension)
            .count();
        let copy = copies.entry(extension.as_str()).or_default();
        *copy += 1;
        let suffix = if total > 1 {
            format!(".{copy}")
        } else {
            String::new()
        };
        planned.push(Planned {
            source: (*file).clone(),
            destination: folder.join(format!("{track_stem}{suffix}{extension}")),
            kind: if is_lyric(extension) {
                "lyric"
            } else {
                "other"
            },
            extension: extension.clone(),
        });
    }
    planned
}

/// The files directly in `folder`, sorted. Blocking.
fn folder_files(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(folder)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                .map(|entry| entry.path())
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

fn relative_to(artist_path: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(artist_path)
        .ok()
        .map(|relative| relative.to_string_lossy().into_owned())
        .filter(|relative| !relative.is_empty())
}

/// Imports the extras of a track file just imported (Lidarr's
/// `ExtraService.ImportExtraFiles`) when the settings ask for them. A
/// file that can't be brought in is logged and left; the number imported.
///
/// # Errors
/// The database's.
pub(crate) async fn import_track_extras(
    pool: &PgPool,
    settings: &MediaManagementSettingsResource,
    source: TrackExtrasSource,
) -> Result<usize, sqlx::Error> {
    if !settings.import_extra_files {
        return Ok(0);
    }
    let wanted = wanted_extensions(&settings.extra_file_extensions);
    if wanted.is_empty() {
        return Ok(0);
    }
    let mode = if !source.read_only {
        Mode::Move
    } else if settings.copy_using_hardlinks {
        Mode::HardlinkOrCopy
    } else {
        Mode::Copy
    };
    let reflinks = crate::media_settings::use_reflinks(pool).await?;
    let (placed, reflinked) = {
        let source = source.clone();
        tokio::task::spawn_blocking(move || {
            let folder = source.source.parent().unwrap_or(Path::new(""));
            // The extras made by a reflink, to record (D216).
            let mut reflinked: Vec<(PathBuf, CloneSource)> = Vec::new();
            let placed = plan(
                &folder_files(folder),
                &source.source,
                &source.track_file_path,
                &wanted,
            )
            .into_iter()
            .filter(|planned| {
                let destination = &planned.destination;
                let moved = transfer::place_with(&planned.source, destination, mode, reflinks)
                    .and_then(|placed| {
                        transfer::finish(&placed.temporary, destination, &planned.source, mode)
                            .map(|()| placed.reflink_of)
                    });
                match moved {
                    Ok(reflink_of) => {
                        reflinked.extend(reflink_of.map(|of| (destination.clone(), of)));
                        true
                    }
                    Err(error) => {
                        tracing::warn!(file = %planned.source.display(), %error, "failed to import extra file");
                        false
                    }
                }
            })
            .collect::<Vec<_>>();
            (placed, reflinked)
        })
        .await
        .unwrap_or_default()
    };
    reflink::record_made(pool, &reflinked).await;
    let mut imported = 0;
    for planned in &placed {
        let Some(relative_path) = relative_to(&source.artist_path, &planned.destination) else {
            continue;
        };
        NewMusicExtraFile {
            artist_id: source.artist_id,
            album_id: source.album_id,
            track_file_id: Some(source.track_file_id),
            kind: planned.kind.to_owned(),
            relative_path,
            extension: planned.extension.clone(),
            consumer: None,
            metadata_type: None,
            hash: None,
        }
        .upsert(pool)
        .await?;
        tracing::info!(file = %planned.destination.display(), kind = planned.kind, "extra file imported");
        imported += 1;
    }
    Ok(imported)
}

/// Blocking: extras of deleted or replaced track files go to the recycle
/// bin, under the artist's folder name (Lidarr's `TrackFileDeletedEvent`
/// handler); failures are logged.
pub(crate) fn recycle_music_extras(bin: &str, extras: &[MusicExtraFile]) {
    if crate::dry_run::active() {
        return;
    }
    for extra in extras {
        let artist_path = Path::new(&extra.artist_path);
        let path = artist_path.join(&extra.relative_path);
        if !path.is_file() {
            continue;
        }
        let subfolder = recycle_bin::subfolder(artist_path, &extra.relative_path);
        if let Err(error) = recycle_bin::recycle_file(bin, &path, &subfolder) {
            tracing::warn!(path = %path.display(), %error, "extra file not deleted");
        }
    }
}

/// [`recycle_music_extras`] off the runtime, with the settings' bin.
pub(crate) async fn recycle_extras_of_deleted(bin: &str, extras: Vec<MusicExtraFile>) {
    if extras.is_empty() {
        return;
    }
    let bin = bin.to_owned();
    crate::blocking::run("recycle music extras", move || {
        recycle_music_extras(&bin, &extras)
    })
    .await;
}

/// Each extra's move after a rename: (id, from, to, the new relative path).
type Move = (i32, PathBuf, PathBuf, String);

/// Lidarr's `MoveFilesAfterRename`: each extra named after its track
/// file again; lyrics with more than one of an extension get `.1`, `.2`
/// and so on before it, and other files too (Lidarr gives them none, so
/// two would land on one name; an import numbers them the same way).
fn rename_plan(
    artist_path: &Path,
    extras: &[MusicExtraFile],
    track_paths: &HashMap<i32, PathBuf>,
) -> Vec<Move> {
    let mut moves = Vec::new();
    let mut file_ids: Vec<i32> = track_paths.keys().copied().collect();
    file_ids.sort_unstable();
    for file_id in file_ids {
        let track_path = &track_paths[&file_id];
        let folder = track_path.parent().unwrap_or(Path::new(""));
        let stem = stem_of(track_path);
        let of_file = extras
            .iter()
            .filter(|extra| extra.track_file_id == Some(file_id));
        let mut lyric_groups: Vec<(&str, Vec<&MusicExtraFile>)> = Vec::new();
        let mut other_groups: Vec<(&str, Vec<&MusicExtraFile>)> = Vec::new();
        for extra in of_file {
            let groups = match extra.kind.as_str() {
                "lyric" => &mut lyric_groups,
                "other" => &mut other_groups,
                _ => continue,
            };
            match groups
                .iter_mut()
                .find(|(extension, _)| *extension == extra.extension)
            {
                Some((_, group)) => group.push(extra),
                None => groups.push((&extra.extension, vec![extra])),
            }
        }
        let mut named = Vec::new();
        for (_, group) in &lyric_groups {
            if group.len() > 1 {
                tracing::warn!(path = %track_path.display(), "multiple lyric files found with the same extension");
            }
            for (copy, extra) in group.iter().enumerate() {
                let suffix = if group.len() > 1 {
                    format!(".{}", copy + 1)
                } else {
                    String::new()
                };
                named.push((*extra, suffix));
            }
        }
        for (_, group) in &other_groups {
            for (copy, extra) in group.iter().enumerate() {
                let suffix = if group.len() > 1 {
                    format!(".{}", copy + 1)
                } else {
                    String::new()
                };
                named.push((*extra, suffix));
            }
        }
        for (extra, suffix) in named {
            let to = folder.join(format!("{stem}{suffix}{}", extra.extension));
            let from = artist_path.join(&extra.relative_path);
            if to == from {
                continue;
            }
            if let Some(relative) = relative_to(artist_path, &to) {
                moves.push((extra.id, from, to, relative));
            }
        }
    }
    moves
}

/// After an artist's files are renamed (Lidarr's `ArtistRenamedEvent`):
/// every extra of the artist's track files follows its file's name; one
/// whose new name is taken stays, logged. The number moved.
///
/// # Errors
/// The database's.
pub(crate) async fn move_extras_after_rename(
    pool: &PgPool,
    artist_id: i32,
    artist_path: &Path,
) -> Result<usize, sqlx::Error> {
    let extras = music::music_extra_files(pool, Some(artist_id), &[]).await?;
    let mut file_ids: Vec<i32> = extras
        .iter()
        .filter_map(|extra| extra.track_file_id)
        .collect();
    file_ids.sort_unstable();
    file_ids.dedup();
    if file_ids.is_empty() {
        return Ok(0);
    }
    let track_paths: HashMap<i32, PathBuf> =
        music::track_files(pool, &TrackFileSelection::Ids(file_ids))
            .await?
            .into_iter()
            .map(|file| (file.id, PathBuf::from(file.path)))
            .collect();
    let moves = rename_plan(artist_path, &extras, &track_paths);
    let done = tokio::task::spawn_blocking(move || {
        moves
            .into_iter()
            .filter(|(_, from, to, _)| {
                let moved = to
                    .parent()
                    .map_or(Ok(()), fs::create_dir_all)
                    .and_then(|()| transfer::rename_unless_taken(from, to));
                if let Err(error) = &moved {
                    tracing::warn!(from = %from.display(), %error, "unable to move file after rename");
                }
                moved.is_ok()
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    for (id, _, _, relative) in &done {
        music::move_music_extra_file(pool, *id, relative).await?;
    }
    Ok(done.len())
}

/// After a scan of the artist (Lidarr's `ExistingExtraFileService`): the
/// records of extras no longer among the folder's non-audio files go.
/// Links are followed, as the scan follows them for the audio, and an
/// extra behind a broken link or anything else that can't be read keeps
/// its record (as D212 keeps a track file's). Lidarr's lyric and other
/// importers find no new files (their tracks stay empty), so none are
/// added. The number forgotten.
///
/// # Errors
/// The database's.
pub(crate) async fn forget_missing_extras(
    pool: &PgPool,
    artist_id: i32,
    artist_path: &Path,
) -> Result<u64, sqlx::Error> {
    let extras = music::music_extra_files(pool, Some(artist_id), &[]).await?;
    if extras.is_empty() {
        return Ok(0);
    }
    let folder = artist_path.to_path_buf();
    let listing: Option<LibraryListing> = tokio::task::spawn_blocking(move || {
        folder
            .is_dir()
            .then(|| list_library_non_audio_files(&folder).ok())
            .flatten()
    })
    .await
    .unwrap_or_default();
    let Some(listing) = listing else {
        return Ok(0);
    };
    let gone = missing_extras(&extras, artist_path, &listing);
    if gone.is_empty() {
        return Ok(0);
    }
    music::delete_music_extra_files(pool, &gone).await
}

/// The ids of `extras` that `listing` (of `artist_path`) shows gone: not
/// among its files, and not under a path it couldn't read.
fn missing_extras(
    extras: &[MusicExtraFile],
    artist_path: &Path,
    listing: &LibraryListing,
) -> Vec<i32> {
    let on_disk: HashSet<&str> = listing
        .files
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect();
    extras
        .iter()
        .filter(|extra| {
            let relative = extra.relative_path.replace('\\', "/");
            !on_disk.contains(relative.as_str()) && !listing.hides(&artist_path.join(&relative))
        })
        .map(|extra| extra.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|name| PathBuf::from(format!("/dl/{name}")))
            .collect()
    }

    #[test]
    fn extras_start_with_the_audio_name_and_end_with_a_wanted_extension() {
        let files = paths(&[
            "01 Song.flac",
            "01 song.LRC",
            "01 Song.lrc",
            "01 Song.nfo",
            "01 Song.extra.nfo",
            "01 Song.srt",
            "02 Other.lrc",
            "cover.jpg",
        ]);
        let wanted = wanted_extensions(".lrc, nfo,srt");
        let planned = plan(
            &files,
            Path::new("/dl/01 Song.flac"),
            Path::new("/music/Artist/Album (2001)/01 - Song.flac"),
            &wanted,
        );
        let names: Vec<(&str, &str)> = planned
            .iter()
            .map(|planned| {
                (
                    planned.source.file_name().unwrap().to_str().unwrap(),
                    planned.kind,
                )
            })
            .collect();
        // `.LRC` doesn't end with `lrc`; only the first `.nfo` counts.
        assert_eq!(
            names,
            [
                ("01 Song.lrc", "lyric"),
                ("01 Song.nfo", "other"),
                ("01 Song.srt", "other")
            ]
        );
        assert_eq!(
            planned[0].destination,
            Path::new("/music/Artist/Album (2001)/01 - Song.lrc")
        );
        assert_eq!(planned[2].extension, ".srt");
    }

    /// Two extras of one extension would land on one name, a move
    /// overwriting the first with the second: each gets its own number.
    #[test]
    fn extras_of_one_extension_are_numbered_not_overwritten() {
        let files = paths(&[
            "01 Song.flac",
            "01 Song.en.lrc",
            "01 Song.lrc",
            "01 Song.back.jpg",
            "01 Song.front.jpg",
            "01 Song.txt",
        ]);
        let wanted = wanted_extensions("lrc,jpg,txt");
        let planned = plan(
            &files,
            Path::new("/dl/01 Song.flac"),
            Path::new("/music/Artist/Album/01 - Song.flac"),
            &wanted,
        );
        let names: Vec<(&str, &str)> = planned
            .iter()
            .map(|planned| {
                (
                    planned.source.file_name().unwrap().to_str().unwrap(),
                    planned.destination.file_name().unwrap().to_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("01 Song.en.lrc", "01 - Song.1.lrc"),
                ("01 Song.lrc", "01 - Song.2.lrc"),
                ("01 Song.back.jpg", "01 - Song.1.jpg"),
                ("01 Song.front.jpg", "01 - Song.2.jpg"),
                ("01 Song.txt", "01 - Song.txt"),
            ],
            "one name each; a lone extension keeps the plain name"
        );
    }

    #[test]
    fn a_rename_numbers_other_extras_of_one_extension() {
        let extras = [
            extra(1, 7, "other", "Old/01 Song.1.jpg"),
            extra(2, 7, "other", "Old/01 Song.2.jpg"),
        ];
        let track_paths = HashMap::from([(7, PathBuf::from("/music/Artist/Album/01 - Song.flac"))]);
        let moves: Vec<(i32, String)> =
            rename_plan(Path::new("/music/Artist"), &extras, &track_paths)
                .into_iter()
                .map(|(id, _, _, relative)| (id, relative))
                .collect();
        assert_eq!(
            moves,
            [
                (1, "Album/01 - Song.1.jpg".to_owned()),
                (2, "Album/01 - Song.2.jpg".to_owned()),
            ],
            "two other files of one extension don't take one name"
        );
    }

    fn extra(id: i32, file: i32, kind: &str, relative: &str) -> MusicExtraFile {
        MusicExtraFile {
            id,
            artist_id: 1,
            artist_path: "/music/Artist".to_owned(),
            album_id: Some(1),
            track_file_id: Some(file),
            kind: kind.to_owned(),
            relative_path: relative.to_owned(),
            extension: extension_of(Path::new(relative)),
            consumer: None,
            metadata_type: None,
            hash: None,
        }
    }

    #[test]
    fn a_rename_names_extras_after_their_file_with_copies_for_lyrics() {
        let extras = [
            extra(1, 7, "lyric", "Old/01 Song.lrc"),
            extra(2, 7, "lyric", "Old/01 Song.en.lrc"),
            extra(3, 7, "other", "Old/01 Song.srt"),
            extra(4, 8, "lyric", "Album/02 - Two.lrc"),
            extra(5, 7, "metadata", "Old/01 Song.xml"),
        ];
        let track_paths = HashMap::from([
            (7, PathBuf::from("/music/Artist/Album/01 - Song.flac")),
            (8, PathBuf::from("/music/Artist/Album/02 - Two.flac")),
        ]);
        let moves: Vec<(i32, String)> =
            rename_plan(Path::new("/music/Artist"), &extras, &track_paths)
                .into_iter()
                .map(|(id, _, _, relative)| (id, relative))
                .collect();
        assert_eq!(
            moves,
            [
                (1, "Album/01 - Song.1.lrc".to_owned()),
                (2, "Album/01 - Song.2.lrc".to_owned()),
                (3, "Album/01 - Song.srt".to_owned()),
            ],
            "the second file's lyric is already in place; metadata moves on its own"
        );
    }
}

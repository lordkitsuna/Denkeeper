//! Local albums (D198, step 23b): a group of files nothing on
//! MusicBrainz fits closely, added as an album of its own, made from its
//! tags and, where they're missing, its file and folder names: the disc
//! (the tag, else the disc folder's place), the track number (the tag,
//! else the name's: `01`, `1-04` for disc 1 track 4, `16-30` for track 16
//! of 30, `A1` for a vinyl side's), the title (the tag, else the name
//! without its number and artist), the length from the file itself. Its
//! artist is the library's of that name, else a new local artist (Various
//! Artists for a compilation).

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::NaiveDate;
use denkeeper_db::music::{
    self, LocalAlbum, LocalAlbumArtist, LocalTrack, MusicFolderAlbum, MusicRootFolder,
    NewLocalArtist, StoredLocalAlbum,
};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_matching::music_distance::VARIOUS_ARTIST_IDS;
use denkeeper_organizer::track_file_name_builder::{self, NamingArtist};
use denkeeper_parser::music_title;
use serde_json::{Value, json};

use crate::disk;
use crate::music_artists;
use crate::music_import::audio_tag::{self, AudioTag};
use crate::music_library_import::folder_files;

/// The name compilations are filed under.
const VARIOUS_ARTISTS: &str = "Various Artists";
/// Names that mean a compilation (case ignored).
const VARIOUS_NAMES: [&str; 5] = ["various artists", "various", "va", "v.a.", "v/a"];
/// Words a disc folder's number follows (`Disc 2`, `CD II`).
const DISC_WORDS: [&str; 6] = ["disc", "disk", "cd", "part", "vol", "volume"];
/// The album artist when neither tags nor folders name one.
const UNKNOWN_ARTIST: &str = "Unknown Artist";

/// A track number as a file name prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameNumber {
    /// The disc a `1-04` names.
    pub disc: Option<u32>,
    /// A vinyl side's letter (`A1`).
    pub side: Option<char>,
    pub number: u32,
}

impl NameNumber {
    fn printed(&self) -> String {
        match self.side {
            Some(side) => format!("{side}{}", self.number),
            None => self.number.to_string(),
        }
    }
}

/// What a file's name says of its track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedName {
    pub number: Option<NameNumber>,
    /// The name without its number, artist and extension.
    pub title: String,
}

fn digits(text: &str) -> Option<u32> {
    if text.is_empty() || text.len() > 3 || !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// A token that is a whole track number: `4`, `04`, `1-04` (disc 1, a
/// one-digit disc), `16-30` (16 of 30), `A1` (side A, sides A to H).
fn number_token(token: &str) -> Option<NameNumber> {
    if let Some(number) = digits(token) {
        return Some(NameNumber {
            disc: None,
            side: None,
            number,
        });
    }
    if let Some((first, second)) = token.split_once('-') {
        let (Some(left), Some(right)) = (digits(first), digits(second)) else {
            return None;
        };
        if first.len() > 2 {
            return None;
        }
        // A one-digit first number is a disc (`1-04`); otherwise it is the
        // track and the second the count (`16-30`), unless that is
        // smaller (`12-03`, disc 12).
        return Some(if first.len() == 1 || left > right {
            NameNumber {
                disc: Some(left),
                side: None,
                number: right,
            }
        } else {
            NameNumber {
                disc: None,
                side: None,
                number: left,
            }
        });
    }
    let mut chars = token.chars();
    let side = chars.next().filter(|side| ('A'..='H').contains(side))?;
    let rest = chars.as_str();
    if rest.len() > 2 {
        return None;
    }
    digits(rest).map(|number| NameNumber {
        disc: None,
        side: Some(side),
        number,
    })
}

/// Splits `text` at its leading token (letters, digits and hyphens) and
/// returns it with the rest, the separators after it trimmed.
fn leading_token(text: &str) -> (&str, &str) {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(text.len());
    let rest = text[end..].trim_start_matches(|c: char| c.is_whitespace() || ".)_-".contains(c));
    (&text[..end], rest)
}

/// Drops a leading `Artist - ` for any of `artists` (case ignored).
fn without_artist(title: &str, artists: &[&str]) -> String {
    for artist in artists.iter().filter(|artist| !artist.trim().is_empty()) {
        let prefix = format!("{} - ", artist.trim());
        if title.len() > prefix.len()
            && title.is_char_boundary(prefix.len())
            && title[..prefix.len()].eq_ignore_ascii_case(&prefix)
        {
            return title[prefix.len()..].trim().to_owned();
        }
    }
    title.trim().to_owned()
}

/// What a file name (`stem`, without its extension) says: its number,
/// in a part of its own between ` - ` (`Artist - Album - 04 - Title`) or
/// leading the name (`01. Title`, `1-04 Title`), and the title after it,
/// without a leading artist of `artists`. A name without a number is all
/// title.
#[must_use]
pub fn parse_file_name(stem: &str, artists: &[&str]) -> ParsedName {
    let normalized = stem
        .replace(" \u{2013} ", " - ")
        .replace(" \u{2014} ", " - ");
    let parts: Vec<&str> = normalized.split(" - ").map(str::trim).collect();
    let whole = parts
        .iter()
        .enumerate()
        .find_map(|(at, part)| number_token(part).map(|number| (at, number)));
    let (number, title) = match whole {
        Some((at, number)) => (Some(number), parts[at + 1..].join(" - ")),
        None => {
            let first = parts.first().copied().unwrap_or_default();
            let (token, rest) = leading_token(first);
            // `01-Overture`: the number before a hyphen.
            let hyphened = || {
                let (head, tail) = first.split_once('-')?;
                let number = number_token(head.trim())?;
                Some((number, tail.trim()))
            };
            let found = number_token(token)
                .map(|number| (number, rest))
                .or_else(hyphened)
                .filter(|(_, rest)| !rest.is_empty() || parts.len() > 1);
            match found {
                Some((number, rest)) => {
                    let mut title = vec![rest];
                    title.extend(&parts[1..]);
                    let title: Vec<&str> =
                        title.into_iter().filter(|part| !part.is_empty()).collect();
                    (Some(number), title.join(" - "))
                }
                None => (None, normalized.trim().to_owned()),
            }
        }
    };
    let title = without_artist(&title, artists);
    ParsedName {
        number,
        title: if title.is_empty() {
            stem.trim().to_owned()
        } else {
            title
        },
    }
}

/// A roman numeral of I, V and X up to 39 (`II`, `iv`).
fn roman(token: &str) -> Option<u32> {
    let value = |c: char| match c.to_ascii_uppercase() {
        'I' => Some(1),
        'V' => Some(5),
        'X' => Some(10),
        _ => None,
    };
    let values: Option<Vec<u32>> = token.chars().map(value).collect();
    let values = values.filter(|values| !values.is_empty())?;
    let mut total = 0;
    for (at, current) in values.iter().enumerate() {
        match values.get(at + 1) {
            Some(next) if next > current => total -= i64::from(*current),
            _ => total += i64::from(*current),
        }
    }
    u32::try_from(total)
        .ok()
        .filter(|total| (1..40).contains(total))
}

/// Splits a name into runs of letters and of digits.
fn runs(name: &str) -> Vec<String> {
    let mut runs: Vec<String> = Vec::new();
    let mut last: Option<bool> = None;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            last = None;
            continue;
        }
        let digit = c.is_ascii_digit();
        if last == Some(digit)
            && let Some(run) = runs.last_mut()
        {
            run.push(c);
        } else {
            runs.push(c.to_string());
        }
        last = Some(digit);
    }
    runs
}

/// The number a disc folder's name gives (`Disc 1`, `CD2`, `Disk II`,
/// `Disc 2 - Night`): its first number, else a roman numeral after a
/// disc word.
#[must_use]
pub fn disc_folder_number(name: &str) -> Option<u32> {
    let runs = runs(name);
    if let Some(number) = runs
        .iter()
        .find(|run| run.chars().all(|c| c.is_ascii_digit()))
        .and_then(|run| run.parse().ok())
    {
        return Some(number);
    }
    runs.windows(2)
        .find(|pair| DISC_WORDS.contains(&pair[0].to_lowercase().as_str()))
        .and_then(|pair| roman(&pair[1]))
}

/// The disc folders' places, from 1: by the number their names give,
/// then by name.
#[must_use]
pub fn disc_order(folders: &[PathBuf]) -> Vec<(PathBuf, u32)> {
    let mut ordered: Vec<(Option<u32>, &PathBuf)> = folders
        .iter()
        .map(|folder| {
            let name = folder
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            (disc_folder_number(&name), folder)
        })
        .collect();
    ordered.sort_by_key(|(number, folder)| (number.is_none(), *number, (*folder).clone()));
    ordered
        .into_iter()
        .zip(1..)
        .map(|((_, folder), place)| (folder.clone(), place))
        .collect()
}

/// One file of a local album with what was read of it.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackFile {
    pub path: String,
    pub tag: AudioTag,
    /// Its disc folder's place, when it is in one.
    pub folder_disc: Option<u32>,
}

/// A local album's track and the file it is made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedTrack {
    pub path: String,
    pub track: LocalTrack,
}

fn milliseconds(seconds: f64) -> i64 {
    Duration::try_from_secs_f64(seconds).map_or(0, |length| {
        i64::try_from(length.as_millis()).unwrap_or(i64::MAX)
    })
}

/// The tracks of `files` under `album_artist`, by disc then number. A
/// disc's tracks keep their numbers as positions where each has its own
/// plain number; otherwise (vinyl sides, numbers missing or twice) their
/// positions are counted in order.
#[must_use]
pub fn plan_tracks(files: &[TrackFile], album_artist: &str) -> Vec<PlannedTrack> {
    struct Read<'a> {
        file: &'a TrackFile,
        medium: u32,
        number: Option<NameNumber>,
        title: String,
        artist: String,
        name: String,
    }
    let mut read: Vec<Read<'_>> = files
        .iter()
        .map(|file| {
            let path = Path::new(&file.path);
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let tag = &file.tag;
            let artist = tag
                .performers
                .first()
                .or(tag.album_artists.first())
                .cloned()
                .unwrap_or_else(|| album_artist.to_owned());
            let parsed = parse_file_name(&stem, &[album_artist, artist.as_str()]);
            let number = if tag.track > 0 {
                Some(NameNumber {
                    disc: None,
                    side: None,
                    number: tag.track,
                })
            } else {
                parsed.number.clone()
            };
            let medium = [
                (tag.disc > 0).then_some(tag.disc),
                file.folder_disc,
                parsed.number.as_ref().and_then(|number| number.disc),
            ]
            .into_iter()
            .flatten()
            .next()
            .unwrap_or(1);
            Read {
                file,
                medium,
                number,
                title: tag.title.clone().unwrap_or(parsed.title),
                artist,
                name,
            }
        })
        .collect();
    read.sort_by(|left, right| {
        // Numbered tracks first, plain numbers before a vinyl side's.
        let key = |read: &Read<'_>| {
            (
                read.medium,
                read.number.is_none(),
                read.number.as_ref().and_then(|number| number.side),
                read.number.as_ref().map_or(0, |number| number.number),
            )
        };
        key(left)
            .cmp(&key(right))
            .then_with(|| left.name.cmp(&right.name))
    });
    let mut planned = Vec::with_capacity(read.len());
    for disc in read.chunk_by(|left, right| left.medium == right.medium) {
        let mut numbers: Vec<u32> = disc
            .iter()
            .filter_map(|track| track.number.as_ref())
            .filter(|number| number.side.is_none())
            .map(|number| number.number)
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        let own_numbers = numbers.len() == disc.len();
        for (place, track) in (1..).zip(disc) {
            let absolute = match &track.number {
                Some(number) if own_numbers => number.number,
                _ => place,
            };
            planned.push(PlannedTrack {
                path: track.file.path.clone(),
                track: LocalTrack {
                    track_number: track
                        .number
                        .as_ref()
                        .map_or_else(|| place.to_string(), NameNumber::printed),
                    absolute_track_number: i32::try_from(absolute).unwrap_or(i32::MAX),
                    title: track.title.clone(),
                    duration: milliseconds(track.file.tag.duration),
                    medium_number: i32::try_from(track.medium).unwrap_or(i32::MAX),
                    artist_name: track.artist.clone(),
                },
            });
        }
    }
    planned
}

/// API v1's media of `tracks`: each disc once, by number, in the tags'
/// format, else `Vinyl` for sides, else `Digital Media`.
fn media_of(tracks: &[PlannedTrack], files: &[TrackFile]) -> Value {
    let tagged = files.iter().find_map(|file| file.tag.media.clone());
    let vinyl = tracks.iter().any(|track| {
        track
            .track
            .track_number
            .starts_with(|c: char| c.is_ascii_uppercase())
    });
    let format = tagged.unwrap_or_else(|| {
        if vinyl {
            "Vinyl".to_owned()
        } else {
            "Digital Media".to_owned()
        }
    });
    let mut numbers: Vec<i32> = tracks
        .iter()
        .map(|track| track.track.medium_number)
        .collect();
    numbers.sort_unstable();
    numbers.dedup();
    Value::Array(
        numbers
            .into_iter()
            .map(|number| json!({"mediumNumber": number, "mediumName": "", "mediumFormat": format}))
            .collect(),
    )
}

/// Whether `name` means a compilation.
#[must_use]
pub fn is_various(name: &str) -> bool {
    VARIOUS_NAMES.contains(&name.trim().to_lowercase().as_str())
}

/// The album artist's name: the row's (from the tags or the folders),
/// else the one the files' tags name most, else Unknown Artist; Various
/// Artists for any compilation name.
fn album_artist_name(row: &MusicFolderAlbum, files: &[TrackFile]) -> String {
    let named = row
        .tag_artist
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let mut counts: Vec<(String, usize)> = Vec::new();
            for file in files {
                let Some(name) = file
                    .tag
                    .album_artists
                    .first()
                    .or(file.tag.performers.first())
                else {
                    continue;
                };
                match counts.iter_mut().find(|(known, _)| known == name) {
                    Some((_, count)) => *count += 1,
                    None => counts.push((name.clone(), 1)),
                }
            }
            counts
                .into_iter()
                .rev()
                .max_by_key(|(_, count)| *count)
                .map(|(name, _)| name)
        })
        .unwrap_or_else(|| UNKNOWN_ARTIST.to_owned());
    if is_various(&named) {
        VARIOUS_ARTISTS.to_owned()
    } else {
        named
    }
}

/// Lidarr's `SetPropertiesAndValidate` path, numbered while another
/// artist has it.
fn unique_path(base: &str, taken: &[(i32, String)]) -> String {
    let exists = |path: &str| taken.iter().any(|(_, existing)| existing == path);
    if !exists(base) {
        return base.to_owned();
    }
    (1..)
        .map(|number| format!("{base} ({number})"))
        .find(|path| !exists(path))
        .unwrap_or_else(|| base.to_owned())
}

/// The album's artist: the library's of its name (Various Artists'
/// MusicBrainz id first for a compilation), else a new local artist with
/// the root folder's quality profile and tags, `metadata_profile_id`, and
/// its folder by the naming settings under the root folder. `Err` with
/// why when the folder breaks the artist path rules.
async fn album_artist(
    pool: &PgPool,
    name: &str,
    root: &MusicRootFolder,
    metadata_profile_id: i32,
) -> Result<Result<LocalAlbumArtist, String>, sqlx::Error> {
    let artists = music::artist_views(pool, None).await?;
    let various = (name == VARIOUS_ARTISTS)
        .then(|| {
            artists
                .iter()
                .find(|artist| VARIOUS_ARTIST_IDS.contains(&artist.foreign_artist_id.as_str()))
        })
        .flatten();
    if let Some(artist) = various.or_else(|| {
        artists
            .iter()
            .find(|artist| artist.name.to_lowercase() == name.to_lowercase())
    }) {
        return Ok(Ok(LocalAlbumArtist::Library(artist.id)));
    }
    let config = music::music_naming_config(pool).await?;
    let folder = track_file_name_builder::artist_folder(
        &config,
        &NamingArtist {
            name: name.to_owned(),
            sort_name: name.to_owned(),
            disambiguation: None,
            genres: Vec::new(),
            foreign_artist_id: String::new(),
        },
    );
    let folder = if folder.trim().is_empty() {
        UNKNOWN_ARTIST.to_owned()
    } else {
        folder
    };
    let taken = music_artists::artist_paths(pool).await?;
    let path = unique_path(
        &format!("{}/{folder}", disk::clean_path(&root.path)),
        &taken,
    );
    let roots = music_artists::all_root_paths(pool).await?;
    if let Some((_, message)) = music_artists::artist_path_failure(&path, &roots, &taken, None) {
        return Ok(Err(message));
    }
    Ok(Ok(LocalAlbumArtist::New(NewLocalArtist {
        name: name.to_owned(),
        sort_name: music_title::normalize_artist_title(name),
        clean_name: music_title::clean_artist_name(name),
        path,
        quality_profile_id: root.settings.default_quality_profile_id,
        metadata_profile_id,
        tags: root.settings.default_tags.clone(),
    })))
}

/// A local album as stored, with its makings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedLocalAlbum {
    pub stored: StoredLocalAlbum,
    pub artist_name: String,
    pub title: String,
    /// Each file with the track made from it.
    pub tracks: Vec<(String, i32)>,
}

/// Blocking: reads the files' tags, with their disc folders' places
/// under `folder`.
fn read_files(folder: &Path, files: &[String]) -> Vec<TrackFile> {
    let discs = disc_order(&folder_files::disc_folders(folder, files));
    files
        .iter()
        .map(|path| {
            let relative_folder = Path::new(path)
                .strip_prefix(folder)
                .ok()
                .and_then(Path::parent)
                .map(Path::to_path_buf);
            TrackFile {
                path: path.clone(),
                tag: audio_tag::read_audio_tag(Path::new(path)),
                folder_disc: relative_folder.and_then(|relative| {
                    discs
                        .iter()
                        .find(|(disc, _)| *disc == relative)
                        .map(|(_, place)| *place)
                }),
            }
        })
        .collect()
}

/// Adds the row's `files` as a local album: its title the row's album
/// (from the tags, else the folder's name), its year the row's, its
/// artist as [`album_artist`] picks, a track per file. `Err` with why it
/// wasn't added.
///
/// # Errors
/// The database's.
pub async fn add_local_album(
    pool: &PgPool,
    row: &MusicFolderAlbum,
    files: &[String],
    root: &MusicRootFolder,
    metadata_profile_id: i32,
) -> Result<Result<AddedLocalAlbum, String>, sqlx::Error> {
    if files.is_empty() {
        return Ok(Err("It has no audio files".to_owned()));
    }
    let read = {
        let (folder, files) = (PathBuf::from(&row.folder), files.to_vec());
        tokio::task::spawn_blocking(move || read_files(&folder, &files))
            .await
            .unwrap_or_default()
    };
    if read.is_empty() {
        return Ok(Err("Its files couldn't be read".to_owned()));
    }
    let artist_name = album_artist_name(row, &read);
    let artist = match album_artist(pool, &artist_name, root, metadata_profile_id).await? {
        Ok(artist) => artist,
        Err(message) => return Ok(Err(message)),
    };
    let title = row
        .tag_album
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            Path::new(&row.folder)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| row.name.clone());
    let planned = plan_tracks(&read, &artist_name);
    let album = LocalAlbum {
        artist,
        clean_title: music_title::clean_artist_name(&title),
        title: title.clone(),
        release_date: row
            .tag_year
            .and_then(|year| NaiveDate::from_ymd_opt(year, 1, 1)),
        media: media_of(&planned, &read),
        images: json!([]),
        tracks: planned
            .iter()
            .map(|planned| planned.track.clone())
            .collect(),
    };
    let stored = music::store_local_album(pool, &album).await?;
    let tracks = planned
        .iter()
        .map(|planned| planned.path.clone())
        .zip(stored.track_ids.iter().copied())
        .collect();
    Ok(Ok(AddedLocalAlbum {
        stored,
        artist_name,
        title,
        tracks,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(disc: Option<u32>, side: Option<char>, number: u32) -> Option<NameNumber> {
        Some(NameNumber { disc, side, number })
    }

    #[test]
    fn numbers_and_titles_come_from_file_names() {
        let cases: [(&str, &[&str], Option<NameNumber>, &str); 10] = [
            ("01. Overture", &[], number(None, None, 1), "Overture"),
            ("1-04 Title", &[], number(Some(1), None, 4), "Title"),
            ("16-30 - The Maw", &[], number(None, None, 16), "The Maw"),
            (
                "A1 - Prison Song",
                &[],
                number(None, Some('A'), 1),
                "Prison Song",
            ),
            (
                "Wayne Lytle - Animusic - 04 - Drum Machine",
                &["Wayne Lytle"],
                number(None, None, 4),
                "Drum Machine",
            ),
            (
                "01 - Daft Punk - Overture",
                &["Daft Punk"],
                number(None, None, 1),
                "Overture",
            ),
            ("Overture", &[], None, "Overture"),
            (
                "M83 - 03 - Midnight City",
                &[],
                number(None, None, 3),
                "Midnight City",
            ),
            ("2-12 Finale", &[], number(Some(2), None, 12), "Finale"),
            (
                "03-Midnight City",
                &[],
                number(None, None, 3),
                "Midnight City",
            ),
        ];
        for (stem, artists, expected, title) in cases {
            let parsed = parse_file_name(stem, artists);
            assert_eq!(parsed.number, expected, "{stem}");
            assert_eq!(parsed.title, title, "{stem}");
        }
    }

    #[test]
    fn disc_folders_are_ordered_by_their_numbers() {
        assert_eq!(disc_folder_number("Disc 1"), Some(1));
        assert_eq!(disc_folder_number("CD2"), Some(2));
        assert_eq!(disc_folder_number("Disk IV"), Some(4));
        assert_eq!(disc_folder_number("Disc II - Night"), Some(2));
        assert_eq!(disc_folder_number("Disc 2 - The Return"), Some(2));
        assert_eq!(disc_folder_number("Bonus"), None);
        let folders = [
            PathBuf::from("Disc II"),
            PathBuf::from("Bonus"),
            PathBuf::from("Disc I"),
            PathBuf::from("Disc 10"),
        ];
        let order: Vec<(String, u32)> = disc_order(&folders)
            .into_iter()
            .map(|(folder, place)| (folder.to_string_lossy().into_owned(), place))
            .collect();
        assert_eq!(
            order,
            [
                ("Disc I".to_owned(), 1),
                ("Disc II".to_owned(), 2),
                ("Disc 10".to_owned(), 3),
                ("Bonus".to_owned(), 4),
            ]
        );
    }

    fn file(path: &str, tag: AudioTag, folder_disc: Option<u32>) -> TrackFile {
        TrackFile {
            path: path.to_owned(),
            tag,
            folder_disc,
        }
    }

    #[test]
    fn tracks_come_from_tags_then_names_then_folders() {
        let tagged = AudioTag {
            title: Some("Wind".to_owned()),
            track: 2,
            performers: vec!["Guest".to_owned()],
            duration: 61.5,
            ..AudioTag::default()
        };
        let files = [
            file(
                "/m/Album/Disc 2/01 Ending.flac",
                AudioTag::default(),
                Some(2),
            ),
            file("/m/Album/Disc 1/x.flac", tagged, Some(1)),
            file(
                "/m/Album/Disc 1/01. Opening.flac",
                AudioTag::default(),
                Some(1),
            ),
        ];
        let planned = plan_tracks(&files, "Circle");
        let shown: Vec<(i32, &str, i32, &str, &str, i64)> = planned
            .iter()
            .map(|planned| {
                let track = &planned.track;
                (
                    track.medium_number,
                    track.track_number.as_str(),
                    track.absolute_track_number,
                    track.title.as_str(),
                    track.artist_name.as_str(),
                    track.duration,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (1, "1", 1, "Opening", "Circle", 0),
                (1, "2", 2, "Wind", "Guest", 61_500),
                (2, "1", 1, "Ending", "Circle", 0),
            ]
        );
    }

    #[test]
    fn vinyl_sides_keep_their_names_and_count_positions() {
        let files = [
            file("/m/LP/B1 - Third.flac", AudioTag::default(), None),
            file("/m/LP/A2 - Second.flac", AudioTag::default(), None),
            file("/m/LP/A1 - First.flac", AudioTag::default(), None),
        ];
        let planned = plan_tracks(&files, "Band");
        let shown: Vec<(&str, i32)> = planned
            .iter()
            .map(|planned| {
                (
                    planned.track.track_number.as_str(),
                    planned.track.absolute_track_number,
                )
            })
            .collect();
        assert_eq!(shown, [("A1", 1), ("A2", 2), ("B1", 3)]);
        assert_eq!(
            media_of(&planned, &files),
            json!([{"mediumNumber": 1, "mediumName": "", "mediumFormat": "Vinyl"}])
        );
    }

    #[test]
    fn compilations_go_under_various_artists() {
        assert!(
            is_various("VA") && is_various(" various artists "),
            "case and spaces ignored"
        );
        assert!(!is_various("Vanessa"), "only whole names");
    }
}

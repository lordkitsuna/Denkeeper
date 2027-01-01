//! Lidarr's `TrackGroupingService` (D177): a folder's files as the
//! releases they look like, before identification. Pure.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::hash::Hash;
use std::path::Path;

use crate::fuzzy::levenshtein_coefficient;
use crate::music_distance::LocalTrack;

/// Artist tags that mean various artists, case ignored.
const VARIOUS_ARTIST_TITLES: [&str; 5] = ["", "various artists", "various", "va", "unknown"];

/// Upstream's `MultiDiscMarkers`, in its order: `dis[ck]`, then `cd`.
const MULTI_DISC_MARKERS: [&[&str]; 2] = [&["disc", "disk"], &["cd"]];

/// Upstream's `^(?<root>.*marker[\W_]*)\d`, case ignored: the folder up
/// to the digit after the last marker followed only by non-word
/// characters or underscores, for the first marker that has one.
fn multi_disc_root(folder: &str) -> Option<&str> {
    let lower = folder.to_ascii_lowercase();
    MULTI_DISC_MARKERS.iter().find_map(|markers| {
        lower
            .char_indices()
            .rev()
            .filter_map(|(start, _)| {
                let marker = markers
                    .iter()
                    .find(|marker| lower[start..].starts_with(**marker))?;
                let after = start + marker.len();
                let digit = lower[after..]
                    .char_indices()
                    .find(|(_, c)| c.is_alphanumeric() && *c != '_')
                    .map(|(offset, c)| (after + offset, c))?;
                digit.1.is_numeric().then_some(digit.0)
            })
            .next()
            .map(|end| &folder[..end])
    })
}

/// Upstream's `^root\d+$`, case ignored.
fn continues_multi_disc(folder: &str, root: &str) -> bool {
    folder.len() > root.len()
        && folder.is_char_boundary(root.len())
        && folder[..root.len()].eq_ignore_ascii_case(root)
        && folder[root.len()..].chars().all(char::is_numeric)
}

/// Upstream's `GroupTracks`: by folder (a multi-disc set of folders
/// counting as one) where the folder looks like one release; what's left
/// by album tag where that does; the rest by artist and album tag.
#[must_use]
pub fn group_tracks(tracks: Vec<LocalTrack>) -> Vec<Vec<LocalTrack>> {
    let mut releases = Vec::new();
    let mut unprocessed = Vec::new();
    for group in group_by_directory(&tracks) {
        if looks_like_single_release(&group) {
            releases.push(group);
        } else {
            unprocessed.extend(group);
        }
    }
    let mut unprocessed2 = Vec::new();
    for group in group_by(unprocessed, |track| track.info.album_title.clone()) {
        if looks_like_single_release(&group) {
            releases.push(group);
        } else {
            unprocessed2.extend(group);
        }
    }
    releases.extend(group_by(unprocessed2, |track| {
        (
            track.info.artist_title.clone(),
            track.info.album_title.clone(),
        )
    }));
    releases
}

/// LINQ's `GroupBy`: groups in the order their keys first appear
/// (found by a map, D264: a scan may group tens of thousands).
fn group_by<K: Eq + Hash>(
    tracks: Vec<LocalTrack>,
    key: impl Fn(&LocalTrack) -> K,
) -> Vec<Vec<LocalTrack>> {
    let mut places: HashMap<K, usize> = HashMap::new();
    let mut groups: Vec<Vec<LocalTrack>> = Vec::new();
    for track in tracks {
        let next = groups.len();
        let place = *places.entry(key(&track)).or_insert(next);
        if place == next {
            groups.push(Vec::new());
        }
        groups[place].push(track);
    }
    groups
}

/// Values grouped and counted, the most common first (ties in the order
/// they first appear, as LINQ's stable ordering).
fn counted<'a>(values: &[Option<&'a str>]) -> Vec<(Option<&'a str>, usize)> {
    let mut groups: Vec<(Option<&str>, usize)> = Vec::new();
    for value in values {
        match groups.iter_mut().find(|(known, _)| known == value) {
            Some((_, count)) => *count += 1,
            None => groups.push((*value, 1)),
        }
    }
    groups.sort_by_key(|group| std::cmp::Reverse(group.1));
    groups
}

fn not_blank(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

/// Upstream's `HasCommonEntry`: values close (by Levenshtein coefficient
/// over `fuzz`) to the most common count with it; false when more than
/// one value is left and either too many differ or too few agree.
fn has_common_entry(values: &[Option<&str>], threshold: f64, fuzz: f64) -> bool {
    let groups = counted(values);
    let Some(&(most_common, first_count)) = groups.first() else {
        return true;
    };
    let mut distinct = groups.len();
    let mut most_common_count = first_count;
    for &(value, count) in groups.iter().skip(1) {
        if let (Some(common), Some(value)) = (not_blank(most_common), not_blank(value))
            && levenshtein_coefficient(common, value) > fuzz
        {
            distinct -= 1;
            most_common_count += count;
        }
    }
    let total = values.len() as f64;
    !(distinct > 1
        && (distinct as f64 / total > threshold
            || most_common_count as f64 / total < 1.0 - threshold))
}

/// Upstream's `LooksLikeSingleRelease`: no more than one album or release
/// id; a common album tag (75% agreeing, fuzzily); a common artist tag
/// too unless the tracks are various artists'.
#[must_use]
pub fn looks_like_single_release(tracks: &[LocalTrack]) -> bool {
    let distinct_ids = |id: fn(&LocalTrack) -> Option<&str>| {
        tracks
            .iter()
            .filter_map(|track| not_blank(id(track)))
            .collect::<BTreeSet<_>>()
            .len()
    };
    if distinct_ids(|track| track.info.album_mb_id.as_deref()) > 1
        || distinct_ids(|track| track.info.release_mb_id.as_deref()) > 1
    {
        return false;
    }
    let albums: Vec<Option<&str>> = tracks
        .iter()
        .map(|track| track.info.album_title.as_deref())
        .collect();
    if !has_common_entry(&albums, 0.25, 0.9) {
        return false;
    }
    if !is_various_artists(tracks) {
        let artists: Vec<Option<&str>> = tracks
            .iter()
            .map(|track| track.info.artist_title.as_deref())
            .collect();
        if !has_common_entry(&artists, 0.25, 0.9) {
            return false;
        }
    }
    true
}

/// Upstream's `IsVariousArtists`: no common artist tag (more than 75% of
/// the tracks differing), or the most common one is a various artists
/// title (a missing tag isn't).
#[must_use]
pub fn is_various_artists(tracks: &[LocalTrack]) -> bool {
    let artists: Vec<Option<&str>> = tracks
        .iter()
        .map(|track| track.info.artist_title.as_deref())
        .collect();
    if !has_common_entry(&artists, 0.75, 0.9) {
        return true;
    }
    counted(&artists)
        .first()
        .and_then(|(artist, _)| *artist)
        .is_some_and(|artist| {
            VARIOUS_ARTIST_TITLES
                .iter()
                .any(|title| title.eq_ignore_ascii_case(artist))
        })
}

fn folder(path: &str) -> &str {
    Path::new(path)
        .parent()
        .and_then(Path::to_str)
        .unwrap_or_default()
}

/// Upstream's `GroupTracksByDirectory`: a group per folder, by folder
/// name, except that folders continuing a multi-disc set (`xx/CD1`,
/// `xx/CD2`; `yy Disc 1`, `yy Disc 2`) join the set's first. A continuing
/// folder adds every track whose path starts with it, as upstream.
fn group_by_directory(tracks: &[LocalTrack]) -> Vec<Vec<LocalTrack>> {
    let folders: BTreeSet<&str> = tracks.iter().map(|track| folder(&track.path)).collect();
    // Each folder's tracks in their order, found by a map rather than a
    // pass over every track per folder (D264).
    let mut in_folder: HashMap<&str, Vec<&LocalTrack>> = HashMap::new();
    for track in tracks {
        in_folder
            .entry(folder(&track.path))
            .or_default()
            .push(track);
    }
    let mut groups = Vec::new();
    let mut output: Vec<LocalTrack> = Vec::new();
    let mut continuing: Option<&str> = None;
    for current in folders {
        if continuing.is_some_and(|root| continues_multi_disc(current, root)) {
            output.extend(
                tracks
                    .iter()
                    .filter(|track| track.path.starts_with(current))
                    .cloned(),
            );
            continue;
        }
        if !output.is_empty() {
            groups.push(std::mem::take(&mut output));
        }
        output.extend(
            in_folder
                .get(current)
                .into_iter()
                .flatten()
                .map(|track| (*track).clone()),
        );
        continuing = multi_disc_root(current);
        if continuing.is_none() {
            groups.push(std::mem::take(&mut output));
        }
    }
    if !output.is_empty() {
        groups.push(output);
    }
    groups
}

//! Lidarr's `AggregateFilenameInfo` (D177): when tags leave a title,
//! track number or disc number out, the files' names of a release may
//! give them, read by the first of its patterns every name fits. Pure.

use std::path::Path;
use std::sync::LazyLock;

use denkeeper_parser::remove_accent;
use fancy_regex::{Captures, Regex};

use crate::music_distance::LocalTrack;

/// Upstream's `CharsAndSeps`: the characters a field may hold and the
/// separators between fields, its two sets in its order.
const CHARS_AND_SEPS: [(&str, &str); 2] = [
    (r"a-z0-9,\(\)\.&'’\s", r"\s_-"),
    (r"a-z0-9,\(\)\.\&'’_", r"\s-"),
];

/// Upstream's `Patterns` for each set, case ignored.
static PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    CHARS_AND_SEPS
        .iter()
        .flat_map(|(chars, sep)| {
            let sep1 = format!("(?<sep>[{sep}]+)");
            let sepn = r"\k<sep>";
            let artist = format!("(?<artist>[{chars}]+)");
            let track = r"(?<track>\d+)";
            let title = format!("(?<title>[{chars}]+)");
            let tag = format!("(?<tag>[{chars}]+)");
            [
                format!("^{track}{sep1}{artist}{sepn}{title}{sepn}{tag}$"),
                format!("^{track}{sep1}{artist}{sepn}{tag}{sepn}{title}$"),
                format!("^{track}{sep1}{artist}{sepn}{title}$"),
                format!("^{artist}{sep1}{tag}{sepn}{track}{sepn}{title}$"),
                format!("^{artist}{sep1}{track}{sepn}{title}{sepn}{tag}$"),
                format!("^{artist}{sep1}{track}{sepn}{title}$"),
                format!("^{artist}{sep1}{title}{sepn}{tag}$"),
                format!("^{artist}{sep1}{tag}{sepn}{title}$"),
                format!("^{artist}{sep1}{title}$"),
                format!("^{track}{sep1}{title}$"),
                format!("^{track}{sep1}{tag}{sepn}{title}$"),
                format!("^{track}{sep1}{title}{sepn}{tag}$"),
                format!("^{title}$"),
            ]
        })
        .map(|pattern| Regex::new(&format!("(?i){pattern}")).expect("a valid pattern"))
        .collect()
});

fn blank(text: Option<&str>) -> bool {
    text.is_none_or(|text| text.trim().is_empty())
}

/// Upstream's `Aggregate` for a release's files: only when a file lacks
/// a title, a track number or a disc number; every pattern that all the
/// names fit is applied in turn.
pub fn aggregate_filename_info(tracks: &mut [LocalTrack]) {
    if !tracks.iter().any(|track| {
        blank(track.info.title.as_deref())
            || track
                .info
                .track_numbers
                .first()
                .is_none_or(|number| *number == 0)
            || track.info.disc_number == 0
    }) {
        return;
    }
    for pattern in PATTERNS.iter() {
        let names: Vec<String> = tracks
            .iter()
            .map(|track| {
                let path = Path::new(&track.path);
                remove_accent(&path.file_stem().unwrap_or_default().to_string_lossy())
            })
            .collect();
        let matches: Option<Vec<Captures<'_, str>>> = names
            .iter()
            .map(|name| pattern.captures(name.as_str()).ok().flatten())
            .collect();
        if let Some(matches) = matches {
            apply_matches(tracks, &matches, pattern);
        }
    }
}

fn field<'a>(found: &'a Captures<'_, str>, name: &str) -> &'a str {
    found.name(name).map_or("", |value| value.as_str())
}

fn equal_fields(matches: &[Captures<'_, str>], name: &str) -> bool {
    matches
        .iter()
        .all(|found| field(found, name) == field(&matches[0], name))
}

/// Upstream's `ApplyMatches`: the tag must be the same in every name;
/// of artist and title, the one that is the same in every name is the
/// artist (filling missing artist tags), the other the title; titles
/// fill missing ones, and track numbers (over 100 carrying the disc)
/// missing ones.
fn apply_matches(tracks: &mut [LocalTrack], matches: &[Captures<'_, str>], pattern: &Regex) {
    let has = |name: &str| pattern.capture_names().any(|known| known == Some(name));
    if has("tag") && !equal_fields(matches, "tag") {
        return;
    }
    let title_field = if has("artist") {
        let (artist, title_field) = if equal_fields(matches, "artist") {
            (field(&matches[0], "artist").trim(), "title")
        } else if equal_fields(matches, "title") {
            (field(&matches[0], "title").trim(), "artist")
        } else {
            return;
        };
        for track in tracks.iter_mut() {
            if blank(track.info.artist_title.as_deref()) {
                track.info.artist_title = Some(artist.to_owned());
            }
        }
        title_field
    } else {
        "title"
    };
    for (track, found) in tracks.iter_mut().zip(matches) {
        if blank(track.info.title.as_deref()) {
            track.info.title = Some(field(found, title_field).trim().to_owned());
        }
        let numbers = &track.info.track_numbers;
        if has("track") && numbers.first().is_none_or(|number| *number == 0) {
            // Upstream's `Convert.ToInt32`; a number too large for it
            // leaves the track as it is.
            let Ok(mut number) = field(found, "track").parse::<i32>() else {
                continue;
            };
            if number > 100 {
                track.info.disc_number = number / 100;
                number %= 100;
            }
            track.info.track_numbers = vec![number];
        }
    }
}

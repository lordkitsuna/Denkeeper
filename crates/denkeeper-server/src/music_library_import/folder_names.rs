//! What a music folder's name says (D198, step 23): whether it is one
//! disc of an album (`Disc 1`, `CD2`, `Disk II`), and, for an album
//! whose files have no tags to read, its title, artist and year once its
//! notes (`[V0]`, `(2010)`, `{16-44}`, `[LNCM-1053~4]`) are taken off.
//! Pure.

/// Names (of a folder or an album artist) that mean many artists.
const VARIOUS_NAMES: &[&str] = &[
    "various artists",
    "various",
    "va",
    "v.a.",
    "v/a",
    "compilation",
    "compilations",
    "soundtrack",
    "soundtracks",
];

/// MusicBrainz's name for compilations' artist.
pub const VARIOUS_ARTISTS: &str = "Various Artists";

/// The words a disc marker starts with, case ignored.
const DISC_WORDS: [&str; 3] = ["disc", "disk", "cd"];

/// Words in a bracket that make it a note on the files, not part of the
/// album's title (`(FLAC)`, `(MP3 320)`, `(Web)`), lowercase.
const FORMAT_WORDS: &[&str] = &[
    "flac", "mp3", "aac", "ogg", "opus", "vorbis", "wav", "alac", "ape", "wma", "m4a", "dsd",
    "wavpack", "lossless", "lossy", "cbr", "vbr", "kbps", "web", "cd", "vinyl", "hi-res", "hires",
    "v0", "v1", "v2", "320", "256", "224", "192", "160", "128", "16bit", "24bit", "16-44", "24-44",
    "24-48", "24-96", "24-192",
];

/// A disc marker found in a folder's name: where it is (byte offsets)
/// and the disc's number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscMarker {
    pub start: usize,
    pub end: usize,
    pub number: u32,
}

/// The last disc marker in `name`: `disc`, `disk` or `cd` (case
/// ignored) standing as a word, then a number, arabic (`CD2`,
/// `Disc 1`) or roman after a separator (`Disc II`), with nothing
/// alphanumeric right after it (`Disc 2 - Full Sound Version` counts,
/// `CD2a` doesn't). Discs number 1 to 99 (`CD 1985` is no disc).
#[must_use]
pub fn disc_marker(name: &str) -> Option<DiscMarker> {
    // ASCII lowercase keeps every byte offset.
    let lower = name.to_ascii_lowercase();
    let mut found = None;
    for (start, _) in lower.char_indices() {
        let Some(word) = DISC_WORDS
            .iter()
            .find(|word| lower[start..].starts_with(**word))
        else {
            continue;
        };
        if lower[..start]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
        {
            continue;
        }
        if let Some((end, number)) = disc_number(&lower, start + word.len()) {
            found = Some(DiscMarker { start, end, number });
        }
    }
    found
}

/// The disc number from `at` in `lower` (after the marker's word): its
/// end and value.
fn disc_number(lower: &str, at: usize) -> Option<(usize, u32)> {
    let rest = &lower[at..];
    let separated = rest.len() - rest.trim_start_matches([' ', '.', '_', '-', '#']).len();
    let start = at + separated;
    let text = &lower[start..];
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (end, number) = if digits > 0 {
        let number = text[..digits]
            .parse::<u32>()
            .ok()
            .filter(|number| (1..=99).contains(number))?;
        (start + digits, number)
    } else if separated > 0 {
        let letters = text.len() - text.trim_start_matches(['i', 'v', 'x']).len();
        let number = roman(&text[..letters])?;
        (start + letters, number)
    } else {
        return None;
    };
    if lower[end..]
        .chars()
        .next()
        .is_some_and(char::is_alphanumeric)
    {
        return None;
    }
    Some((end, number))
}

/// A roman number of `i`, `v` and `x` from 1 to 39, written the usual
/// way (`iv`, not `iiii`).
fn roman(text: &str) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    let value = |c: char| match c {
        'i' => 1,
        'v' => 5,
        _ => 10,
    };
    let letters: Vec<u32> = text.chars().map(value).collect();
    let mut total = 0;
    for (at, letter) in letters.iter().enumerate() {
        match letters.get(at + 1) {
            Some(next) if next > letter => total -= i64::from(*letter),
            _ => total += i64::from(*letter),
        }
    }
    let number = u32::try_from(total).ok().filter(|number| *number > 0)?;
    (to_roman(number) == text).then_some(number)
}

fn to_roman(mut number: u32) -> String {
    let mut text = String::new();
    for (value, letters) in [(10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
        while number >= value {
            text.push_str(letters);
            number -= value;
        }
    }
    text
}

/// `name` without its disc marker (and the brackets around it, as in
/// `Sky Fort 3 (Disc 1) (2007)`), spaces and separators tidied: what sibling
/// disc folders of one album share. The name itself without a marker.
#[must_use]
pub fn without_disc_marker(name: &str) -> String {
    let Some(marker) = disc_marker(name) else {
        return name.trim().to_owned();
    };
    let mut start = marker.start;
    let mut end = marker.end;
    let before = name[..start].trim_end();
    let after = name[end..].trim_start();
    if let (Some(open), Some(close)) = (before.chars().next_back(), after.chars().next())
        && matches!((open, close), ('(', ')') | ('[', ']') | ('{', '}'))
    {
        start = before.len() - open.len_utf8();
        end = name.len() - after.len() + close.len_utf8();
    }
    tidy(&format!("{} {}", &name[..start], &name[end..]))
}

/// Spaces collapsed, separators and spaces trimmed from both ends.
fn tidy(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | ',' | '~'))
        .to_owned()
}

/// Whether a name means various artists (`Various Artists`, `VA`,
/// `Compilations`, `Soundtracks`).
#[must_use]
pub fn is_various_name(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    VARIOUS_NAMES.contains(&lower.as_str())
}

/// What an album folder's name says of its album.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderName {
    /// The title, its notes taken off; the name itself when nothing is
    /// left.
    pub album: String,
    pub artist: Option<String>,
    pub year: Option<i32>,
}

/// A bracketed part of a name.
struct Bracket {
    start: usize,
    end: usize,
    open: char,
    content: String,
}

/// The name's brackets, `(`, `[` and `{`, each to its first closing
/// match; unclosed ones are text.
fn brackets(name: &str) -> Vec<Bracket> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some((offset, open)) = name[at..]
        .char_indices()
        .find(|&(_, c)| matches!(c, '(' | '[' | '{'))
    {
        let start = at + offset;
        let close = match open {
            '(' => ')',
            '[' => ']',
            _ => '}',
        };
        let inner = start + open.len_utf8();
        match name[inner..].find(close) {
            Some(length) => {
                let end = inner + length + close.len_utf8();
                found.push(Bracket {
                    start,
                    end,
                    open,
                    content: name[inner..inner + length].trim().to_owned(),
                });
                at = end;
            }
            None => at = inner,
        }
    }
    found
}

/// A year (1900 to 2099) at the start of `text`, alone or before a date's
/// rest or a note (`2011`, `2006-08-13`, `2010.05`, `2010 Remaster`).
fn leading_year(text: &str) -> Option<i32> {
    let digits = text.get(..4)?;
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if text[4..]
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        return None;
    }
    digits
        .parse::<i32>()
        .ok()
        .filter(|year| (1900..=2099).contains(year))
}

/// A catalogue number: no spaces, letters then digits (at least three),
/// with `-`, `~` or `.` between (`LNCM-1053~4`, `SVWC-7000`).
fn is_catalogue_number(text: &str) -> bool {
    let letters = text.len()
        - text
            .trim_start_matches(|c: char| c.is_ascii_uppercase())
            .len();
    letters >= 2
        && text.chars().filter(char::is_ascii_digit).count() >= 3
        && text
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '-' | '~' | '.'))
}

/// Whether a bracket's text is a note on the files (`MP3 320`, `FLAC`,
/// `24bit 96kHz`).
fn is_format_note(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || matches!(c, ',' | '+' | '/' | '|'))
        .filter(|word| !word.is_empty())
        .any(|word| {
            let word = word.to_lowercase();
            FORMAT_WORDS.contains(&word.as_str())
                || word.ends_with("kbps")
                || word.ends_with("khz")
                || (word.len() > 3
                    && word.ends_with("bit")
                    && word[..word.len() - 3].chars().all(|c| c.is_ascii_digit()))
        })
}

/// What an album folder's `name` says, `container` being the name of
/// the folder it sits in, if it isn't the root folder (`Kitsune^2` for
/// `Kitsune^2/Kitsune^2 - Squaredance`). Notes come off: square and
/// curly brackets always, round ones when they hold a year, a date, a
/// catalogue number or the files' format. The year is the first one in
/// a bracket. The artist: the container's when the name starts with it
/// or doesn't name one; else an `Artist - Album` name's first part; else
/// a leading `[Circle]`. A container meaning various artists
/// (`Soundtracks`) makes it Various Artists.
#[must_use]
pub fn parse_folder_name(name: &str, container: Option<&str>) -> FolderName {
    let mut year = None;
    let mut circle = None;
    let mut kept = String::new();
    let mut at = 0;
    let leading = name.len() - name.trim_start().len();
    for bracket in brackets(name) {
        let bracket_year = leading_year(&bracket.content);
        let note = match bracket.open {
            '(' => {
                bracket_year.is_some()
                    || is_catalogue_number(&bracket.content)
                    || is_format_note(&bracket.content)
            }
            _ => true,
        };
        if !note {
            continue;
        }
        if year.is_none() {
            year = bracket_year;
        }
        if bracket.start == leading
            && bracket.open == '['
            && bracket_year.is_none()
            && !is_catalogue_number(&bracket.content)
            && !is_format_note(&bracket.content)
            && !bracket.content.is_empty()
        {
            circle = Some(bracket.content.clone());
        }
        kept.push_str(&name[at..bracket.start]);
        kept.push(' ');
        at = bracket.end;
    }
    kept.push_str(&name[at..]);
    let text = tidy(&kept);
    let container = container
        .map(|container| tidy(&strip_notes(container)))
        .filter(|container| !container.is_empty());
    let (mut artist, mut album) = match text.split_once(" - ") {
        Some((left, right)) if !tidy(right).is_empty() => {
            let (left, right) = (tidy(left), tidy(right));
            if let Some(found) = leading_year(&left).filter(|_| left.len() == 4) {
                year = year.or(Some(found));
                (container.clone(), right)
            } else {
                (Some(left), right)
            }
        }
        _ => (container.clone(), text.clone()),
    };
    if container.as_deref().is_some_and(is_various_name) {
        artist = Some(VARIOUS_ARTISTS.to_owned());
    }
    if artist.is_none() {
        artist = circle;
    }
    if album.is_empty() {
        album = tidy(name);
        if album.is_empty() {
            album = name.to_owned();
        }
    }
    FolderName {
        album,
        artist: artist.filter(|artist| !artist.is_empty()),
        year,
    }
}

/// `name` with its square and curly brackets taken off: a container's
/// notes.
fn strip_notes(name: &str) -> String {
    let mut kept = String::new();
    let mut at = 0;
    for bracket in brackets(name) {
        if bracket.open == '(' {
            continue;
        }
        kept.push_str(&name[at..bracket.start]);
        kept.push(' ');
        at = bracket.end;
    }
    kept.push_str(&name[at..]);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(name: &str) -> Option<u32> {
        disc_marker(name).map(|marker| marker.number)
    }

    #[test]
    fn disc_markers_name_a_disc() {
        for (name, disc) in [
            ("Disc 1", 1),
            ("Disc II", 2),
            ("CD2", 2),
            ("Disk 3", 3),
            ("DISC1", 1),
            ("disc 12", 12),
            ("Disc 2 - Full Sound Version", 2),
            ("Sky Fort 3 (Disc 2) (2007) [v0]", 2),
            ("Album [CD 1]", 1),
            ("Disc IV", 4),
            ("Disc_3", 3),
            ("CD.2", 2),
        ] {
            assert_eq!(number(name), Some(disc), "{name}");
        }
        for name in [
            "Discography",
            "Disco Hits",
            "ABCD1",
            "CD2a",
            "Disc",
            "Disc IIII",
            "Discii",
            "Scans",
            "Soundtrack",
            "CDs",
            "CD 1985 Collection",
        ] {
            assert_eq!(number(name), None, "{name} isn't a disc");
        }
        assert_eq!(
            disc_marker("Album CD1 Disc 2").map(|marker| (marker.start, marker.number)),
            Some((10, 2)),
            "the last marker"
        );
    }

    #[test]
    fn sibling_discs_share_their_name_without_the_marker() {
        assert_eq!(
            without_disc_marker("Sky Fort 3 (Disc 1) (2007) [v0]"),
            "Sky Fort 3 (2007) [v0]",
            "the marker's brackets go"
        );
        assert_eq!(
            without_disc_marker("Sky Fort 3 (Disc 2) (2007) [v0]"),
            without_disc_marker("Sky Fort 3 (Disc 1) (2007) [v0]"),
            "siblings match"
        );
        assert_eq!(
            without_disc_marker("Album - CD2"),
            "Album",
            "separators tidied"
        );
        assert_eq!(without_disc_marker("Disc 1"), "", "a disc folder alone");
        assert_eq!(without_disc_marker(" Plain "), "Plain", "no marker");
    }

    #[test]
    fn folder_names_lose_their_notes() {
        let parsed = |name: &str| parse_folder_name(name, None);
        assert_eq!(
            parsed("Squaredance (2011) [V0]"),
            FolderName {
                album: "Squaredance".to_owned(),
                artist: None,
                year: Some(2011)
            },
            "a year and a bitrate"
        );
        assert_eq!(
            parsed("Some Album [MP3 320] {16-44} [LNCM-1053~4]").album,
            "Some Album",
            "square and curly brackets"
        );
        assert_eq!(
            parsed("Some Album (FLAC) (LNCM-1053~4)").album,
            "Some Album",
            "round brackets holding notes"
        );
        assert_eq!(
            parsed("Sky Fort 3 (Original Soundtrack)").album,
            "Sky Fort 3 (Original Soundtrack)",
            "round brackets of the title stay"
        );
        assert_eq!(
            parsed("[2006-08-13] Summer Songs"),
            FolderName {
                album: "Summer Songs".to_owned(),
                artist: None,
                year: Some(2006)
            },
            "a leading date is the year"
        );
        assert_eq!(
            parsed("[Made Up Circle] Fan Album (2010)"),
            FolderName {
                album: "Fan Album".to_owned(),
                artist: Some("Made Up Circle".to_owned()),
                year: Some(2010)
            },
            "a leading circle is the artist"
        );
        assert_eq!(parsed("[FLAC]").album, "[FLAC]", "nothing left keeps all");
    }

    #[test]
    fn artists_come_from_the_name_or_its_container() {
        assert_eq!(
            parse_folder_name("Made Up Band - First Album (2001)", None),
            FolderName {
                album: "First Album".to_owned(),
                artist: Some("Made Up Band".to_owned()),
                year: Some(2001)
            },
            "Artist - Album"
        );
        assert_eq!(
            parse_folder_name("Kitsune^2 - Squaredance", Some("Kitsune^2")),
            FolderName {
                album: "Squaredance".to_owned(),
                artist: Some("Kitsune^2".to_owned()),
                year: None
            },
            "the container repeated"
        );
        assert_eq!(
            parse_folder_name("Squaredance", Some("Kitsune^2 [FLAC]")),
            FolderName {
                album: "Squaredance".to_owned(),
                artist: Some("Kitsune^2".to_owned()),
                year: None
            },
            "the container's name, its notes off"
        );
        assert_eq!(
            parse_folder_name("2011 - Squaredance", Some("Kitsune^2")),
            FolderName {
                album: "Squaredance".to_owned(),
                artist: Some("Kitsune^2".to_owned()),
                year: Some(2011)
            },
            "a year before the album"
        );
        assert_eq!(
            parse_folder_name("Sky Fort 3", Some("Soundtracks"))
                .artist
                .as_deref(),
            Some(VARIOUS_ARTISTS),
            "a various container"
        );
        assert!(is_various_name(" VA "), "various names");
        assert!(!is_various_name("Vast"), "not various");
    }
}

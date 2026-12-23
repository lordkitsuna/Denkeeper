//! Cue sheets (D191, 21e): the `.cue` file beside a single-file album,
//! read for the tracks it cuts the image into. Pure: the caller reads
//! the file and splits the audio.
//!
//! Only what splitting and tagging need is kept: the album's and each
//! track's title and performer, `REM GENRE`, `REM DATE`,
//! `REM DISCNUMBER`, and where each track's `INDEX 01` starts in its
//! `FILE`. Data tracks (`TRACK nn MODE1/2352`) are left out.

/// CD frames a second: cue sheet times are `mm:ss:ff` in these.
pub const FRAMES_PER_SECOND: u64 = 75;

/// A cue sheet's album and its files.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CueSheet {
    pub title: Option<String>,
    pub performer: Option<String>,
    pub genre: Option<String>,
    /// `REM DATE`, as written (usually a year).
    pub date: Option<String>,
    pub disc_number: Option<u32>,
    pub files: Vec<CueFile>,
}

/// A `FILE` and the audio tracks in it, in order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CueFile {
    /// The name as written: relative to the cue sheet's folder.
    pub name: String,
    pub tracks: Vec<CueTrack>,
}

/// A `TRACK nn AUDIO`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CueTrack {
    pub number: u32,
    pub title: Option<String>,
    pub performer: Option<String>,
    /// Where `INDEX 01` is, in CD frames from the file's start. A track's
    /// pregap (`INDEX 00`) goes with the track before it, as CD players
    /// and most splitters leave it.
    pub start: u64,
}

impl CueTrack {
    /// [`Self::start`] as a sample offset at `sample_rate`.
    #[must_use]
    pub fn start_sample(&self, sample_rate: u32) -> u64 {
        self.start * u64::from(sample_rate) / FRAMES_PER_SECOND
    }
}

/// Why a cue sheet can't be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CueError {
    #[error("line {line}: {reason}")]
    Line { line: usize, reason: &'static str },
    #[error("track {0} has no INDEX 01")]
    NoStart(u32),
    #[error("track {0} starts before the track before it")]
    OutOfOrder(u32),
    #[error("no audio tracks")]
    NoTracks,
}

/// The cue sheet's text: UTF-8 (a byte order mark dropped), else read as
/// Windows-1252, which most older rips' sheets are in.
#[must_use]
pub fn decode_cue_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().map(|&byte| windows_1252(byte)).collect(),
    }
}

/// Windows-1252's character for `byte`; its five unused bytes as Latin-1.
fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž',
        '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

/// Reads a cue sheet's text.
///
/// # Errors
/// A command without its arguments, a time that isn't `mm:ss:ff`, an
/// audio track without `INDEX 01` or out of order, or no audio track.
pub fn parse_cue_sheet(text: &str) -> Result<CueSheet, CueError> {
    let mut sheet = CueSheet::default();
    // The current track, while its lines are read; `None` in a data
    // track or before the first.
    let mut track: Option<(CueTrack, bool)> = None;
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let bad = |reason| CueError::Line { line, reason };
        let words = split_words(raw.trim());
        let Some((command, arguments)) = words.split_first() else {
            continue;
        };
        let first = arguments.first().map(String::as_str);
        match command.to_ascii_uppercase().as_str() {
            "FILE" => {
                finish_track(&mut sheet, track.take())?;
                let name = first.ok_or_else(|| bad("FILE without a name"))?;
                sheet.files.push(CueFile {
                    name: name.to_owned(),
                    tracks: Vec::new(),
                });
            }
            "TRACK" => {
                finish_track(&mut sheet, track.take())?;
                if sheet.files.is_empty() {
                    return Err(bad("TRACK before FILE"));
                }
                let number = first
                    .and_then(|number| number.parse().ok())
                    .ok_or_else(|| bad("TRACK without a number"))?;
                let audio = arguments
                    .get(1)
                    .is_some_and(|kind| kind.eq_ignore_ascii_case("AUDIO"));
                track = audio.then(|| {
                    (
                        CueTrack {
                            number,
                            ..CueTrack::default()
                        },
                        false,
                    )
                });
            }
            "INDEX" => {
                let Some((current, started)) = track.as_mut() else {
                    continue;
                };
                let (Some(number), Some(time)) = (first, arguments.get(1)) else {
                    return Err(bad("INDEX without a number and time"));
                };
                let frames = cue_time(time).ok_or_else(|| bad("a time that isn't mm:ss:ff"))?;
                if number.parse::<u32>().ok() == Some(1) {
                    current.start = frames;
                    *started = true;
                }
            }
            "TITLE" | "PERFORMER" => {
                let value = first
                    .filter(|value| !value.trim().is_empty())
                    .map(str::to_owned);
                let title = command.eq_ignore_ascii_case("TITLE");
                match (track.as_mut(), title) {
                    (Some((current, _)), true) => current.title = value,
                    (Some((current, _)), false) => current.performer = value,
                    // A data track's titles are its own, not the album's.
                    (None, _) if sheet.files.iter().any(|file| !file.tracks.is_empty()) => {}
                    (None, true) => sheet.title = value,
                    (None, false) => sheet.performer = value,
                }
            }
            "REM" => {
                let value = arguments.get(1).map(|value| value.trim().to_owned());
                match first.map(str::to_ascii_uppercase).as_deref() {
                    Some("GENRE") => sheet.genre = value.filter(|value| !value.is_empty()),
                    Some("DATE") => sheet.date = value.filter(|value| !value.is_empty()),
                    Some("DISCNUMBER") => {
                        sheet.disc_number = value.and_then(|value| value.parse().ok());
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    finish_track(&mut sheet, track.take())?;
    if sheet.files.iter().all(|file| file.tracks.is_empty()) {
        return Err(CueError::NoTracks);
    }
    Ok(sheet)
}

/// Adds the track read to the last file, checked.
fn finish_track(sheet: &mut CueSheet, track: Option<(CueTrack, bool)>) -> Result<(), CueError> {
    let Some((track, started)) = track else {
        return Ok(());
    };
    if !started {
        return Err(CueError::NoStart(track.number));
    }
    let Some(file) = sheet.files.last_mut() else {
        return Ok(());
    };
    if file
        .tracks
        .last()
        .is_some_and(|last| last.start >= track.start)
    {
        return Err(CueError::OutOfOrder(track.number));
    }
    file.tracks.push(track);
    Ok(())
}

/// `mm:ss:ff` in CD frames; minutes may pass 99.
fn cue_time(time: &str) -> Option<u64> {
    let mut parts = time.split(':').map(|part| part.parse::<u64>().ok());
    let (Some(Some(minutes)), Some(Some(seconds)), Some(Some(frames)), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    (seconds < 60 && frames < FRAMES_PER_SECOND)
        .then(|| (minutes * 60 + seconds) * FRAMES_PER_SECOND + frames)
}

/// A line's words: spaces split them, double quotes keep spaces in one
/// (a quote left open runs to the line's end).
fn split_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = line;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return words;
        }
        if let Some(quoted) = rest.strip_prefix('"') {
            let end = quoted.find('"').unwrap_or(quoted.len());
            words.push(quoted[..end].to_owned());
            rest = quoted.get(end + 1..).unwrap_or_default();
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            words.push(rest[..end].to_owned());
            rest = &rest[end..];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = r#"REM GENRE "Progressive Rock"
REM DATE 1999
REM DISCNUMBER 2
PERFORMER "The Artist"
TITLE "An Album: Live"
FILE "The Artist - An Album.flac" WAVE
  TRACK 01 AUDIO
    TITLE "Opening"
    PERFORMER "The Artist"
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    TITLE "Second Song"
    INDEX 00 03:58:10
    INDEX 01 04:00:00
  TRACK 03 MODE1/2352
    TITLE "Data"
    INDEX 01 09:00:00
"#;

    #[test]
    fn a_sheet_gives_its_album_and_tracks() {
        let sheet = parse_cue_sheet(SHEET).unwrap();
        assert_eq!(sheet.title.as_deref(), Some("An Album: Live"));
        assert_eq!(sheet.performer.as_deref(), Some("The Artist"));
        assert_eq!(sheet.genre.as_deref(), Some("Progressive Rock"));
        assert_eq!(sheet.date.as_deref(), Some("1999"));
        assert_eq!(sheet.disc_number, Some(2));
        assert_eq!(sheet.files.len(), 1);
        let file = &sheet.files[0];
        assert_eq!(file.name, "The Artist - An Album.flac");
        assert_eq!(file.tracks.len(), 2, "the data track is left out");
        assert_eq!(file.tracks[0].title.as_deref(), Some("Opening"));
        assert_eq!(file.tracks[1].performer, None);
        assert_eq!(file.tracks[1].start, 240 * 75, "INDEX 01, not the pregap");
        assert_eq!(file.tracks[1].start_sample(44_100), 240 * 44_100);
    }

    #[test]
    fn frames_are_seventy_fifths_of_a_second() {
        assert_eq!(cue_time("00:00:00"), Some(0));
        assert_eq!(cue_time("01:02:03"), Some((62 * 75) + 3));
        assert_eq!(cue_time("120:00:00"), Some(7200 * 75));
        assert_eq!(cue_time("00:60:00"), None);
        assert_eq!(cue_time("00:00:75"), None);
        assert_eq!(cue_time("00:00"), None);
        let track = CueTrack {
            start: 1,
            ..CueTrack::default()
        };
        assert_eq!(track.start_sample(44_100), 588);
    }

    #[test]
    fn broken_sheets_say_why() {
        assert_eq!(parse_cue_sheet("TITLE \"x\"\n"), Err(CueError::NoTracks));
        assert_eq!(
            parse_cue_sheet("FILE \"a.wav\" WAVE\nTRACK 01 AUDIO\nTITLE \"x\"\n"),
            Err(CueError::NoStart(1))
        );
        assert_eq!(
            parse_cue_sheet(
                "FILE \"a.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 01:00:00\nTRACK 02 AUDIO\nINDEX 01 00:30:00\n"
            ),
            Err(CueError::OutOfOrder(2))
        );
        assert!(matches!(
            parse_cue_sheet("TRACK 01 AUDIO\n"),
            Err(CueError::Line { line: 1, .. })
        ));
    }

    #[test]
    fn a_file_per_track_is_kept_apart() {
        let sheet = parse_cue_sheet(
            "FILE \"01.wav\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nFILE \"02.wav\" WAVE\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n",
        )
        .unwrap();
        assert_eq!(sheet.files.len(), 2);
        assert!(sheet.files.iter().all(|file| file.tracks.len() == 1));
    }

    #[test]
    fn older_sheets_are_windows_1252() {
        assert_eq!(
            decode_cue_text(b"TITLE \"Caf\xe9 \x93Live\x94\""),
            "TITLE \"Café “Live”\""
        );
        assert_eq!(
            decode_cue_text("\u{feff}TITLE \"Ünï\"".as_bytes()),
            "TITLE \"Ünï\""
        );
    }
}

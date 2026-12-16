//! `archive.log.zst`: old log days, one zstd frame each, every frame
//! preceded by a skippable frame naming the day (D33). The file stays a
//! plain `.zst` stream (`zstdcat` prints every day in order), a day is
//! added by appending, and one day reads back without touching the rest.

use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::logs::zstd_frames::{self, Frame, HEADER_MAGIC};

pub const ARCHIVE_NAME: &str = "archive.log.zst";
/// Marks the header payload as ours.
const FORMAT: &str = "denkeeper-log-day";
/// The header's format before the rename (D85), still read.
const OLD_FORMAT: &str = "sonarr-rs-log-day";

/// The small header before each day's frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DayHeader {
    pub format: String,
    pub version: u32,
    /// The log file's original name (`denkeeper.2026-12-01.txt`).
    pub name: String,
    pub day: NaiveDate,
    /// The first and last entries' times, when the lines carry them.
    pub first_entry: Option<DateTime<Utc>>,
    pub last_entry: Option<DateTime<Utc>>,
    /// The file's last write before archiving.
    pub modified: DateTime<Utc>,
    /// Uncompressed size in bytes.
    pub size: u64,
    /// The data frame's size in bytes, so readers can skip it.
    pub compressed_size: u64,
}

impl DayHeader {
    pub fn new(
        name: &str,
        day: NaiveDate,
        modified: DateTime<Utc>,
        content: &[u8],
        compressed_size: u64,
    ) -> Self {
        let (first_entry, last_entry) = entry_times(content);
        Self {
            format: FORMAT.to_owned(),
            version: 1,
            name: name.to_owned(),
            day,
            first_entry,
            last_entry,
            modified,
            size: content.len() as u64,
            compressed_size,
        }
    }
}

/// The times of the first and last lines that start with one, as
/// `tracing`'s format writes them.
fn entry_times(content: &[u8]) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    let text = String::from_utf8_lossy(content);
    let time = |line: &str| {
        line.split_whitespace()
            .next()
            .and_then(|token| token.parse::<DateTime<Utc>>().ok())
    };
    (
        text.lines().find_map(time),
        text.lines().rev().find_map(time),
    )
}

/// A day in the archive and where its frame is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedDay {
    pub header: DayHeader,
    pub frame_offset: u64,
}

/// What the archive holds, and how much of the file is whole.
#[derive(Debug, Default)]
pub struct ArchiveIndex {
    pub days: Vec<ArchivedDay>,
    /// Bytes up to the last complete day; anything after is a cut-short
    /// append, which [`append_day`] trims.
    pub complete_length: u64,
    pub file_length: u64,
}

/// Reads every day header, skipping the data frames by the headers' sizes.
/// A missing archive is empty. Frames without our header (added by hand)
/// are left alone.
///
/// # Errors
/// I/O errors other than a missing file.
pub fn read_index(path: &Path) -> io::Result<ArchiveIndex> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ArchiveIndex::default()),
        Err(error) => return Err(error),
    };
    let file_length = file.metadata()?.len();
    let mut reader = BufReader::new(file);
    let mut index = ArchiveIndex {
        file_length,
        ..ArchiveIndex::default()
    };
    let mut position = 0u64;
    loop {
        let frame = match zstd_frames::next_frame(&mut reader) {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData
                ) =>
            {
                break;
            }
            Err(error) => return Err(error),
        };
        match frame {
            Frame::Skippable { magic, payload } => {
                position += 8 + payload.len() as u64;
                let header = (magic == HEADER_MAGIC)
                    .then(|| serde_json::from_slice::<DayHeader>(&payload).ok())
                    .flatten()
                    .filter(|header| header.format == FORMAT || header.format == OLD_FORMAT);
                let Some(header) = header else {
                    index.complete_length = position;
                    continue;
                };
                // The day's frame follows; a header without all of it is a
                // cut-short append.
                let frame_offset = position;
                let end = frame_offset + header.compressed_size;
                if end > file_length {
                    break;
                }
                reader.seek(SeekFrom::Start(end))?;
                position = end;
                index.complete_length = position;
                index.days.push(ArchivedDay {
                    header,
                    frame_offset,
                });
            }
            Frame::Data { length } => {
                position += length;
                index.complete_length = position;
            }
        }
    }
    Ok(index)
}

/// Appends one day: its header, then `compressed` (one zstd frame), synced
/// to disk. A cut-short tail from an earlier crash is trimmed first; a
/// failed write is trimmed again, so the archive always ends on a whole day.
///
/// # Errors
/// I/O errors (the archive is left as it was).
pub fn append_day(path: &Path, header: &DayHeader, compressed: &[u8]) -> io::Result<()> {
    let index = read_index(path)?;
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if index.complete_length < index.file_length {
        tracing::warn!(
            archive = %path.display(),
            trimmed = index.file_length - index.complete_length,
            "log archive: trimming an unfinished day left by an earlier stop"
        );
        file.set_len(index.complete_length)?;
    }
    let payload = serde_json::to_vec(header).map_err(io::Error::other)?;
    let mut bytes = zstd_frames::skippable_frame(HEADER_MAGIC, &payload);
    bytes.extend_from_slice(compressed);
    let written = file.write_all(&bytes).and_then(|()| file.sync_all());
    if let Err(error) = written {
        let _ = file.set_len(index.complete_length);
        return Err(error);
    }
    Ok(())
}

/// One day's text, decompressing only its frame.
///
/// # Errors
/// I/O errors, or a frame that doesn't decompress.
pub fn read_day(path: &Path, day: &ArchivedDay) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(day.frame_offset))?;
    let mut frame = vec![0u8; usize::try_from(day.header.compressed_size).unwrap_or(usize::MAX)];
    file.read_exact(&mut frame)?;
    let mut decoder = ruzstd::decoding::StreamingDecoder::new(frame.as_slice())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    let mut text = Vec::with_capacity(usize::try_from(day.header.size).unwrap_or(0));
    decoder.read_to_end(&mut text)?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(name: &str, date: &str, text: &str) -> (DayHeader, Vec<u8>) {
        let compressed = ruzstd::encoding::compress_to_vec(
            text.as_bytes(),
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        let header = DayHeader::new(
            name,
            date.parse().unwrap(),
            "2026-01-02T00:00:00Z".parse().unwrap(),
            text.as_bytes(),
            compressed.len() as u64,
        );
        (header, compressed)
    }

    #[test]
    fn days_append_and_read_back_one_at_a_time() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(ARCHIVE_NAME);
        let first_text =
            "2026-01-01T00:00:01Z  INFO first\nplain line\n2026-01-01T23:59:59Z  WARN last\n";
        let (first, first_frame) = day("denkeeper.2026-01-01.txt", "2026-01-01", first_text);
        assert_eq!(
            first.first_entry,
            Some("2026-01-01T00:00:01Z".parse().unwrap())
        );
        assert_eq!(
            first.last_entry,
            Some("2026-01-01T23:59:59Z".parse().unwrap())
        );
        append_day(&path, &first, &first_frame).unwrap();
        let (second, second_frame) = day("denkeeper.2026-01-02.txt", "2026-01-02", "day two\n");
        append_day(&path, &second, &second_frame).unwrap();

        let index = read_index(&path).unwrap();
        assert_eq!(index.days.len(), 2);
        assert_eq!(index.complete_length, index.file_length);
        assert_eq!(read_day(&path, &index.days[1]).unwrap(), b"day two\n");
        assert_eq!(
            read_day(&path, &index.days[0]).unwrap(),
            first_text.as_bytes()
        );

        // The whole file is ordinary zstd: `zstd -dc` (zstdcat) passes the
        // headers over and prints every day in order. Run where the tool is
        // installed (it is in CI and the dev container).
        if let Ok(output) = std::process::Command::new("zstd")
            .arg("-dc")
            .arg(&path)
            .output()
        {
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                output.stdout,
                [first_text.as_bytes(), b"day two\n"].concat()
            );
        }
    }

    #[test]
    fn a_cut_short_day_is_trimmed_before_the_next() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(ARCHIVE_NAME);
        let (first, first_frame) = day("a.txt", "2026-01-01", "one\n");
        append_day(&path, &first, &first_frame).unwrap();
        let whole = std::fs::metadata(&path).unwrap().len();
        // A crash mid-append: a header and half a frame.
        let (second, second_frame) = day("b.txt", "2026-01-02", &"two\n".repeat(500));
        let payload = serde_json::to_vec(&second).unwrap();
        let mut cut = zstd_frames::skippable_frame(HEADER_MAGIC, &payload);
        cut.extend_from_slice(&second_frame[..second_frame.len() / 2]);
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&cut)
            .unwrap();
        let index = read_index(&path).unwrap();
        assert_eq!((index.days.len(), index.complete_length), (1, whole));

        append_day(&path, &second, &second_frame).unwrap();
        let index = read_index(&path).unwrap();
        assert_eq!(index.days.len(), 2);
        assert_eq!(
            read_day(&path, &index.days[1]).unwrap(),
            "two\n".repeat(500).as_bytes()
        );
    }
}

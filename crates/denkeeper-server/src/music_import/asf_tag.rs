//! WMA (ASF) tags and stream properties, read from the file's header
//! objects, for the files `lofty` can't read: TagLib reads them for
//! Lidarr. Reading only; nothing is written to WMA. Blocking.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// The largest header read: the header holds the tags and any embedded
/// pictures, never the audio.
const MAX_HEADER: u64 = 64 * 1024 * 1024;

const HEADER: [u8; 16] = guid(
    0x75B2_2630,
    0x668E,
    0x11CF,
    [0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C],
);
const FILE_PROPERTIES: [u8; 16] = guid(
    0x8CAB_DCA1,
    0xA947,
    0x11CF,
    [0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65],
);
const STREAM_PROPERTIES: [u8; 16] = guid(
    0xB7DC_0791,
    0xA9B7,
    0x11CF,
    [0x8E, 0xE6, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65],
);
const AUDIO_STREAM: [u8; 16] = guid(
    0xF869_9E40,
    0x5B4D,
    0x11CF,
    [0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44, 0x2B],
);
const CONTENT_DESCRIPTION: [u8; 16] = guid(
    0x75B2_2633,
    0x668E,
    0x11CF,
    [0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C],
);
const EXTENDED_CONTENT: [u8; 16] = guid(
    0xD2D0_A440,
    0xE307,
    0x11D2,
    [0x97, 0xF0, 0x00, 0xA0, 0xC9, 0x5E, 0xA8, 0x50],
);
const HEADER_EXTENSION: [u8; 16] = guid(
    0x5FBF_03B5,
    0xA92E,
    0x11CF,
    [0x8E, 0xE3, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65],
);
const METADATA: [u8; 16] = guid(
    0xC5F8_CBEA,
    0x5BAF,
    0x4877,
    [0x84, 0x67, 0xAA, 0x8C, 0x44, 0xFA, 0x4C, 0xCA],
);
const METADATA_LIBRARY: [u8; 16] = guid(
    0x4423_1C94,
    0x9498,
    0x49D1,
    [0xA1, 0x41, 0x1D, 0x13, 0x4E, 0x45, 0x70, 0x54],
);

/// A GUID as ASF stores it: the first three fields little-endian.
const fn guid(first: u32, second: u16, third: u16, rest: [u8; 8]) -> [u8; 16] {
    let a = first.to_le_bytes();
    let b = second.to_le_bytes();
    let c = third.to_le_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], rest[0], rest[1], rest[2], rest[3],
        rest[4], rest[5], rest[6], rest[7],
    ]
}

/// An attribute's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(String),
    Number(u64),
    /// Binary data (a picture), by its length in bytes.
    Bytes(usize),
}

impl Value {
    /// The value as text: a number written out, binary data none.
    #[must_use]
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Text(text) => Some(text.clone()),
            Self::Number(number) => Some(number.to_string()),
            Self::Bytes(_) => None,
        }
    }
}

/// What a WMA file's header says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AsfTag {
    /// The Content Description object's title and author.
    pub title: Option<String>,
    pub author: Option<String>,
    /// The other attributes (`WM/AlbumTitle`, `MusicBrainz/Album Id`) by
    /// name, each value in the order stored.
    pub attributes: HashMap<String, Vec<Value>>,
    /// Seconds, the preroll taken off.
    pub duration: f64,
    /// The first audio stream's, from its format.
    pub channels: u16,
    /// Hz.
    pub sample_rate: u32,
    /// kbps.
    pub bitrate: u32,
    pub bits: u16,
}

impl AsfTag {
    /// The attribute's non-empty text values.
    #[must_use]
    pub fn texts(&self, name: &str) -> Vec<String> {
        self.attributes
            .get(name)
            .into_iter()
            .flatten()
            .filter_map(Value::text)
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
            .collect()
    }

    /// The attribute's first non-empty text value.
    #[must_use]
    pub fn first(&self, name: &str) -> Option<String> {
        self.texts(name).into_iter().next()
    }

    /// Bytes of the first binary value of the attribute.
    #[must_use]
    pub fn bytes(&self, name: &str) -> Option<usize> {
        self.attributes
            .get(name)?
            .iter()
            .find_map(|value| match value {
                Value::Bytes(length) => Some(*length),
                _ => None,
            })
    }
}

/// Whether the file starts as an ASF file does.
#[must_use]
pub fn is_asf(path: &Path) -> bool {
    let mut start = [0u8; 16];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut start))
        .is_ok_and(|()| start == HEADER)
}

/// Reads the file's header objects.
///
/// # Errors
/// The file can't be read, isn't ASF, or its header is cut short or
/// larger than [`MAX_HEADER`].
pub fn read(path: &Path) -> std::io::Result<AsfTag> {
    let invalid =
        |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned());
    let mut file = File::open(path)?;
    let mut start = [0u8; 30];
    file.read_exact(&mut start)?;
    if start[..16] != HEADER {
        return Err(invalid("not an ASF file"));
    }
    let size = u64_at(&start, 16).unwrap_or(0);
    if !(30..=MAX_HEADER).contains(&size) {
        return Err(invalid("an ASF header of an impossible size"));
    }
    let count = u32_at(&start, 24).unwrap_or(0);
    let mut header = vec![0u8; usize::try_from(size - 30).map_err(|_| invalid("too large"))?];
    file.read_exact(&mut header)?;
    let mut tag = AsfTag::default();
    for (id, body) in objects(&header).take(usize::try_from(count).unwrap_or(usize::MAX)) {
        read_object(&mut tag, id, body);
    }
    Ok(tag)
}

/// The objects laid end to end in `data`, each its GUID and body; stops
/// at one whose size doesn't fit.
fn objects(data: &[u8]) -> impl Iterator<Item = ([u8; 16], &[u8])> {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        let id: [u8; 16] = data.get(at..at + 16)?.try_into().ok()?;
        let size = usize::try_from(u64_at(data, at + 16)?).ok()?;
        let body = data.get(at + 24..at.checked_add(size)?)?;
        at += size;
        Some((id, body))
    })
}

fn read_object(tag: &mut AsfTag, id: [u8; 16], body: &[u8]) {
    match id {
        FILE_PROPERTIES => {
            // 100 ns units, then the preroll in ms.
            if let (Some(play), Some(preroll)) = (u64_at(body, 40), u64_at(body, 56)) {
                tag.duration = (play as f64 / 1e7 - preroll as f64 / 1e3).max(0.0);
            }
        }
        STREAM_PROPERTIES => read_stream(tag, body),
        CONTENT_DESCRIPTION => read_description(tag, body),
        EXTENDED_CONTENT => read_extended(tag, body),
        HEADER_EXTENSION => {
            // A reserved GUID and field, the data's size, then objects.
            if let Some(data) = body.get(22..) {
                for (inner, inner_body) in objects(data) {
                    if inner == METADATA || inner == METADATA_LIBRARY {
                        read_metadata(tag, inner_body);
                    }
                }
            }
        }
        _ => {}
    }
}

/// The first audio stream's `WAVEFORMATEX`.
fn read_stream(tag: &mut AsfTag, body: &[u8]) {
    if tag.sample_rate != 0 || body.get(..16) != Some(&AUDIO_STREAM[..]) {
        return;
    }
    let format = 54;
    tag.channels = u16_at(body, format + 2).unwrap_or(0);
    tag.sample_rate = u32_at(body, format + 4).unwrap_or(0);
    tag.bitrate = u32_at(body, format + 8).map_or(0, |bytes| bytes.saturating_mul(8) / 1000);
    tag.bits = u16_at(body, format + 14).unwrap_or(0);
}

fn read_description(tag: &mut AsfTag, body: &[u8]) {
    let lengths: Vec<usize> = (0..5)
        .map(|index| usize::from(u16_at(body, index * 2).unwrap_or(0)))
        .collect();
    let mut at = 10;
    let mut field = |length: usize| {
        let text = body.get(at..at + length).map(utf16);
        at += length;
        text.filter(|text| !text.trim().is_empty())
    };
    tag.title = field(lengths[0]);
    tag.author = field(lengths[1]);
}

fn read_extended(tag: &mut AsfTag, body: &[u8]) {
    let count = u16_at(body, 0).unwrap_or(0);
    let mut at = 2;
    for _ in 0..count {
        let Some(name_length) = u16_at(body, at).map(usize::from) else {
            return;
        };
        let Some(name) = body.get(at + 2..at + 2 + name_length).map(utf16) else {
            return;
        };
        at += 2 + name_length;
        let (Some(kind), Some(length)) = (u16_at(body, at), u16_at(body, at + 2)) else {
            return;
        };
        let length = usize::from(length);
        let Some(data) = body.get(at + 4..at + 4 + length) else {
            return;
        };
        at += 4 + length;
        add(tag, name, kind, data);
    }
}

/// The Metadata and Metadata Library objects' records.
fn read_metadata(tag: &mut AsfTag, body: &[u8]) {
    let count = u16_at(body, 0).unwrap_or(0);
    let mut at = 2;
    for _ in 0..count {
        let (Some(name_length), Some(kind), Some(length)) = (
            u16_at(body, at + 4),
            u16_at(body, at + 6),
            u32_at(body, at + 8),
        ) else {
            return;
        };
        let name_length = usize::from(name_length);
        let Ok(length) = usize::try_from(length) else {
            return;
        };
        let start = at + 12;
        let Some(name) = body.get(start..start + name_length).map(utf16) else {
            return;
        };
        let Some(data) = body.get(start + name_length..start + name_length + length) else {
            return;
        };
        at = start + name_length + length;
        add(tag, name, kind, data);
    }
}

fn add(tag: &mut AsfTag, name: String, kind: u16, data: &[u8]) {
    let value = match kind {
        0 => Value::Text(utf16(data)),
        1 => Value::Bytes(data.len()),
        // BOOL is 4 bytes here, 2 in the metadata objects.
        2 | 3 | 5 => Value::Number(match data.len() {
            2 => u64::from(u16_at(data, 0).unwrap_or(0)),
            _ => u64::from(u32_at(data, 0).unwrap_or(0)),
        }),
        4 => Value::Number(u64_at(data, 0).unwrap_or(0)),
        _ => return,
    };
    tag.attributes.entry(name).or_default().push(value);
}

/// UTF-16LE text, its terminating nulls dropped.
fn utf16(data: &[u8]) -> String {
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
        .trim_end_matches('\0')
        .to_owned()
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn object(id: [u8; 16], body: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_vec();
        bytes.extend_from_slice(&(body.len() as u64 + 24).to_le_bytes());
        bytes.extend_from_slice(body);
        bytes
    }

    fn wide(text: &str) -> Vec<u8> {
        let mut bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        bytes.extend_from_slice(&[0, 0]);
        bytes
    }

    fn attribute(name: &str, kind: u16, data: &[u8]) -> Vec<u8> {
        let name = wide(name);
        let mut bytes = (name.len() as u16).to_le_bytes().to_vec();
        bytes.extend_from_slice(&name);
        bytes.extend_from_slice(&kind.to_le_bytes());
        bytes.extend_from_slice(&(data.len() as u16).to_le_bytes());
        bytes.extend_from_slice(data);
        bytes
    }

    /// A WMA header as Windows Media Player writes one, with `objects`,
    /// then a byte of "audio".
    fn file(objects: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = objects.concat();
        let mut bytes = HEADER.to_vec();
        bytes.extend_from_slice(&(body.len() as u64 + 30).to_le_bytes());
        bytes.extend_from_slice(&(objects.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&[1, 2]);
        bytes.extend_from_slice(&body);
        bytes.push(0);
        bytes
    }

    fn sample() -> Vec<u8> {
        let title = wide("It's a Long Way to the Top");
        let author = wide("AC/DC");
        let mut description = Vec::new();
        for length in [title.len(), author.len(), 0, 0, 0] {
            description.extend_from_slice(&(length as u16).to_le_bytes());
        }
        description.extend_from_slice(&title);
        description.extend_from_slice(&author);
        let mut extended = 5u16.to_le_bytes().to_vec();
        extended.extend(attribute("WM/AlbumTitle", 0, &wide("High Voltage")));
        extended.extend(attribute("WM/AlbumArtist", 0, &wide("AC/DC")));
        extended.extend(attribute("WM/TrackNumber", 3, &1u32.to_le_bytes()));
        extended.extend(attribute("WM/Year", 0, &wide("1976")));
        extended.extend(attribute("WM/Picture", 1, &[0; 40]));
        let mut properties = vec![0u8; 80];
        properties[40..48].copy_from_slice(&3_172_440_000u64.to_le_bytes());
        properties[56..64].copy_from_slice(&1_700u64.to_le_bytes());
        let mut stream = AUDIO_STREAM.to_vec();
        stream.extend_from_slice(&[0; 38]);
        stream.extend_from_slice(&0x0161u16.to_le_bytes());
        stream.extend_from_slice(&2u16.to_le_bytes());
        stream.extend_from_slice(&44_100u32.to_le_bytes());
        stream.extend_from_slice(&16_000u32.to_le_bytes());
        stream.extend_from_slice(&[0; 2]);
        stream.extend_from_slice(&16u16.to_le_bytes());
        let mut library = 1u16.to_le_bytes().to_vec();
        let name = wide("MusicBrainz/Album Id");
        let id = wide("9a1b3f0a-0000-4000-8000-000000000001");
        library.extend_from_slice(&[0; 4]);
        library.extend_from_slice(&(name.len() as u16).to_le_bytes());
        library.extend_from_slice(&0u16.to_le_bytes());
        library.extend_from_slice(&(id.len() as u32).to_le_bytes());
        library.extend_from_slice(&name);
        library.extend_from_slice(&id);
        let mut extension = vec![0u8; 18];
        let inner = object(METADATA_LIBRARY, &library);
        extension.extend_from_slice(&(inner.len() as u32).to_le_bytes());
        extension.extend(inner);
        file(&[
            object(FILE_PROPERTIES, &properties),
            object(STREAM_PROPERTIES, &stream),
            object(CONTENT_DESCRIPTION, &description),
            object(EXTENDED_CONTENT, &extended),
            object(HEADER_EXTENSION, &extension),
        ])
    }

    #[test]
    fn guids_are_asfs() {
        let hex = |id: [u8; 16]| {
            id.iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        };
        // As they stand in a Windows Media Player file.
        for (id, stored) in [
            (HEADER, "3026b2758e66cf11a6d900aa0062ce6c"),
            (FILE_PROPERTIES, "a1dcab8c47a9cf118ee400c00c205365"),
            (STREAM_PROPERTIES, "9107dcb7b7a9cf118ee600c00c205365"),
            (AUDIO_STREAM, "409e69f84d5bcf11a8fd00805f5c442b"),
            (CONTENT_DESCRIPTION, "3326b2758e66cf11a6d900aa0062ce6c"),
            (EXTENDED_CONTENT, "40a4d0d207e3d21197f000a0c95ea850"),
            (HEADER_EXTENSION, "b503bf5f2ea9cf118ee300c00c205365"),
            (METADATA, "eacbf8c5af5b77488467aa8c44fa4cca"),
            (METADATA_LIBRARY, "941c23449894d149a1411d134e457054"),
        ] {
            assert_eq!(hex(id), stored, "a GUID as stored");
        }
    }

    #[test]
    fn reads_a_wma_files_tags_and_stream() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("01.wma");
        std::fs::write(&path, sample()).unwrap();
        assert!(is_asf(&path), "an ASF file");
        let tag = read(&path).unwrap();
        assert_eq!(tag.title.as_deref(), Some("It's a Long Way to the Top"));
        assert_eq!(tag.author.as_deref(), Some("AC/DC"));
        assert_eq!(tag.first("WM/AlbumTitle").as_deref(), Some("High Voltage"));
        assert_eq!(tag.first("WM/AlbumArtist").as_deref(), Some("AC/DC"));
        assert_eq!(tag.first("WM/TrackNumber").as_deref(), Some("1"));
        assert_eq!(tag.first("WM/Year").as_deref(), Some("1976"));
        assert_eq!(tag.bytes("WM/Picture"), Some(40));
        assert_eq!(
            tag.first("MusicBrainz/Album Id").as_deref(),
            Some("9a1b3f0a-0000-4000-8000-000000000001"),
            "the Metadata Library object's records are read too"
        );
        assert!(
            (tag.duration - 315.544).abs() < 0.001,
            "the play duration less the preroll: {}",
            tag.duration
        );
        assert_eq!(
            (tag.channels, tag.sample_rate, tag.bitrate, tag.bits),
            (2, 44_100, 128, 16)
        );
    }

    #[test]
    fn a_cut_or_foreign_file_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("01.wma");
        let whole = sample();
        std::fs::write(&path, &whole[..100]).unwrap();
        assert!(read(&path).is_err(), "a header cut short is refused");
        std::fs::write(&path, b"fLaC and then some more bytes than thirty").unwrap();
        assert!(!is_asf(&path), "not ASF");
        assert!(read(&path).is_err(), "not ASF: refused");
        let mut broken = whole;
        // An object claiming more than the header holds: reading stops
        // there without panicking.
        broken[30 + 16..30 + 24].copy_from_slice(&u64::MAX.to_le_bytes());
        std::fs::write(&path, &broken).unwrap();
        assert_eq!(
            read(&path).unwrap(),
            AsfTag::default(),
            "nothing past it read"
        );
    }
}

//! Zstandard frame layout (RFC 8878): finding where a frame ends without
//! decompressing it, and skippable frames, which zstd tools pass over.

use std::io::{self, Read};

/// A zstd data frame's magic number.
pub const FRAME_MAGIC: u32 = 0xFD2F_B528;
/// The skippable frame magic the archive's day headers use (RFC 8878
/// allows 0x184D2A50 to 0x184D2A5F; decoders skip all of them).
pub const HEADER_MAGIC: u32 = 0x184D_2A5E;

fn is_skippable(magic: u32) -> bool {
    magic & 0xFFFF_FFF0 == 0x184D_2A50
}

/// What starts at a position in a stream of frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// A skippable frame: its magic and its payload.
    Skippable { magic: u32, payload: Vec<u8> },
    /// A data frame of this many bytes in total.
    Data { length: u64 },
}

/// Reads the next frame from `reader`: a skippable frame's payload, or a
/// data frame's length (its bytes are consumed). `Ok(None)` at a clean end;
/// `UnexpectedEof` when a frame is cut short.
///
/// # Errors
/// I/O errors, a frame cut short, or bytes that aren't a frame.
pub fn next_frame(reader: &mut impl Read) -> io::Result<Option<Frame>> {
    let mut magic = [0u8; 4];
    match read_some(reader, &mut magic)? {
        0 => return Ok(None),
        4 => {}
        _ => return Err(io::ErrorKind::UnexpectedEof.into()),
    }
    let magic = u32::from_le_bytes(magic);
    if is_skippable(magic) {
        let size = u32::from_le_bytes(read_array(reader)?);
        let mut payload = vec![0u8; usize::try_from(size).unwrap_or(usize::MAX)];
        reader.read_exact(&mut payload)?;
        return Ok(Some(Frame::Skippable { magic, payload }));
    }
    if magic != FRAME_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a zstd frame",
        ));
    }
    let [descriptor] = read_array::<1>(reader)?;
    let content_size_flag = descriptor >> 6;
    let single_segment = descriptor & 0x20 != 0;
    let checksum = descriptor & 0x04 != 0;
    let dictionary_id_size = match descriptor & 0x03 {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    };
    let content_size_size = match content_size_flag {
        0 => u64::from(single_segment),
        1 => 2,
        2 => 4,
        _ => 8,
    };
    let header = u64::from(!single_segment) + dictionary_id_size + content_size_size;
    skip(reader, header)?;
    let mut length = 4 + 1 + header;
    loop {
        let block = read_array::<3>(reader)?;
        let value = u32::from_le_bytes([block[0], block[1], block[2], 0]);
        let last = value & 1 != 0;
        let size = u64::from(value >> 3);
        let stored = match (value >> 1) & 0x03 {
            0 | 2 => size,
            1 => 1,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "reserved block type",
                ));
            }
        };
        skip(reader, stored)?;
        length += 3 + stored;
        if last {
            break;
        }
    }
    if checksum {
        skip(reader, 4)?;
        length += 4;
    }
    Ok(Some(Frame::Data { length }))
}

/// A skippable frame holding `payload`.
pub fn skippable_frame(magic: u32, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(8 + payload.len());
    frame.extend_from_slice(&magic.to_le_bytes());
    let size = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    frame.extend_from_slice(&size.to_le_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// Fills as much of `buffer` as the stream has; 0 means it was at the end.
fn read_some(reader: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

fn read_array<const N: usize>(reader: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn skip(reader: &mut impl Read, count: u64) -> io::Result<()> {
    let copied = io::copy(&mut reader.take(count), &mut io::sink())?;
    if copied == count {
        Ok(())
    } else {
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compressed(text: &[u8]) -> Vec<u8> {
        ruzstd::encoding::compress_to_vec(text, ruzstd::encoding::CompressionLevel::Fastest)
    }

    #[test]
    fn frames_are_measured_without_decompressing() {
        let first = compressed(&b"2026-01-01T00:00:00Z INFO hello\n".repeat(5000));
        let second = compressed(b"short");
        let header = skippable_frame(HEADER_MAGIC, b"{\"name\":\"x\"}");
        let stream: Vec<u8> = [header, first.clone(), second.clone()].concat();
        let mut reader = stream.as_slice();
        assert_eq!(
            next_frame(&mut reader).unwrap(),
            Some(Frame::Skippable {
                magic: HEADER_MAGIC,
                payload: b"{\"name\":\"x\"}".to_vec()
            })
        );
        assert_eq!(
            next_frame(&mut reader).unwrap(),
            Some(Frame::Data {
                length: first.len() as u64
            })
        );
        assert_eq!(
            next_frame(&mut reader).unwrap(),
            Some(Frame::Data {
                length: second.len() as u64
            })
        );
        assert_eq!(next_frame(&mut reader).unwrap(), None);
    }

    #[test]
    fn a_cut_frame_is_noticed() {
        let frame = compressed(&b"abc".repeat(1000));
        let mut reader = &frame[..frame.len() - 2];
        assert_eq!(
            next_frame(&mut reader).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}

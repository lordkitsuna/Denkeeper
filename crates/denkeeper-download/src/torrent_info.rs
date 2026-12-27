//! Info hashes: from a torrent file's bencoded `info` dictionary (SHA-1, as
//! upstream's `TorrentFileInfoReader` through MonoTorrent) or from a magnet
//! link's `xt=urn:btih:`.

use sha1::Digest;
use sha1::Sha1;

/// Why a torrent's hash couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TorrentInfoError {
    #[error("not a torrent file: {0}")]
    Bencode(&'static str),
    #[error("the torrent file has no info dictionary")]
    NoInfo,
    #[error("the magnet link has no BitTorrent v1 info hash")]
    NoMagnetHash,
}

/// The upper-case hex SHA-1 of the torrent's `info` dictionary, as it
/// appears in the file.
pub fn info_hash_from_torrent(data: &[u8]) -> Result<String, TorrentInfoError> {
    if data.first() != Some(&b'd') {
        return Err(TorrentInfoError::Bencode(
            "the top level is not a dictionary",
        ));
    }
    let mut position = 1;
    while data.get(position) != Some(&b'e') {
        let (key, after_key) = read_string(data, position)?;
        let end = skip_value(data, after_key)?;
        if key == b"info" {
            return Ok(hex(&Sha1::digest(&data[after_key..end])));
        }
        position = end;
    }
    Err(TorrentInfoError::NoInfo)
}

/// The torrent's file paths (upstream's `GetFileNamesFromTorrentFile`):
/// `name` for a single-file torrent, else `name/path…` for each of
/// `files`. Names that aren't UTF-8 are read lossily.
pub fn file_names_from_torrent(data: &[u8]) -> Result<Vec<String>, TorrentInfoError> {
    let (start, _) = info_bounds(data)?;
    let mut name = String::new();
    let mut files = Vec::new();
    let mut position = start + 1;
    while data.get(position) != Some(&b'e') {
        let (key, after_key) = read_string(data, position)?;
        let end = skip_value(data, after_key)?;
        match key {
            b"name" => {
                name = String::from_utf8_lossy(read_string(data, after_key)?.0).into_owned();
            }
            b"files" => files = file_paths(data, after_key)?,
            _ => {}
        }
        position = end;
    }
    if files.is_empty() {
        return Ok(vec![name]);
    }
    Ok(files
        .into_iter()
        .map(|path| {
            if name.is_empty() {
                path
            } else {
                format!("{name}/{path}")
            }
        })
        .collect())
}

/// The `info` dictionary's start and end.
fn info_bounds(data: &[u8]) -> Result<(usize, usize), TorrentInfoError> {
    if data.first() != Some(&b'd') {
        return Err(TorrentInfoError::Bencode(
            "the top level is not a dictionary",
        ));
    }
    let mut position = 1;
    while data.get(position) != Some(&b'e') {
        let (key, after_key) = read_string(data, position)?;
        let end = skip_value(data, after_key)?;
        if key == b"info" {
            if data.get(after_key) != Some(&b'd') {
                return Err(TorrentInfoError::Bencode("info is not a dictionary"));
            }
            return Ok((after_key, end));
        }
        position = end;
    }
    Err(TorrentInfoError::NoInfo)
}

/// `files`: a list of dictionaries whose `path` is a list of strings.
fn file_paths(data: &[u8], list: usize) -> Result<Vec<String>, TorrentInfoError> {
    if data.get(list) != Some(&b'l') {
        return Err(TorrentInfoError::Bencode("files is not a list"));
    }
    let mut paths = Vec::new();
    let mut entry = list + 1;
    while data.get(entry) != Some(&b'e') {
        if data.get(entry) != Some(&b'd') {
            return Err(TorrentInfoError::Bencode("a file is not a dictionary"));
        }
        let entry_end = skip_value(data, entry)?;
        let mut position = entry + 1;
        while data.get(position) != Some(&b'e') {
            let (key, after_key) = read_string(data, position)?;
            let end = skip_value(data, after_key)?;
            if key == b"path" && data.get(after_key) == Some(&b'l') {
                let mut parts = Vec::new();
                let mut part = after_key + 1;
                while data.get(part) != Some(&b'e') {
                    let (text, next) = read_string(data, part)?;
                    parts.push(String::from_utf8_lossy(text).into_owned());
                    part = next;
                }
                paths.push(parts.join("/"));
            }
            position = end;
        }
        entry = entry_end;
    }
    Ok(paths)
}

/// The upper-case hex v1 info hash of a magnet link (40 hex digits or 32
/// base32 characters after `xt=urn:btih:`).
pub fn info_hash_from_magnet(url: &str) -> Result<String, TorrentInfoError> {
    let query = url.split_once('?').map_or("", |(_, query)| query);
    for pair in query.split('&') {
        let Some(value) = pair.strip_prefix("xt=") else {
            continue;
        };
        let value = value.replace("%3A", ":").replace("%3a", ":");
        let lower = value.to_ascii_lowercase();
        let Some(hash) = lower.strip_prefix("urn:btih:") else {
            continue;
        };
        let hash = &value[value.len() - hash.len()..];
        if hash.len() == 40 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(hash.to_ascii_uppercase());
        }
        if hash.len() == 32
            && let Some(bytes) = base32(hash)
        {
            return Ok(hex(&bytes));
        }
    }
    Err(TorrentInfoError::NoMagnetHash)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02X}"));
    }
    out
}

/// RFC 4648 base32 without padding, any letter case.
fn base32(text: &str) -> Option<Vec<u8>> {
    let mut bits: u64 = 0;
    let mut count = 0;
    let mut out = Vec::with_capacity(text.len() * 5 / 8);
    for c in text.chars() {
        let value = match c.to_ascii_uppercase() {
            letter @ 'A'..='Z' => u64::from(letter as u8 - b'A'),
            digit @ '2'..='7' => u64::from(digit as u8 - b'2' + 26),
            _ => return None,
        };
        bits = (bits << 5) | value;
        count += 5;
        if count >= 8 {
            count -= 8;
            out.push(u8::try_from((bits >> count) & 0xff).ok()?);
        }
    }
    Some(out)
}

/// A byte string at `position`: its bytes and where the next value starts.
fn read_string(data: &[u8], position: usize) -> Result<(&[u8], usize), TorrentInfoError> {
    let colon = data[position..]
        .iter()
        .position(|byte| *byte == b':')
        .map(|offset| position + offset)
        .ok_or(TorrentInfoError::Bencode("a string has no length"))?;
    let length: usize = std::str::from_utf8(&data[position..colon])
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or(TorrentInfoError::Bencode("a string length is not a number"))?;
    let start = colon + 1;
    let end = start
        .checked_add(length)
        .filter(|end| *end <= data.len())
        .ok_or(TorrentInfoError::Bencode("a string runs past the end"))?;
    Ok((&data[start..end], end))
}

/// Where the value starting at `position` ends. A loop with a count of
/// the lists and dictionaries open, not recursion: a torrent is remote
/// input, and one nested deeply enough would overflow the stack.
fn skip_value(data: &[u8], position: usize) -> Result<usize, TorrentInfoError> {
    let mut next = position;
    let mut open = 0usize;
    loop {
        next = match data.get(next) {
            Some(b'i') => data[next..]
                .iter()
                .position(|byte| *byte == b'e')
                .map(|offset| next + offset + 1)
                .ok_or(TorrentInfoError::Bencode("an integer has no end"))?,
            Some(b'l' | b'd') => {
                open += 1;
                next + 1
            }
            Some(b'e') if open > 0 => {
                open -= 1;
                next + 1
            }
            Some(b'0'..=b'9') => read_string(data, next).map(|(_, end)| end)?,
            None if open > 0 => {
                return Err(TorrentInfoError::Bencode("a list or dictionary has no end"));
            }
            _ => return Err(TorrentInfoError::Bencode("unexpected byte")),
        };
        if open == 0 {
            return Ok(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnet_hashes_in_hex_and_base32() {
        // Upstream's TransmissionFixture case: base32 to hex.
        assert_eq!(
            info_hash_from_magnet("magnet:?xt=urn:btih:ZPBPA2P6ROZPKRHK44D5OW6NHXU5Z6KR&tr=udp")
                .as_deref(),
            Ok("CBC2F069FE8BB2F544EAE707D75BCD3DE9DCF951"),
            "base32"
        );
        assert_eq!(
            info_hash_from_magnet(
                "magnet:?dn=x&xt=urn:btih:9fb267cff5ae5603f07a347676ec3bf3e35f75e1"
            )
            .as_deref(),
            Ok("9FB267CFF5AE5603F07A347676EC3BF3E35F75E1"),
            "hex, upper-cased"
        );
        assert_eq!(
            info_hash_from_magnet("magnet:?dn=x"),
            Err(TorrentInfoError::NoMagnetHash),
            "none"
        );
    }

    #[test]
    fn torrent_file_names_single_and_multi() {
        let single = b"d4:infod6:lengthi12e4:name5:a.mkvee";
        assert_eq!(
            file_names_from_torrent(single),
            Ok(vec!["a.mkv".to_owned()])
        );
        let multi = b"d4:infod5:filesld6:lengthi1e4:pathl4:Subs5:a.srteed6:lengthi2e4:pathl5:b.exeeee4:name4:Showee";
        assert_eq!(
            file_names_from_torrent(multi),
            Ok(vec!["Show/Subs/a.srt".to_owned(), "Show/b.exe".to_owned()])
        );
        assert!(
            file_names_from_torrent(b"d3:fooi1ee").is_err(),
            "a torrent without an info dictionary is refused"
        );
    }

    #[test]
    fn torrent_hash_is_the_info_dictionary_digest() {
        let info =
            b"d6:lengthi12e4:name5:a.mkv12:piece lengthi16384e6:pieces20:aaaaaaaaaaaaaaaaaaaae";
        let mut torrent = b"d8:announce14:http://tracker4:info".to_vec();
        torrent.extend_from_slice(info);
        torrent.push(b'e');
        assert_eq!(
            info_hash_from_torrent(&torrent),
            Ok(hex(&Sha1::digest(info))),
            "SHA-1 of the info bytes as they are"
        );
        assert_eq!(
            info_hash_from_torrent(b"d3:fooi1ee"),
            Err(TorrentInfoError::NoInfo),
            "no info"
        );
        assert!(info_hash_from_torrent(b"<html>").is_err(), "not bencode");
        assert!(info_hash_from_torrent(b"d4:info").is_err(), "truncated");
    }

    #[test]
    fn deep_nesting_is_an_error_not_a_crash() {
        // A remote torrent nested a million levels deep: recursion
        // would have overflowed the stack and aborted the process.
        let mut torrent = b"d4:info".to_vec();
        torrent.extend(std::iter::repeat_n(b'l', 1_000_000));
        assert_eq!(
            info_hash_from_torrent(&torrent),
            Err(TorrentInfoError::Bencode("a list or dictionary has no end"))
        );
        let mut closed = b"d4:info".to_vec();
        closed.extend(std::iter::repeat_n(b'l', 1_000_000));
        closed.extend(std::iter::repeat_n(b'e', 1_000_001));
        assert!(info_hash_from_torrent(&closed).is_ok(), "deep but whole");
    }
}

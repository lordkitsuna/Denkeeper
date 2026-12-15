//! Upstream's `HashConverter.GetHashInt31`: ids made from text (backups,
//! manual import items), so they match the ids upstream gives the same
//! things.

use sha1::{Digest, Sha1};

/// The first four bytes of the text's SHA-1, little-endian, without the
/// sign bit.
#[must_use]
pub fn hash_int31(text: &str) -> i32 {
    let hash = Sha1::digest(text.as_bytes());
    i32::from_le_bytes([hash[0], hash[1], hash[2], hash[3]]) & 0x7fff_ffff
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_positive_and_stable() {
        let id = hash_int31("/downloads/Show.S01E01.mkv");
        assert!(id >= 0, "{id}");
        assert_eq!(id, hash_int31("/downloads/Show.S01E01.mkv"));
        assert_ne!(id, hash_int31("/downloads/Show.S01E02.mkv"));
    }
}

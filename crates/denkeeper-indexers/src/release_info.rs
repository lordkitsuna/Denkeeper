//! [`ReleaseInfo`]: one release from an indexer feed (upstream's
//! `ReleaseInfo` and `TorrentInfo`).

use chrono::DateTime;
use chrono::Utc;
use denkeeper_parser::language::Language;

#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseInfo {
    pub guid: String,
    pub title: String,
    /// Bytes; 0 when the feed doesn't say.
    pub size: i64,
    pub download_url: Option<String>,
    pub info_url: Option<String>,
    pub comment_url: Option<String>,
    pub publish_date: DateTime<Utc>,
    pub languages: Vec<Language>,
    /// The same languages as Radarr reads them: its ids.
    pub movie_languages: Vec<i32>,
    /// 0 when the feed doesn't say, as upstream.
    pub tvdb_id: i32,
    pub tvrage_id: i32,
    /// Radarr's: the feed's `tmdbid`, 0 when none.
    pub tmdb_id: i32,
    pub imdb_id: Option<String>,
    pub indexer_flags: IndexerFlags,
    pub protocol: DownloadProtocol,
    /// Lower-case hex, torrents only.
    pub info_hash: Option<String>,
    pub magnet_url: Option<String>,
    pub seeders: Option<i32>,
    pub peers: Option<i32>,
}

/// Upstream's `DownloadProtocol` for releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadProtocol {
    Usenet,
    Torrent,
}

impl DownloadProtocol {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Usenet => "usenet",
            Self::Torrent => "torrent",
        }
    }
}

/// Upstream's `IndexerFlags` bit set; the API sends the number.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexerFlags(pub i32);

/// Sonarr's flag and Radarr's number for it.
const RADARR_BITS: [(i32, i32); 8] = [
    (IndexerFlags::FREELEECH, 1),
    (IndexerFlags::HALFLEECH, 2),
    (IndexerFlags::DOUBLE_UPLOAD, 4),
    (IndexerFlags::INTERNAL, 32),
    (IndexerFlags::SCENE, 128),
    (IndexerFlags::FREELEECH_75, 256),
    (IndexerFlags::FREELEECH_25, 512),
    (IndexerFlags::NUKED, 2048),
];

impl IndexerFlags {
    pub const FREELEECH: i32 = 1;
    pub const HALFLEECH: i32 = 2;
    pub const DOUBLE_UPLOAD: i32 = 4;
    pub const INTERNAL: i32 = 8;
    pub const SCENE: i32 = 16;
    pub const FREELEECH_75: i32 = 32;
    pub const FREELEECH_25: i32 = 64;
    pub const NUKED: i32 = 128;
    pub const SUBTITLES: i32 = 256;

    #[must_use]
    pub fn contains(self, flag: i32) -> bool {
        self.0 & flag == flag
    }

    /// The same flags as Radarr numbers them (its `IndexerFlags`: internal
    /// 32, scene 128, freeleech 75 and 25 at 256 and 512, nuked 2048); its
    /// feeds read them alike, and Radarr has no subtitles flag.
    #[must_use]
    pub fn radarr_bits(self) -> i32 {
        RADARR_BITS
            .iter()
            .filter(|(sonarr, _)| self.contains(*sonarr))
            .map(|(_, radarr)| radarr)
            .sum()
    }

    /// Radarr's bits back (a pushed release's); its tracker-only flags
    /// (PTP's golden and approved, AHD's internal and user release) have no
    /// counterpart and are dropped (D137).
    #[must_use]
    pub fn from_radarr_bits(bits: i32) -> Self {
        Self(
            RADARR_BITS
                .iter()
                .filter(|(_, radarr)| bits & radarr == *radarr)
                .map(|(sonarr, _)| sonarr)
                .sum(),
        )
    }

    pub(crate) fn insert(&mut self, flag: i32) {
        self.0 |= flag;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radarr_numbers_read_back() {
        let flags = IndexerFlags::from_radarr_bits(1 | 8 | 128);
        assert!(flags.contains(IndexerFlags::FREELEECH));
        assert!(flags.contains(IndexerFlags::SCENE));
        assert_eq!(flags.radarr_bits(), 129, "PTP golden has no counterpart");
    }

    #[test]
    fn flags_read_as_radarr_numbers_them() {
        let mut flags = IndexerFlags::default();
        flags.insert(IndexerFlags::FREELEECH);
        flags.insert(IndexerFlags::INTERNAL);
        flags.insert(IndexerFlags::SCENE);
        flags.insert(IndexerFlags::SUBTITLES);
        assert_eq!(flags.radarr_bits(), 1 + 32 + 128);
        let mut nuked = IndexerFlags::default();
        nuked.insert(IndexerFlags::NUKED);
        nuked.insert(IndexerFlags::FREELEECH_25);
        assert_eq!(nuked.radarr_bits(), 2048 + 512);
    }
}

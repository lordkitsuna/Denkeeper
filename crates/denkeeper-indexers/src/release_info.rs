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
    /// 0 when the feed doesn't say, as upstream.
    pub tvdb_id: i32,
    pub tvrage_id: i32,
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

    pub(crate) fn insert(&mut self, flag: i32) {
        self.0 |= flag;
    }
}

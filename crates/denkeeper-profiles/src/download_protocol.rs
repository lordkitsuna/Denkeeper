//! [`DownloadProtocol`]: usenet or torrent, one type for the indexers'
//! releases, the download clients and the tracked downloads.

use std::fmt;
use std::str::FromStr;

/// Upstream's `DownloadProtocol`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadProtocol {
    Usenet,
    Torrent,
}

impl DownloadProtocol {
    /// The API's spelling, as the database stores it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Usenet => "usenet",
            Self::Torrent => "torrent",
        }
    }
}

impl FromStr for DownloadProtocol {
    type Err = UnknownProtocol;

    /// The spelling [`as_str`](Self::as_str) writes; nothing else.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "usenet" => Ok(Self::Usenet),
            "torrent" => Ok(Self::Torrent),
            _ => Err(UnknownProtocol(text.to_owned())),
        }
    }
}

/// A protocol neither [`DownloadProtocol`] is spelled as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownProtocol(pub String);

impl fmt::Display for UnknownProtocol {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "unknown download protocol {:?}", self.0)
    }
}

impl std::error::Error for UnknownProtocol {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_protocol_reads_back_as_it_is_spelled() {
        for protocol in [DownloadProtocol::Usenet, DownloadProtocol::Torrent] {
            assert_eq!(
                protocol.as_str().parse::<DownloadProtocol>(),
                Ok(protocol),
                "{protocol:?}"
            );
        }
        assert_eq!(
            "Torrent".parse::<DownloadProtocol>(),
            Err(UnknownProtocol("Torrent".to_owned())),
            "the API's spelling only"
        );
    }
}

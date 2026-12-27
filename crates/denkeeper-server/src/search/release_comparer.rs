//! Upstream's `ReleaseComparer` and `BlocklistService.Blocklisted` (Sonarr's
//! and Radarr's are the same; D136): whether a blocklisted or grabbed
//! release is the one in hand, and upstream's `AddHistory`: when a release
//! in a search's results was grabbed.

use chrono::{DateTime, Duration, Utc};
use denkeeper_db::history::HistoryEventType;
use denkeeper_db::movies::MovieHistoryEvent;
use denkeeper_indexers::{DownloadProtocol, ReleaseInfo};
use serde_json::Value;

/// Upstream's `ReleaseComparerModel`: what a blocklist or history row says
/// of the release it recorded.
#[derive(Debug, Clone, Copy, Default)]
pub struct Recorded<'a> {
    pub title: &'a str,
    /// `usenet` or `torrent`.
    pub protocol: &'a str,
    pub indexer: Option<&'a str>,
    pub published_date: Option<DateTime<Utc>>,
    /// Bytes; 0 when unknown.
    pub size: i64,
    pub torrent_info_hash: Option<&'a str>,
}

fn has_same_indexer(item: &Recorded<'_>, indexer: &str) -> bool {
    item.indexer
        .is_none_or(|known| known.trim().is_empty() || known.eq_ignore_ascii_case(indexer))
}

fn has_same_published_date(item: &Recorded<'_>, published: DateTime<Utc>) -> bool {
    item.published_date.is_none_or(|date| {
        date - Duration::minutes(2) <= published && date + Duration::minutes(2) >= published
    })
}

fn has_same_size(item: &Recorded<'_>, size: i64) -> bool {
    item.size == 0 || (item.size - size).abs() <= 2 * 1024 * 1024
}

/// Upstream's `SameNzb`: the same publish date; or a repost elsewhere: another
/// indexer, published within two minutes, within 2 MB of the size.
#[must_use]
pub fn same_nzb(item: &Recorded<'_>, release: &ReleaseInfo, indexer: &str) -> bool {
    item.published_date == Some(release.publish_date)
        || (!has_same_indexer(item, indexer)
            && has_same_published_date(item, release.publish_date)
            && has_same_size(item, release.size))
}

/// Upstream's `SameTorrent`: by info hash when the release has one, else
/// by indexer.
#[must_use]
pub fn same_torrent(item: &Recorded<'_>, release: &ReleaseInfo, indexer: &str) -> bool {
    match torrent_hash(release) {
        Some(hash) => item
            .torrent_info_hash
            .is_some_and(|known| known.eq_ignore_ascii_case(hash)),
        None => has_same_indexer(item, indexer),
    }
}

fn torrent_hash(release: &ReleaseInfo) -> Option<&str> {
    release
        .info_hash
        .as_deref()
        .filter(|hash| !hash.trim().is_empty())
}

/// Upstream's `Blocklisted`: a torrent with an info hash by the hash; else
/// rows of the same title and protocol, compared as above.
#[must_use]
pub fn blocklisted<'a>(
    rows: impl IntoIterator<Item = Recorded<'a>>,
    release: &ReleaseInfo,
    indexer: &str,
) -> bool {
    let mut rows = rows.into_iter();
    match release.protocol {
        DownloadProtocol::Torrent => match torrent_hash(release) {
            Some(hash) => rows.any(|row| {
                row.torrent_info_hash
                    .is_some_and(|known| known.eq_ignore_ascii_case(hash))
            }),
            None => rows.any(|row| {
                row.title == release.title
                    && row.protocol == "torrent"
                    && same_torrent(&row, release, indexer)
            }),
        },
        DownloadProtocol::Usenet => rows.any(|row| {
            row.title == release.title
                && row.protocol == "usenet"
                && same_nzb(&row, release, indexer)
        }),
    }
}

/// What a [`HistoryRecord`] is, as `AddHistory` tells its rows apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordedEvent {
    Grabbed,
    DownloadFailed,
    /// Any other event.
    Other,
}

impl From<HistoryEventType> for RecordedEvent {
    fn from(event: HistoryEventType) -> Self {
        match event {
            HistoryEventType::Grabbed => Self::Grabbed,
            HistoryEventType::DownloadFailed => Self::DownloadFailed,
            _ => Self::Other,
        }
    }
}

impl From<MovieHistoryEvent> for RecordedEvent {
    fn from(event: MovieHistoryEvent) -> Self {
        match event {
            MovieHistoryEvent::Grabbed => Self::Grabbed,
            MovieHistoryEvent::DownloadFailed => Self::DownloadFailed,
            _ => Self::Other,
        }
    }
}

/// A history row as upstream's `AddHistory` reads it: Sonarr's episode
/// history and Radarr's movie history alike.
#[derive(Debug, Clone, Copy)]
pub struct HistoryRecord<'a> {
    pub event_type: RecordedEvent,
    pub source_title: &'a str,
    pub date: DateTime<Utc>,
    pub download_id: Option<&'a str>,
    /// The row's string dictionary.
    pub data: &'a Value,
}

impl<'a> HistoryRecord<'a> {
    fn text(&self, key: &str) -> Option<&'a str> {
        let data: &'a Value = self.data;
        data.get(key).and_then(Value::as_str)
    }

    /// Upstream's `ReleaseComparerModel(history)`: the grab's date as the
    /// published date, no info hash.
    fn recorded(&self) -> Recorded<'a> {
        Recorded {
            title: self.source_title,
            protocol: "",
            indexer: self.text("indexer"),
            published_date: Some(self.date),
            size: self
                .text("size")
                .and_then(|size| size.parse().ok())
                .unwrap_or(0),
            torrent_info_hash: None,
        }
    }
}

/// When a release was grabbed and, if that download failed, when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseGrab {
    pub grabbed: DateTime<Utc>,
    pub failed: Option<DateTime<Utc>>,
}

/// Upstream's `AddHistory` (Sonarr's and Radarr's `ReleaseController`):
/// the first grab in `history` of this release (by guid or info URL; else
/// a torrent by hash, then by title and protocol; an NZB as the blocklist
/// compares them, D136) and that download's failure, if any. `indexer` is
/// the release's indexer name.
#[must_use]
pub fn release_grab(
    release: &ReleaseInfo,
    indexer: &str,
    history: &[HistoryRecord<'_>],
) -> Option<ReleaseGrab> {
    let grabs = || {
        history
            .iter()
            .filter(|row| row.event_type == RecordedEvent::Grabbed)
    };
    let same = |row: &HistoryRecord<'_>, check: fn(&Recorded<'_>, &ReleaseInfo, &str) -> bool| {
        check(&row.recorded(), release, indexer)
    };
    let mut grabbed = grabs().find(|row| {
        row.text("guid").is_some_and(|guid| guid == release.guid)
            || row.text("nzbInfoUrl").is_some_and(|url| {
                !url.trim().is_empty() && release.info_url.as_deref() == Some(url)
            })
    });
    if grabbed.is_none() {
        grabbed = match release.protocol {
            DownloadProtocol::Torrent => {
                let hashed = torrent_hash(release).is_some();
                hashed
                    .then(|| grabs().find(|row| same(row, same_torrent)))
                    .flatten()
                    .or_else(|| {
                        grabs().find(|row| {
                            row.source_title == release.title
                                && row.text("protocol") == Some("2")
                                && same(row, same_torrent)
                        })
                    })
            }
            DownloadProtocol::Usenet => grabs().find(|row| same(row, same_nzb)),
        };
    }
    let grabbed = grabbed?;
    let failed = history
        .iter()
        .find(|row| {
            row.event_type == RecordedEvent::DownloadFailed
                && row.download_id == grabbed.download_id
        })
        .map(|row| row.date);
    Some(ReleaseGrab {
        grabbed: grabbed.date,
        failed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn release(protocol: DownloadProtocol, hash: Option<&str>) -> ReleaseInfo {
        ReleaseInfo {
            guid: "guid".to_owned(),
            title: "Some.Movie.2020.1080p.BluRay.x264-GRP".to_owned(),
            size: 8_000_000_000,
            download_url: None,
            info_url: None,
            comment_url: None,
            publish_date: Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).unwrap(),
            languages: Vec::new(),
            tvdb_id: 0,
            tvrage_id: 0,
            tmdb_id: 0,
            movie_languages: Vec::new(),
            imdb_id: None,
            indexer_flags: denkeeper_indexers::IndexerFlags::default(),
            protocol,
            info_hash: hash.map(str::to_owned),
            magnet_url: None,
            seeders: None,
            peers: None,
        }
    }

    fn row<'a>(protocol: &'a str, indexer: &'a str, minutes: i64, size: i64) -> Recorded<'a> {
        Recorded {
            title: "Some.Movie.2020.1080p.BluRay.x264-GRP",
            protocol,
            indexer: Some(indexer),
            published_date: Some(
                Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).unwrap() + Duration::minutes(minutes),
            ),
            size,
            torrent_info_hash: None,
        }
    }

    #[test]
    fn an_nzb_is_the_same_by_date_or_as_a_repost_elsewhere() {
        let nzb = release(DownloadProtocol::Usenet, None);
        assert!(
            blocklisted([row("usenet", "Other", 0, 0)], &nzb, "Mine"),
            "another indexer's copy published at the same time is the same release"
        );
        assert!(
            blocklisted([row("usenet", "Other", 1, 8_001_000_000)], &nzb, "Mine"),
            "another indexer's repost within minutes and of near the size is the same release"
        );
        assert!(
            !blocklisted([row("usenet", "Mine", 1, 8_000_000_000)], &nzb, "Mine"),
            "the same indexer must match the date exactly"
        );
        assert!(
            !blocklisted([row("usenet", "Other", 3, 0)], &nzb, "Mine"),
            "another indexer's copy three minutes later, of no known size, is another release"
        );
        assert!(
            !blocklisted([row("torrent", "Mine", 0, 0)], &nzb, "Mine"),
            "a torrent on the blocklist never matches an NZB"
        );
    }

    #[test]
    fn a_torrent_is_the_same_by_hash_else_by_indexer() {
        let mut hashed = row("torrent", "Other", 0, 0);
        hashed.torrent_info_hash = Some("ABCDEF");
        let torrent = release(DownloadProtocol::Torrent, Some("abcdef"));
        assert!(
            blocklisted([hashed], &torrent, "Mine"),
            "a torrent matches by its info hash, case ignored, whatever the indexer"
        );
        assert!(
            !blocklisted([row("torrent", "Mine", 0, 0)], &torrent, "Mine"),
            "a hashed torrent never matches an entry without the hash"
        );
        let unhashed = release(DownloadProtocol::Torrent, None);
        assert!(
            blocklisted([row("torrent", "Mine", 9, 0)], &unhashed, "mine"),
            "a torrent without a hash matches by the indexer, case ignored"
        );
        assert!(
            !blocklisted([row("torrent", "Other", 0, 0)], &unhashed, "Mine"),
            "a torrent without a hash from another indexer is another release"
        );
    }
}

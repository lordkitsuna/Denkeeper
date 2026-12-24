//! [`RssMark`]: where an RSS fetch may stop paging (upstream's
//! `IndexerStatus.LastRssSyncReleaseInfo`; D192), and [`RecentReleases`],
//! what an RSS fetch found.

use chrono::DateTime;
use chrono::Utc;

use crate::ReleaseInfo;

/// The newest release an indexer's RSS feed gave at the last sync. The
/// next sync pages only until a page holds it or something older.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RssMark {
    pub publish_date: DateTime<Utc>,
    pub guid: String,
}

impl RssMark {
    /// The newest of `releases` (the first of several as new), `None`
    /// for none.
    #[must_use]
    pub fn newest(releases: &[ReleaseInfo]) -> Option<Self> {
        releases
            .iter()
            .rev()
            .max_by_key(|release| release.publish_date)
            .map(|release| Self {
                publish_date: release.publish_date,
                guid: release.guid.clone(),
            })
    }

    /// Upstream's stop: `page` holds this release, or one older.
    #[must_use]
    pub fn reached_by(&self, page: &[ReleaseInfo]) -> bool {
        page.iter()
            .any(|release| release.guid == self.guid || release.publish_date < self.publish_date)
    }
}

/// What an RSS fetch found.
#[derive(Debug, Clone, PartialEq)]
pub struct RecentReleases {
    pub releases: Vec<ReleaseInfo>,
    /// The newest of them, the next fetch's mark; `None` when the feed
    /// gave nothing (the old mark is kept).
    pub newest: Option<RssMark>,
    /// The fetch paged back to the mark it was given, or had none; `false`
    /// when it stopped at the result limit first, so releases published
    /// between may have been missed (upstream's "didn't cover the period"
    /// warning).
    pub covered: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    use crate::DownloadProtocol;
    use crate::IndexerFlags;

    fn release(guid: &str, hour: u32) -> ReleaseInfo {
        ReleaseInfo {
            guid: guid.to_owned(),
            title: guid.to_owned(),
            size: 0,
            download_url: Some(format!("http://indexer.example/{guid}")),
            info_url: None,
            comment_url: None,
            publish_date: Utc
                .with_ymd_and_hms(2026, 12, 1, hour, 0, 0)
                .single()
                .expect("a date"),
            languages: Vec::new(),
            movie_languages: Vec::new(),
            tvdb_id: 0,
            tvrage_id: 0,
            tmdb_id: 0,
            imdb_id: None,
            indexer_flags: IndexerFlags::default(),
            protocol: DownloadProtocol::Usenet,
            info_hash: None,
            magnet_url: None,
            seeders: None,
            peers: None,
        }
    }

    #[test]
    fn the_newest_release_marks_and_older_ones_reach_it() {
        let releases = [release("b", 3), release("a", 5), release("c", 5)];
        let mark = RssMark::newest(&releases).expect("a mark");
        assert_eq!(mark.guid, "a", "the first of the newest");
        assert_eq!(RssMark::newest(&[]), None);
        assert!(mark.reached_by(&[release("x", 6), release("a", 5)]), "it");
        assert!(
            mark.reached_by(&[release("x", 6), release("y", 4)]),
            "older"
        );
        assert!(
            !mark.reached_by(&[release("x", 6), release("y", 5)]),
            "as new but another release: not yet"
        );
    }
}

//! [`MusicImportList`]: one configured music list, whatever its
//! implementation (D177).

use denkeeper_provider::SettingsFailure;
use serde_json::{Map, Value};

use crate::music_lists::{CustomList, FeedKind, FeedList, LidarrList};
use crate::{ImportListError, MusicListItem};

/// A music list built from its stored definition.
pub struct MusicImportList(Inner);

enum Inner {
    Lidarr(LidarrList),
    Custom(CustomList),
    Feed(FeedList),
    /// Read through the server's MusicBrainz client.
    MusicBrainzSeries(String),
}

impl MusicImportList {
    /// The list for `implementation` (Lidarr's class name, any letter
    /// case) with `settings` as stored.
    ///
    /// # Errors
    /// An implementation this build doesn't have.
    pub fn new(
        implementation: &str,
        settings: &Map<String, Value>,
    ) -> Result<Self, ImportListError> {
        let feed = |kind| Ok(Self(Inner::Feed(FeedList::new(kind, settings))));
        match implementation.to_ascii_lowercase().as_str() {
            "lidarrimport" => Ok(Self(Inner::Lidarr(LidarrList::new(settings)))),
            "customimport" => Ok(Self(Inner::Custom(CustomList::new(settings)))),
            "headphonesimport" => feed(FeedKind::Headphones),
            "lastfmuser" => feed(FeedKind::LastFmUser),
            "lastfmtag" => feed(FeedKind::LastFmTag),
            "musicbrainzseries" => Ok(Self(Inner::MusicBrainzSeries(
                settings
                    .get("seriesId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            ))),
            _ => Err(ImportListError::Settings(format!(
                "unknown import list implementation {implementation}"
            ))),
        }
    }

    /// The list's artists and albums as it gives them, without
    /// duplicates (Lidarr's `CleanupListItems`: one per artist, album and
    /// artist id).
    ///
    /// # Errors
    /// The list couldn't be read.
    pub async fn fetch(&self) -> Result<Vec<MusicListItem>, ImportListError> {
        let items = match &self.0 {
            Inner::Lidarr(list) => list.fetch().await?,
            Inner::Custom(list) => list.fetch().await?,
            Inner::Feed(list) => list.fetch().await?,
            Inner::MusicBrainzSeries(_) => {
                return Err(ImportListError::Settings(
                    "a MusicBrainz series is read through MusicBrainz".to_owned(),
                ));
            }
        };
        Ok(distinct(items))
    }

    /// A MusicBrainz Series list's series id, which the server reads
    /// through its MusicBrainz client; `None` for the other lists.
    #[must_use]
    pub fn musicbrainz_series(&self) -> Option<&str> {
        match &self.0 {
            Inner::MusicBrainzSeries(id) => Some(id),
            Inner::Lidarr(_) | Inner::Custom(_) | Inner::Feed(_) => None,
        }
    }

    /// Lidarr's `Test()`: what stops the list from working.
    pub async fn test(&self) -> Vec<SettingsFailure> {
        match &self.0 {
            Inner::Lidarr(list) => list.test().await,
            Inner::Custom(list) => list.test().await,
            Inner::Feed(list) => list.test().await,
            Inner::MusicBrainzSeries(_) => Vec::new(),
        }
    }

    /// Lidarr's `RequestAction`; lists without actions answer `{}`.
    pub async fn action(&self, name: &str) -> Value {
        match &self.0 {
            Inner::Lidarr(list) => list.action(name).await,
            Inner::Custom(_) | Inner::Feed(_) | Inner::MusicBrainzSeries(_) => {
                Value::Object(Map::new())
            }
        }
    }
}

/// Lidarr's `CleanupListItems`: the first of each artist name, album
/// name and artist id.
#[must_use]
pub fn distinct(items: Vec<MusicListItem>) -> Vec<MusicListItem> {
    let mut kept: Vec<MusicListItem> = Vec::new();
    for item in items {
        let same = |known: &MusicListItem| {
            known.artist == item.artist
                && known.album == item.album
                && known.artist_mbid == item.artist_mbid
        };
        if !kept.iter().any(same) {
            kept.push(item);
        }
    }
    kept
}

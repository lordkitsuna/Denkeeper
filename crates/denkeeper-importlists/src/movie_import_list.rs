//! [`MovieImportList`]: one configured movie list, whatever its
//! implementation (D160).

use denkeeper_provider::SettingsFailure;
use serde_json::{Map, Value};

use crate::movie_feed_lists::{FeedKind, FeedList};
use crate::radarr_list::RadarrList;
use crate::{ImportListError, MovieListItem};

/// A movie list built from its stored definition.
pub struct MovieImportList(Inner);

enum Inner {
    Feed(FeedList),
    Radarr(RadarrList),
}

impl MovieImportList {
    /// The list for `implementation` (Radarr's class name, any letter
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
            "radarrimport" => Ok(Self(Inner::Radarr(RadarrList::new(settings)))),
            "radarrlistimport" => feed(FeedKind::Custom),
            "stevenluimport" => feed(FeedKind::StevenLu),
            "rssimport" => feed(FeedKind::Rss),
            "plexrssimport" => feed(FeedKind::PlexRss),
            _ => Err(ImportListError::Settings(format!(
                "unknown import list implementation {implementation}"
            ))),
        }
    }

    /// The list's movies as it gives them.
    ///
    /// # Errors
    /// The list couldn't be read.
    pub async fn fetch(&self) -> Result<Vec<MovieListItem>, ImportListError> {
        match &self.0 {
            Inner::Feed(list) => list.fetch().await,
            Inner::Radarr(list) => list.fetch().await,
        }
    }

    /// Radarr's `Test()`: what stops the list from working.
    pub async fn test(&self) -> Vec<SettingsFailure> {
        match &self.0 {
            Inner::Feed(list) => list.test().await,
            Inner::Radarr(list) => list.test().await,
        }
    }

    /// Radarr's `RequestAction`; lists without actions answer `{}`.
    pub async fn action(&self, name: &str) -> Value {
        match &self.0 {
            Inner::Radarr(list) => list.action(name).await,
            Inner::Feed(_) => Value::Object(Map::new()),
        }
    }
}

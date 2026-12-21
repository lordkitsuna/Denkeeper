//! [`MovieImportList`]: one configured movie list, whatever its
//! implementation (D160).

use denkeeper_provider::SettingsFailure;
use serde_json::{Map, Value};

use crate::movie_feed_lists::{FeedKind, FeedList};
use crate::radarr_list::RadarrList;
use crate::tmdb_lists::{self, TmdbKind, TmdbPlan};
use crate::{ImportListError, MovieListItem};

/// A movie list built from its stored definition.
pub struct MovieImportList(Inner);

enum Inner {
    Feed(FeedList),
    Radarr(RadarrList),
    /// Read through the server's TMDB client (D165).
    Tmdb(TmdbKind, Map<String, Value>),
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
        let tmdb = |kind| Ok(Self(Inner::Tmdb(kind, settings.clone())));
        match implementation.to_ascii_lowercase().as_str() {
            "radarrimport" => Ok(Self(Inner::Radarr(RadarrList::new(settings)))),
            "radarrlistimport" => feed(FeedKind::Custom),
            "stevenluimport" => feed(FeedKind::StevenLu),
            "rssimport" => feed(FeedKind::Rss),
            "plexrssimport" => feed(FeedKind::PlexRss),
            "tmdbpopularimport" => tmdb(TmdbKind::Popular),
            "tmdblistimport" => tmdb(TmdbKind::List),
            "tmdbcompanyimport" => tmdb(TmdbKind::Company),
            "tmdbkeywordimport" => tmdb(TmdbKind::Keyword),
            "tmdbpersonimport" => tmdb(TmdbKind::Person),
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
            Inner::Tmdb(..) => Err(ImportListError::Settings(
                "a TMDb list is read through TMDB".to_owned(),
            )),
        }
    }

    /// A TMDb list's requests (D165), `today` being UTC's date; `None`
    /// for the other lists, which [`fetch`](Self::fetch) reads.
    #[must_use]
    pub fn tmdb_plan(&self, today: chrono::NaiveDate) -> Option<TmdbPlan> {
        match &self.0 {
            Inner::Tmdb(kind, settings) => Some(tmdb_lists::plan(*kind, settings, today)),
            Inner::Feed(_) | Inner::Radarr(_) => None,
        }
    }

    /// Radarr's `Test()`: what stops the list from working.
    pub async fn test(&self) -> Vec<SettingsFailure> {
        match &self.0 {
            Inner::Feed(list) => list.test().await,
            Inner::Radarr(list) => list.test().await,
            Inner::Tmdb(..) => Vec::new(),
        }
    }

    /// Radarr's `RequestAction`; lists without actions answer `{}`.
    pub async fn action(&self, name: &str) -> Value {
        match &self.0 {
            Inner::Radarr(list) => list.action(name).await,
            Inner::Feed(_) | Inner::Tmdb(..) => Value::Object(Map::new()),
        }
    }
}

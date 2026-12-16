//! [`ImportList`]: one configured list, whatever its implementation.

use denkeeper_provider::SettingsFailure;
use serde_json::{Map, Value};

use crate::custom_list::CustomList;
use crate::plex_rss_list::PlexRssList;
use crate::sonarr_list::SonarrList;
use crate::{ImportListError, ImportListItem};

/// A list built from its stored definition.
pub struct ImportList(Inner);

/// One variant per implementation this build has.
enum Inner {
    Custom(CustomList),
    PlexRss(PlexRssList),
    Sonarr(SonarrList),
}

impl ImportList {
    /// The list for `implementation` (upstream's class name, any letter
    /// case) with `settings` as stored.
    ///
    /// # Errors
    /// An implementation this build doesn't have.
    pub fn new(
        implementation: &str,
        settings: &Map<String, Value>,
    ) -> Result<Self, ImportListError> {
        match implementation.to_ascii_lowercase().as_str() {
            "customimport" => Ok(Self(Inner::Custom(CustomList::new(settings)))),
            "plexrssimport" => Ok(Self(Inner::PlexRss(PlexRssList::new(settings)))),
            "sonarrimport" => Ok(Self(Inner::Sonarr(SonarrList::new(settings)))),
            _ => Err(ImportListError::Settings(format!(
                "unknown import list implementation {implementation}"
            ))),
        }
    }

    /// The list's series, one of each.
    ///
    /// # Errors
    /// The list couldn't be read.
    pub async fn fetch(&self) -> Result<Vec<ImportListItem>, ImportListError> {
        let items = match &self.0 {
            Inner::Custom(list) => list.fetch().await?,
            Inner::PlexRss(list) => list.fetch().await?,
            Inner::Sonarr(list) => list.fetch().await?,
        };
        Ok(ImportListItem::deduplicated(items))
    }

    /// Upstream's `Test()`: what stops the list from working.
    pub async fn test(&self) -> Vec<SettingsFailure> {
        match &self.0 {
            Inner::Custom(list) => list.test().await,
            Inner::PlexRss(list) => list.test().await,
            Inner::Sonarr(list) => list.test().await,
        }
    }

    /// Upstream's `RequestAction`; lists without actions answer `{}`.
    pub async fn action(&self, name: &str) -> Value {
        match &self.0 {
            Inner::Sonarr(list) => list.action(name).await,
            Inner::Custom(_) => Value::Object(Map::new()),
            Inner::PlexRss(_) => Value::Null,
        }
    }
}

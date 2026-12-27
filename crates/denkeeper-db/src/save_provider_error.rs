//! [`SaveProviderError`]: why a provider (download client, indexer) wasn't
//! saved.

use crate::constraint;

#[derive(Debug, thiserror::Error)]
pub enum SaveProviderError {
    #[error("a provider named {0} already exists")]
    NameTaken(String),
    #[error("tags {0:?} don't exist")]
    MissingTags(Vec<i32>),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

impl SaveProviderError {
    /// A violation of `name_index`, the table's unique name, as
    /// [`Self::NameTaken`]; else the database error. The provider tables
    /// have other unique keys too (their link's, D129 to D131).
    pub(crate) fn from_insert(error: sqlx::Error, name: &str, name_index: &str) -> Self {
        if constraint::violates(&error, name_index) {
            Self::NameTaken(name.to_owned())
        } else {
            error.into()
        }
    }
}

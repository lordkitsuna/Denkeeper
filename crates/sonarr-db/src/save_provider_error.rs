//! [`SaveProviderError`]: why a provider (download client, indexer) wasn't
//! saved.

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
    /// A unique violation on the name, else the database error.
    pub(crate) fn from_insert(error: sqlx::Error, name: &str) -> Self {
        match error {
            sqlx::Error::Database(database) if database.is_unique_violation() => {
                Self::NameTaken(name.to_owned())
            }
            other => other.into(),
        }
    }
}

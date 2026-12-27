//! Why an import (D35, D176, D177) stopped: upstream's database couldn't
//! be read, or Denkeeper's couldn't be written.

use super::sqlite_reader::ReadError;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error("Denkeeper's database: {0}")]
    Database(#[from] denkeeper_db::sqlx::Error),
}

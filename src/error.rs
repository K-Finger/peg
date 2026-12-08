// Crate-wide error types used by repositories, the database layer, and CLI commands.
// All fallible operations return `Result<T, Error>`. SQLite constraint failures are
// classified here so every repository reports dangling references uniformly.

use rusqlite::ffi;
use thiserror::Error;

/// `Error` enumerates all error conditions produced by peg.
#[derive(Debug, Error)]
pub enum Error {
    #[error("database error: {0}")]
    Database(rusqlite::Error),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("cycle detected: adding this dependency would create a circular chain")]
    CyclicDependency,

    #[error("database '{path}' has schema version {found}, expected {expected}; recreate it")]
    SchemaVersion {
        path: String,
        found: i64,
        expected: i64,
    },
}

impl From<rusqlite::Error> for Error {
    /// Maps FOREIGN KEY violations to `InvalidInput`: the statement referenced a missing row
    /// or deleted a row that other rows still reference. Repositories resolve unique-key
    /// collisions themselves, so any other failure is a `Database` error.
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error().map(|failure| failure.extended_code) {
            Some(ffi::SQLITE_CONSTRAINT_FOREIGNKEY) => Self::InvalidInput(e.to_string()),
            _ => Self::Database(e),
        }
    }
}

impl Error {
    /// Replaces the generic text of a FOREIGN KEY failure with `reason`, which names the
    /// row that is missing or still referenced. Use it only on a result whose
    /// `InvalidInput` can come from nothing but a FOREIGN KEY failure.
    pub(crate) fn explain_foreign_key(self, reason: String) -> Self {
        match self {
            Self::InvalidInput(_) => Self::InvalidInput(reason),
            other => other,
        }
    }

    /// Turns the FOREIGN KEY failure of a delete into `Conflict` with `reason`, which names
    /// what still references the row. The row can be deleted once those references are
    /// gone, so the request is valid. The limit on `explain_foreign_key` applies here too.
    pub(crate) fn still_referenced(self, reason: String) -> Self {
        match self {
            Self::InvalidInput(_) => Self::Conflict(reason),
            other => other,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

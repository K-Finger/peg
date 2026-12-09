// `error.rs` defines `Error` and `Result`, returned by `db`, the repositories, and CLI
// commands. It classifies SQLite FOREIGN KEY failures so every repository reports dangling
// references the same way.

use rusqlite::ffi;
use thiserror::Error;

/// `Error` enumerates every failure peg reports.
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
    /// Maps FOREIGN KEY violations to `InvalidInput`: a statement referenced a missing row or
    /// deleted a still-referenced row. Repositories handle unique-key collisions themselves,
    /// so every other failure becomes `Database`.
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error().map(|failure| failure.extended_code) {
            Some(ffi::SQLITE_CONSTRAINT_FOREIGNKEY) => Self::InvalidInput(e.to_string()),
            _ => Self::Database(e),
        }
    }
}

impl Error {
    /// Replaces a FOREIGN KEY failure's generic text with `reason`, naming the missing or
    /// still-referenced row. Call it only where `InvalidInput` can come from nothing but a
    /// FOREIGN KEY failure.
    pub(crate) fn explain_foreign_key(self, reason: String) -> Self {
        match self {
            Self::InvalidInput(_) => Self::InvalidInput(reason),
            other => other,
        }
    }

    /// Converts a delete's FOREIGN KEY failure into `Conflict` with `reason`, naming what
    /// still references the row. It is a conflict, not bad input, because the delete
    /// succeeds once those references are gone. `explain_foreign_key`'s precondition applies.
    pub(crate) fn still_referenced(self, reason: String) -> Self {
        match self {
            Self::InvalidInput(_) => Self::Conflict(reason),
            other => other,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

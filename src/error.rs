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

pub type Result<T> = std::result::Result<T, Error>;

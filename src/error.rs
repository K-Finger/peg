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
    Conflict(Conflict),

    /// An agent other than the caller holds the task's lease. Callers name both for users.
    #[error("conflict: task '{task_id}' is held by agent '{agent_id}'")]
    HeldBy { task_id: String, agent_id: String },

    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// A statement referenced a missing row or deleted a still-referenced row. Repositories
    /// rewrite it with `explain_foreign_key` or `still_referenced` to name the row.
    #[error("invalid input: {0}")]
    ForeignKey(rusqlite::Error),

    #[error("cycle detected: adding this dependency would create a circular chain")]
    CyclicDependency,

    /// A nested write failed and SQLite rolled back the caller's whole transaction with it,
    /// as it does on a full disk. The caller's earlier writes are gone too.
    #[error("{0} (the enclosing transaction was rolled back)")]
    TransactionAborted(Box<Error>),
}

/// `Conflict` is why a write was refused, with the task it concerns when there is one, so
/// the CLI can name the task by key instead of by ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub task_id: Option<String>,
    pub reason: String,
}

impl Conflict {
    /// Returns a conflict about `task_id`, displayed as `task '<id>' <reason>`.
    pub(crate) fn task(task_id: &str, reason: impl Into<String>) -> Self {
        Self {
            task_id: Some(task_id.to_owned()),
            reason: reason.into(),
        }
    }
}

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.task_id {
            Some(id) => write!(f, "task '{id}' {}", self.reason),
            None => f.write_str(&self.reason),
        }
    }
}

impl From<String> for Conflict {
    fn from(reason: String) -> Self {
        Self {
            task_id: None,
            reason,
        }
    }
}

impl From<rusqlite::Error> for Error {
    /// Maps FOREIGN KEY violations to `ForeignKey`. Repositories handle unique-key collisions
    /// themselves, so every other failure becomes `Database`.
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error().map(|failure| failure.extended_code) {
            Some(ffi::SQLITE_CONSTRAINT_FOREIGNKEY) => Self::ForeignKey(e),
            _ => Self::Database(e),
        }
    }
}

impl Error {
    /// Replaces a FOREIGN KEY failure with `InvalidInput` naming the missing row. Every other
    /// error passes through unchanged.
    pub(crate) fn explain_foreign_key(self, reason: String) -> Self {
        match self {
            Self::ForeignKey(_) => Self::InvalidInput(reason),
            other => other,
        }
    }

    /// Converts a delete's FOREIGN KEY failure into `Conflict` with `reason`, naming what
    /// still references the row. It is a conflict, not bad input, because the delete
    /// succeeds once those references are gone. Every other error passes through unchanged.
    pub(crate) fn still_referenced(self, reason: String) -> Self {
        match self {
            Self::ForeignKey(_) => Self::Conflict(reason.into()),
            other => other,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

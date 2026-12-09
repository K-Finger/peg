// `error.rs` defines `Error` and `Result`, returned by `db`, the repositories, and CLI
// commands. It classifies SQLite FOREIGN KEY failures so every repository reports dangling
// references the same way, and keeps the row an error is about apart from its message so the
// CLI can name that row the way users know it.

use rusqlite::ffi;
use thiserror::Error;

/// `Error` enumerates every failure peg reports.
#[derive(Debug, Error)]
pub enum Error {
    #[error("database error: {0}")]
    Database(rusqlite::Error),

    #[error("not found: {0}")]
    NotFound(Detail),

    #[error("conflict: {0}")]
    Conflict(Detail),

    /// An agent other than the caller holds the task's lease. Callers name both for users.
    #[error("conflict: task '{task_id}' is held by agent '{agent_id}'")]
    HeldBy { task_id: String, agent_id: String },

    #[error("invalid input: {0}")]
    InvalidInput(Detail),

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

/// `Subject` is the row an error is about, by database ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    Task(String),
    Agent(String),
    Project(String),
}

impl Subject {
    /// Returns the word that introduces the row in a message, such as `task`.
    fn kind(&self) -> &'static str {
        match self {
            Self::Task(_) => "task",
            Self::Agent(_) => "agent",
            Self::Project(_) => "project",
        }
    }

    fn id(&self) -> &str {
        match self {
            Self::Task(id) | Self::Agent(id) | Self::Project(id) => id,
        }
    }
}

/// `Detail` is what went wrong, and the row it concerns when there is one. It displays as
/// `task '<id>' <reason>`, or just the reason without a subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub subject: Option<Subject>,
    pub reason: String,
}

impl Detail {
    pub(crate) fn task(id: &str, reason: impl Into<String>) -> Self {
        Self::about(Subject::Task(id.to_owned()), reason)
    }

    pub(crate) fn agent(id: &str, reason: impl Into<String>) -> Self {
        Self::about(Subject::Agent(id.to_owned()), reason)
    }

    pub(crate) fn project(id: &str, reason: impl Into<String>) -> Self {
        Self::about(Subject::Project(id.to_owned()), reason)
    }

    fn about(subject: Subject, reason: impl Into<String>) -> Self {
        Self {
            subject: Some(subject),
            reason: reason.into(),
        }
    }

    /// Replaces the subject's ID with `name(subject)` in the message, unquoted, leaving no
    /// subject behind.
    fn rename(self, name: &impl Fn(&Subject) -> String) -> Self {
        let Some(subject) = &self.subject else {
            return self;
        };
        let named = format!("{} {}", subject.kind(), name(subject));
        Self::from(join(named, &self.reason))
    }
}

/// Joins a subject and a reason with a space, or returns the subject alone.
fn join(subject: String, reason: &str) -> String {
    if reason.is_empty() {
        subject
    } else {
        format!("{subject} {reason}")
    }
}

impl std::fmt::Display for Detail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.subject {
            Some(subject) => {
                let quoted = format!("{} '{}'", subject.kind(), subject.id());
                f.write_str(&join(quoted, &self.reason))
            }
            None => f.write_str(&self.reason),
        }
    }
}

impl From<String> for Detail {
    fn from(reason: String) -> Self {
        Self {
            subject: None,
            reason,
        }
    }
}

impl From<&str> for Detail {
    fn from(reason: &str) -> Self {
        reason.to_owned().into()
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
    pub(crate) fn explain_foreign_key(self, detail: Detail) -> Self {
        match self {
            Self::ForeignKey(_) => Self::InvalidInput(detail),
            other => other,
        }
    }

    /// Converts a delete's FOREIGN KEY failure into `Conflict` with `detail`, naming what
    /// still references the row. It is a conflict, not bad input, because the delete
    /// succeeds once those references are gone. Every other error passes through unchanged.
    pub(crate) fn still_referenced(self, detail: Detail) -> Self {
        match self {
            Self::ForeignKey(_) => Self::Conflict(detail),
            other => other,
        }
    }

    /// Names every row this error mentions by `name(subject)` instead of its database ID,
    /// such as a task's key or an agent's name. `HeldBy` becomes a `Conflict` naming both.
    pub fn rename_subjects(self, name: impl Fn(&Subject) -> String) -> Self {
        match self {
            Self::NotFound(detail) => Self::NotFound(detail.rename(&name)),
            Self::Conflict(detail) => Self::Conflict(detail.rename(&name)),
            Self::InvalidInput(detail) => Self::InvalidInput(detail.rename(&name)),
            Self::HeldBy { task_id, agent_id } => Self::Conflict(Detail::from(format!(
                "task {} is held by {}",
                name(&Subject::Task(task_id)),
                name(&Subject::Agent(agent_id))
            ))),
            Self::TransactionAborted(inner) => {
                Self::TransactionAborted(Box::new(inner.rename_subjects(name)))
            }
            other => other,
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

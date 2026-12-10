//! [`Project`] owns the prefix and sequence used to form task keys.
//! [`ProjectRepository`](super::repository::ProjectRepository) reads and updates its records.

use serde::Serialize;

/// [`Project`] is the top-level grouping that owns a task namespace. Its unique `prefix`
/// forms display IDs such as PEG-14.
#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub id: String,
    /// Project prefix used in task keys such as `PEG-14`.
    pub prefix: String,
    pub name: String,
    pub description: Option<String>,
    /// Sequence number to assign to the next task in this project.
    pub next_sequence: i64,
    /// Unix timestamp of project creation, in seconds.
    pub created_at: i64,
    /// Unix timestamp of the most recent update, in seconds.
    pub updated_at: i64,
}

/// [`CreateProject`] holds the fields `ProjectRepository::create` needs.
pub struct CreateProject {
    /// Project prefix used in task keys such as `PEG-14`.
    pub prefix: String,
    pub name: String,
    pub description: Option<String>,
}

/// [`UpdateProject`] holds the fields `ProjectRepository::update` changes. `None` leaves a
/// field unchanged, and `description: Some(None)` clears the description.
pub struct UpdateProject {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
}

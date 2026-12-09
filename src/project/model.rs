// `model.rs` defines the project types that `ProjectRepository` persists. The CLI and TUI
// render `Project` in board headers and project selection.

use serde::Serialize;

/// `Project` is the top-level grouping that owns a task namespace. Its unique `prefix`
/// forms display IDs such as PEG-14.
#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub id: String,
    pub prefix: String,
    pub name: String,
    pub description: Option<String>,
    pub next_sequence: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// `CreateProject` holds the fields `ProjectRepository::create` needs.
pub struct CreateProject {
    pub prefix: String,
    pub name: String,
    pub description: Option<String>,
}

/// `UpdateProject` holds the fields `ProjectRepository::update` changes. `None` leaves a
/// field unchanged, and `description: Some(None)` clears the description.
pub struct UpdateProject {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
}

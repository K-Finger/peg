// Project domain model. `ProjectRepository` in `repository.rs` persists and queries these types.
// The CLI and TUI render `Project` for board headers and project selection.

use serde::Serialize;

/// `Project` is the top-level grouping that owns a task namespace.
/// Each project has a unique `prefix` used to generate human-readable task IDs (e.g. PEG-14).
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

/// Fields required to create a new project.
pub struct CreateProject {
    pub prefix: String,
    pub name: String,
    pub description: Option<String>,
}

/// Fields that can be updated on an existing project.
/// `None` values leave the corresponding field unchanged.
pub struct UpdateProject {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
}

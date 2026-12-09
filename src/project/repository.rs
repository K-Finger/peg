// `repository.rs` defines `ProjectRepository`, which owns all SQL for the `projects` table.
// CLI commands call it directly, and `TaskRepository::create` calls
// `ProjectRepository::next_sequence` to number new tasks.

use rusqlite::{Connection, params};

use crate::db::{self, impl_from_row, patch};
use crate::error::{Error, Result};
use crate::time::{self, Clock};
use crate::validate;

use super::model::{CreateProject, Project, UpdateProject};

impl_from_row!(Project {
    id,
    prefix,
    name,
    description,
    next_sequence,
    created_at,
    updated_at
});

/// `ProjectRepository` provides CRUD operations for the `projects` table.
pub struct ProjectRepository<'a> {
    conn: &'a Connection,
    clock: &'a dyn Clock,
}

impl<'a> ProjectRepository<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self::with_clock(conn, &time::SYSTEM)
    }

    pub fn with_clock(conn: &'a Connection, clock: &'a dyn Clock) -> Self {
        Self { conn, clock }
    }

    /// Inserts a project and returns it with generated fields set. Repeating a create with
    /// the same prefix, name, and description returns the existing project. Fails with
    /// `Conflict` when another project owns the prefix, and with `InvalidInput` for a blank
    /// name or a prefix that cannot form display IDs.
    pub fn create(&self, input: CreateProject) -> Result<Project> {
        validate::prefix(&input.prefix)?;
        validate::non_blank("name", &input.name)?;
        db::query_opt(
            self.conn,
            "INSERT INTO projects (id, prefix, name, description, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT (prefix) DO UPDATE SET prefix = excluded.prefix
             WHERE projects.name IS excluded.name AND projects.description IS excluded.description
             RETURNING *",
            params![
                db::new_id(),
                input.prefix,
                input.name,
                input.description,
                self.clock.now()
            ],
        )?
        .ok_or_else(|| {
            Error::Conflict(format!(
                "prefix '{}' belongs to another project",
                input.prefix
            ))
        })
    }

    /// Returns all projects ordered by creation time.
    pub fn list(&self) -> Result<Vec<Project>> {
        db::query_all(
            self.conn,
            "SELECT * FROM projects ORDER BY created_at, id",
            [],
        )
    }

    /// Finds a project by its unique prefix (case-sensitive).
    pub fn find_by_prefix(&self, prefix: &str) -> Result<Project> {
        db::query_opt(
            self.conn,
            "SELECT * FROM projects WHERE prefix = ?1",
            [prefix],
        )?
        .ok_or_else(|| Error::NotFound(format!("project with prefix '{prefix}'")))
    }

    /// Finds a project by its primary key.
    pub fn find_by_id(&self, id: &str) -> Result<Project> {
        db::query_opt(self.conn, "SELECT * FROM projects WHERE id = ?1", [id])?
            .ok_or_else(|| not_found(id))
    }

    /// Applies the `Some` fields of `input` in one statement and returns the updated project.
    /// Fails with `InvalidInput` for a blank name.
    pub fn update(&self, id: &str, input: UpdateProject) -> Result<Project> {
        if let Some(name) = &input.name {
            validate::non_blank("name", name)?;
        }
        let (set_description, description) = patch(input.description);
        db::query_opt(
            self.conn,
            "UPDATE projects SET
                name = COALESCE(?1, name),
                description = IIF(?2, ?3, description),
                updated_at = ?4
             WHERE id = ?5 RETURNING *",
            params![
                input.name,
                set_description,
                description,
                self.clock.now(),
                id
            ],
        )?
        .ok_or_else(|| not_found(id))
    }

    /// Atomically increments `next_sequence` and returns the previous value.
    pub fn next_sequence(&self, id: &str) -> Result<i64> {
        db::first_row(
            self.conn,
            "UPDATE projects SET next_sequence = next_sequence + 1, updated_at = ?1
             WHERE id = ?2 RETURNING next_sequence - 1",
            params![self.clock.now(), id],
            |row| row.get(0),
        )?
        .ok_or_else(|| not_found(id))
    }

    /// Deletes a project and its event log, returning true if it existed. Fails with
    /// `Conflict` while tasks or labels still reference it, keeping the log.
    pub fn delete(&self, id: &str) -> Result<bool> {
        db::immediate(self.conn, || {
            // A failed project delete rolls this back, so the log goes only with the project.
            db::execute(self.conn, "DELETE FROM events WHERE project_id = ?1", [id])?;
            let deleted = db::execute(self.conn, "DELETE FROM projects WHERE id = ?1", [id])?;
            Ok(deleted > 0)
        })
        .map_err(|e| e.still_referenced(format!("project '{id}' still has tasks or labels")))
    }
}

fn not_found(id: &str) -> Error {
    Error::NotFound(format!("project '{id}'"))
}

// Dependency edges between tasks: adding an edge with cycle detection, removing one,
// and listing a task's prerequisites and dependents. These are `TaskRepository` methods,
// kept apart from the task CRUD in `repository.rs`.

use rusqlite::params;

use crate::db::{self, impl_from_row};
use crate::error::{Error, Result};

use super::model::{Task, TaskDependency};
use super::repository::TaskRepository;

impl_from_row!(TaskDependency {
    id,
    task_id,
    depends_on_id,
    created_at
});

impl TaskRepository<'_> {
    /// Adds a dependency edge: `task_id` depends on `depends_on_id`. The tasks may belong to
    /// different projects. Adding an existing edge returns it unchanged. Rejects self-dependencies with
    /// `InvalidInput`, cycles with `CyclicDependency`, and missing tasks with `InvalidInput`. The cycle check
    /// and insert share one write transaction so concurrent inserts cannot form a cycle.
    pub fn add_dependency(&self, task_id: &str, depends_on_id: &str) -> Result<TaskDependency> {
        if task_id == depends_on_id {
            return Err(Error::InvalidInput("a task cannot depend on itself".into()));
        }
        db::immediate(self.conn, || {
            // Walks prerequisites upward from `depends_on_id`. Reaching `task_id` means
            // the new edge would close a cycle. The walk can only reach `task_id` through
            // a task that already depends on it, so it starts only when one exists. A new
            // task wired to its prerequisites has none, and its check skips the walk.
            let cycle: bool = self.conn.prepare_cached(
                "WITH RECURSIVE upstream(id) AS (
                    SELECT ?1 WHERE EXISTS (SELECT 1 FROM task_dependencies WHERE depends_on_id = ?2)
                    UNION
                    SELECT td.depends_on_id FROM task_dependencies td JOIN upstream u ON td.task_id = u.id
                 )
                 SELECT EXISTS (SELECT 1 FROM upstream WHERE id = ?2)",
            )?
            .query_row([depends_on_id, task_id], |row| row.get(0))?;
            if cycle {
                return Err(Error::CyclicDependency);
            }
            db::query_one(
                self.conn,
                "INSERT INTO task_dependencies (id, task_id, depends_on_id, created_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (task_id, depends_on_id) DO UPDATE SET task_id = excluded.task_id
                 RETURNING *",
                params![db::new_id(), task_id, depends_on_id, self.clock.now()],
            )
        })
        .map_err(|e| {
            e.explain_foreign_key(format!("task '{task_id}' or '{depends_on_id}' does not exist"))
        })
    }

    /// Removes a dependency edge between two tasks. Returns true if an edge was removed.
    pub fn remove_dependency(&self, task_id: &str, depends_on_id: &str) -> Result<bool> {
        let sql = "DELETE FROM task_dependencies WHERE task_id = ?1 AND depends_on_id = ?2";
        Ok(db::execute(self.conn, sql, [task_id, depends_on_id])? > 0)
    }

    /// Returns all tasks that `task_id` depends on (prerequisites). Both lookups use
    /// `IN (subquery)` rather than a join, which measured several times faster per call.
    pub fn list_dependencies(&self, task_id: &str) -> Result<Vec<Task>> {
        db::query_all(
            self.conn,
            "SELECT * FROM tasks
             WHERE id IN (SELECT depends_on_id FROM task_dependencies WHERE task_id = ?1)
             ORDER BY priority, created_at",
            [task_id],
        )
    }

    /// Returns all tasks that depend on `task_id` (dependents that this task blocks).
    pub fn list_dependents(&self, task_id: &str) -> Result<Vec<Task>> {
        db::query_all(
            self.conn,
            "SELECT * FROM tasks
             WHERE id IN (SELECT task_id FROM task_dependencies WHERE depends_on_id = ?1)
             ORDER BY priority, created_at",
            [task_id],
        )
    }
}

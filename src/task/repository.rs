// `repository.rs` defines `TaskRepository` with task CRUD on the `tasks` table and the helpers
// that `lease.rs` (leases and recovery) and `dependency.rs` (edges and cycle detection) build on.

use rusqlite::{Connection, OptionalExtension, named_params, params};

use crate::db::{self, FromRow, impl_from_row};
use crate::error::{Error, Result};
use crate::project::repository::ProjectRepository;
use crate::time::{self, Clock};
use crate::validate;

use super::model::{CreateTask, Task, TaskStatus, UpdateTask};
use super::rules::{self, CLAIM_RULES, Candidate, DELETE_RULES, Doomed, Transition, UPDATE_RULES};

impl_from_row!(Task {
    id,
    project_id,
    sequence_number,
    parent_task_id,
    title,
    description,
    acceptance_criteria,
    status,
    priority,
    is_milestone,
    claimed_by,
    lease_id,
    lease_expires_at,
    git_branch,
    git_worktree,
    created_at,
    updated_at,
    completed_at,
});

/// Number of ready tasks agent-facing callers request per `list_ready` call.
pub const DEFAULT_READY_LIMIT: u32 = 10;

/// Longest lease a claim or renewal accepts, in seconds. Longer work renews before expiry,
/// so a crashed agent holds a task for at most 30 minutes.
pub const MAX_LEASE_SECS: i64 = 30 * 60;

/// `TaskRepository` reads and writes tasks, their leases, and their dependency edges.
pub struct TaskRepository<'a> {
    pub(super) conn: &'a Connection,
    pub(super) clock: &'a dyn Clock,
}

impl<'a> TaskRepository<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self::with_clock(conn, &time::SYSTEM)
    }

    pub fn with_clock(conn: &'a Connection, clock: &'a dyn Clock) -> Self {
        Self { conn, clock }
    }

    /// Inserts a task with the project's next sequence number in one transaction, so a failed
    /// insert leaves numbering gapless. Repeating a client-supplied `input.id` returns the
    /// existing task. Fails with `Conflict` when that ID has a different project, title, or
    /// milestone flag, and `InvalidInput` for a blank title or a missing or cross-project parent.
    pub fn create(&self, input: CreateTask) -> Result<Task> {
        validate::non_blank("title", &input.title)?;
        db::immediate(self.conn, || {
            if let Some(existing) = self.find_retried_create(&input)? {
                return Ok(existing);
            }
            if let Some(parent) = &input.parent_task_id {
                self.check_parent(parent, &input.project_id)?;
            }
            let sequence = ProjectRepository::with_clock(self.conn, self.clock)
                .next_sequence(&input.project_id)?;
            self.insert(&input, sequence)
        })
    }

    /// Returns all tasks in a project, ordered by status, priority, then creation time.
    pub fn list_by_project(&self, project_id: &str) -> Result<Vec<Task>> {
        db::query_all(
            self.conn,
            "SELECT * FROM tasks WHERE project_id = ?1 ORDER BY status, priority, created_at",
            [project_id],
        )
    }

    /// Finds a task by its primary key.
    pub fn find_by_id(&self, id: &str) -> Result<Task> {
        self.lookup(id)?
            .ok_or_else(|| Error::NotFound(format!("task '{id}'")))
    }

    /// Finds a task by its project prefix and sequence number (e.g. "PEG", 14).
    pub fn find_by_display_id(&self, prefix: &str, sequence: i64) -> Result<Task> {
        db::query_opt(
            self.conn,
            "SELECT t.* FROM tasks t
             JOIN projects p ON p.id = t.project_id
             WHERE p.prefix = ?1 AND t.sequence_number = ?2",
            params![prefix, sequence],
        )?
        .ok_or_else(|| Error::NotFound(format!("task '{prefix}-{sequence}'")))
    }

    /// Returns up to `limit` claimable tasks by priority, then creation time. Subtasks do
    /// not block their parent.
    pub fn list_ready(&self, project_id: &str, limit: u32) -> Result<Vec<Task>> {
        // Only stored-ready tasks can pass `CLAIM_RULES`, so the board index narrows the scan.
        self.filter_with_prerequisites(
            "SELECT * FROM tasks WHERE project_id = ?1 AND status = 'ready' ORDER BY priority, created_at",
            project_id,
            limit as usize,
            |candidate| rules::broken_rule(&CLAIM_RULES, candidate).is_none(),
        )
    }

    /// Returns unstarted milestones whose prerequisites are finished, by priority then
    /// creation time.
    pub fn list_awaiting_sign_off(&self, project_id: &str) -> Result<Vec<Task>> {
        self.filter_with_prerequisites(
            "SELECT * FROM tasks WHERE project_id = ?1 AND status = 'ready' AND is_milestone = 1
             ORDER BY priority, created_at",
            project_id,
            usize::MAX,
            |candidate| rules::prerequisites_finished(candidate.prerequisites),
        )
    }

    /// Applies the `Some` fields of `input` as `Task::apply` describes and returns the stored
    /// task. Fails with `InvalidInput` for `Active` or a blank title, and `Conflict` naming the
    /// first broken `UPDATE_RULES` entry.
    pub fn update(&self, id: &str, input: UpdateTask) -> Result<Task> {
        if input.status == Some(TaskStatus::Active) {
            return Err(Error::InvalidInput(
                "use claim to make a task active".into(),
            ));
        }
        if let Some(title) = &input.title {
            validate::non_blank("title", title)?;
        }
        // One write transaction keeps the task and its edges from changing between check and write.
        db::immediate(self.conn, || {
            let before = self.find_by_id(id)?;
            let after = before.apply(input, self.clock.now());
            let transition = Transition {
                before: &before,
                after: &after,
                prerequisites: &self.list_dependencies(id)?,
                dependents: &self.list_dependents(id)?,
            };
            if let Some(rule) = rules::broken_rule(&UPDATE_RULES, &transition) {
                return Err(Error::Conflict(format!("task '{id}' {}", rule.reason)));
            }
            self.write(&after)
        })
    }

    /// Deletes a task and its dependency edges, returning false when no task has `id`. Fails
    /// with `Conflict` naming the first broken `DELETE_RULES` entry.
    pub fn delete(&self, id: &str) -> Result<bool> {
        db::immediate(self.conn, || {
            let Some(task) = self.lookup(id)? else {
                return Ok(false);
            };
            let doomed = Doomed {
                task: &task,
                dependents: &self.list_dependents(id)?,
                subtask_count: self.list_subtasks(id)?.len(),
            };
            if let Some(rule) = rules::broken_rule(&DELETE_RULES, &doomed) {
                return Err(Error::Conflict(format!("task '{id}' {}", rule.reason)));
            }
            db::execute(self.conn, "DELETE FROM tasks WHERE id = ?1", [id])?;
            Ok(true)
        })
    }

    /// Returns subtasks of a parent task, ordered by priority then creation time.
    pub fn list_subtasks(&self, parent_task_id: &str) -> Result<Vec<Task>> {
        db::query_all(
            self.conn,
            "SELECT * FROM tasks WHERE parent_task_id = ?1 ORDER BY priority, created_at",
            [parent_task_id],
        )
    }

    /// Returns the task with `id`, or `None`.
    pub(super) fn lookup(&self, id: &str) -> Result<Option<Task>> {
        db::query_opt(self.conn, "SELECT * FROM tasks WHERE id = ?1", [id])
    }

    /// Returns the task a previous `create` with the same client-supplied ID inserted, or
    /// `None` when `input` has no ID or names a new one. Fails with `Conflict` when that task
    /// differs in project, title, or milestone flag, since the ID was reused for other work.
    fn find_retried_create(&self, input: &CreateTask) -> Result<Option<Task>> {
        let Some(id) = &input.id else {
            return Ok(None);
        };
        let Some(existing) = self.lookup(id)? else {
            return Ok(None);
        };
        let same = existing.project_id == input.project_id
            && existing.title == input.title
            && existing.is_milestone == input.is_milestone;
        if !same {
            return Err(Error::Conflict(format!(
                "task id '{id}' exists with a different project, title, or milestone flag"
            )));
        }
        Ok(Some(existing))
    }

    /// Inserts `input` as task number `sequence` and returns the stored row.
    fn insert(&self, input: &CreateTask, sequence: i64) -> Result<Task> {
        db::query_one(
            self.conn,
            "INSERT INTO tasks (
                id, project_id, sequence_number, parent_task_id, title, description,
                acceptance_criteria, priority, is_milestone, created_at, updated_at
             ) VALUES (
                :id, :project_id, :sequence, :parent_task_id, :title, :description,
                :criteria, :priority, :is_milestone, :now, :now
             ) RETURNING *",
            named_params! {
                ":id": input.id.clone().unwrap_or_else(db::new_id),
                ":project_id": input.project_id, ":sequence": sequence,
                ":parent_task_id": input.parent_task_id, ":title": input.title,
                ":description": input.description, ":criteria": input.acceptance_criteria,
                ":priority": input.priority, ":is_milestone": input.is_milestone,
                ":now": self.clock.now(),
            },
        )
    }

    /// Requires `parent_id` to name an existing task in `project_id`. `create` runs it before
    /// the insert, so a task can never name itself as its parent.
    fn check_parent(&self, parent_id: &str, project_id: &str) -> Result<()> {
        let parent_project: Option<String> = self
            .conn
            .prepare_cached("SELECT project_id FROM tasks WHERE id = ?1")?
            .query_row([parent_id], |row| row.get(0))
            .optional()?;
        match parent_project {
            Some(p) if p == project_id => Ok(()),
            Some(_) => Err(Error::InvalidInput(format!(
                "parent task '{parent_id}' belongs to another project"
            ))),
            None => Err(Error::InvalidInput(format!(
                "parent task '{parent_id}' does not exist"
            ))),
        }
    }

    /// Returns the first `limit` tasks from `sql` that `keep` accepts, loading each one's
    /// prerequisites and stopping the scan once `limit` are kept.
    pub(super) fn filter_with_prerequisites(
        &self,
        sql: &str,
        project_id: &str,
        limit: usize,
        keep: impl Fn(&Candidate) -> bool,
    ) -> Result<Vec<Task>> {
        let mut kept = Vec::new();
        let mut candidates = self.conn.prepare_cached(sql)?;
        let mut rows = candidates.query([project_id])?;
        while kept.len() < limit {
            let Some(row) = rows.next()? else {
                break;
            };
            let task = Task::from_row(row)?;
            let prerequisites = self.list_dependencies(&task.id)?;
            if keep(&Candidate {
                task: &task,
                prerequisites: &prerequisites,
            }) {
                kept.push(task);
            }
        }
        Ok(kept)
    }

    /// Stores every mutable field of `task` and returns the stored row. Callers check the
    /// relevant rules first in the same transaction.
    pub(super) fn write(&self, task: &Task) -> Result<Task> {
        db::query_one(
            self.conn,
            "UPDATE tasks SET
                title = :title, description = :description, acceptance_criteria = :criteria,
                status = :status, priority = :priority, is_milestone = :is_milestone,
                claimed_by = :claimed_by, lease_id = :lease_id, lease_expires_at = :lease_expires_at,
                git_branch = :git_branch, git_worktree = :git_worktree,
                updated_at = :updated_at, completed_at = :completed_at
             WHERE id = :id RETURNING *",
            named_params! {
                ":title": task.title, ":description": task.description,
                ":criteria": task.acceptance_criteria, ":status": task.status,
                ":priority": task.priority, ":is_milestone": task.is_milestone,
                ":claimed_by": task.claimed_by, ":lease_id": task.lease_id,
                ":lease_expires_at": task.lease_expires_at, ":git_branch": task.git_branch,
                ":git_worktree": task.git_worktree, ":updated_at": task.updated_at,
                ":completed_at": task.completed_at, ":id": task.id,
            },
        )
    }
}

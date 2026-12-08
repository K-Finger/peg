// Persistence layer for tasks. Owns the SQL for task CRUD on the `tasks` table and the
// helpers the other task files build on. `TaskRepository` gets its lease operations
// (claim, renew, release, complete, recovery) in `lease.rs` and its dependency edges and
// cycle detection in `dependency.rs`.

use rusqlite::{Connection, OptionalExtension, Params, named_params, params};

use crate::db::{self, impl_from_row, patch};
use crate::error::{Error, Result};
use crate::project::repository::ProjectRepository;
use crate::time::{self, Clock};
use crate::validate;

use super::model::{CreateTask, Task, TaskStatus, UpdateTask};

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

/// Ready tasks an agent-facing caller should request per `list_ready` call.
pub const DEFAULT_READY_LIMIT: u32 = 10;

/// Longest lease a claim or renewal may ask for, in seconds (30 minutes). An agent that
/// needs longer renews before expiry, so a crashed agent holds a task for at most this long.
pub const MAX_LEASE_SECS: i64 = 30 * 60;

/// `TaskRepository` provides CRUD and coordination operations for tasks.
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

    /// Inserts a new task and assigns the project's next sequence number in one transaction.
    /// A failed insert rolls back the sequence increment, so numbers stay gapless.
    ///
    /// A client-supplied `input.id` makes the create idempotent: repeating it returns the
    /// existing task without consuming a sequence number. Fails with `Conflict` when that
    /// ID belongs to a task with a different project, title, or milestone flag, and with
    /// `InvalidInput` for a blank title or a parent that is missing or in another project.
    pub fn create(&self, input: CreateTask) -> Result<Task> {
        validate::non_blank("title", &input.title)?;
        db::immediate(self.conn, || {
            if let Some(id) = &input.id
                && let Some(existing) = self.lookup(id)?
            {
                if existing.project_id == input.project_id
                    && existing.title == input.title
                    && existing.is_milestone == input.is_milestone
                {
                    return Ok(existing);
                }
                return Err(Error::Conflict(format!(
                    "task id '{id}' exists with a different project, title, or milestone flag"
                )));
            }
            if let Some(parent) = &input.parent_task_id {
                self.check_parent(parent, &input.project_id)?;
            }
            let seq = ProjectRepository::with_clock(self.conn, self.clock)
                .next_sequence(&input.project_id)?;
            db::query_one(
                self.conn,
                "INSERT INTO tasks (
                    id, project_id, sequence_number, parent_task_id, title, description,
                    acceptance_criteria, priority, is_milestone, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10) RETURNING *",
                params![
                    input.id.clone().unwrap_or_else(db::new_id),
                    input.project_id,
                    seq,
                    input.parent_task_id,
                    input.title,
                    input.description,
                    input.acceptance_criteria,
                    input.priority,
                    input.is_milestone,
                    self.clock.now(),
                ],
            )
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

    /// Returns up to `limit` unclaimed todo tasks whose dependencies are all done or
    /// canceled, ordered by priority then creation time. A parent task is ready regardless
    /// of its subtasks; dependencies order them when that matters. Milestones are never
    /// ready: a human signs one off by setting it done with `update`, and a canceled
    /// milestone keeps blocking the tasks that depend on it.
    pub fn list_ready(&self, project_id: &str, limit: u32) -> Result<Vec<Task>> {
        db::query_all(
            self.conn,
            concat!(
                "SELECT t.* FROM tasks t
                 WHERE t.project_id = ?1 AND ",
                ready!(),
                " ORDER BY t.priority, t.created_at LIMIT ?2"
            ),
            params![project_id, limit],
        )
    }

    /// Returns the milestones a human can sign off now: todo milestones whose prerequisites
    /// are all finished, ordered by priority then creation time.
    pub fn list_awaiting_sign_off(&self, project_id: &str) -> Result<Vec<Task>> {
        db::query_all(
            self.conn,
            concat!(
                "SELECT t.* FROM tasks t
                 WHERE t.project_id = ?1 AND t.status = 'todo' AND t.is_milestone = 1 AND ",
                prerequisites_finished!(),
                " ORDER BY t.priority, t.created_at"
            ),
            [project_id],
        )
    }

    /// Applies the `Some` fields of `input` in one statement and returns the updated task.
    ///
    /// Fields absent from `input` are never written, so a concurrent `claim` is not
    /// overwritten. A status change ends any lease, and a change to `Todo` also clears
    /// `claimed_by` so no agent is assigned any more. Entering `Done` stamps
    /// `completed_at` and leaving `Done` clears it. Setting the current status is not a
    /// change and keeps the lease. Fails with `InvalidInput` for `Active`, which only
    /// `claim` may set, and for a blank title. Fails with `Conflict` when it would sign off
    /// a milestone, by moving it to `Done`, while one of its prerequisites is unfinished,
    /// or would make an active task a milestone, which its agent could then complete.
    pub fn update(&self, id: &str, input: UpdateTask) -> Result<Task> {
        if input.status == Some(TaskStatus::Active) {
            return Err(Error::InvalidInput(
                "use claim to make a task active".into(),
            ));
        }
        if let Some(title) = &input.title {
            validate::non_blank("title", title)?;
        }
        let (set_description, description) = patch(input.description);
        let (set_criteria, criteria) = patch(input.acceptance_criteria);
        let (set_branch, branch) = patch(input.git_branch);
        let (set_worktree, worktree) = patch(input.git_worktree);
        // SET expressions read the row's old values, so `status` on the right-hand side is
        // the status before this update. The WHERE guard keeps a milestone from being active
        // and from moving to done while it has an unfinished prerequisite. A move to done
        // can only fail the second check, so the input names the reason.
        let conflict = if input.status == Some(TaskStatus::Done) {
            "sign-off rejected (a prerequisite is unfinished or is a canceled milestone)"
        } else {
            "cannot become a milestone while active (change its status first to end the lease)"
        };
        self.write_or_replay(
            concat!(
                "UPDATE tasks AS t SET
                    title = COALESCE(:title, title),
                    description = IIF(:set_description, :description, description),
                    acceptance_criteria = IIF(:set_criteria, :criteria, acceptance_criteria),
                    priority = COALESCE(:priority, priority),
                    is_milestone = COALESCE(:is_milestone, is_milestone),
                    git_branch = IIF(:set_branch, :branch, git_branch),
                    git_worktree = IIF(:set_worktree, :worktree, git_worktree),
                    status = COALESCE(:status, status),
                    claimed_by = IIF(:status = 'todo', NULL, claimed_by),
                    lease_id = IIF(COALESCE(:status, status) = status, lease_id, NULL),
                    lease_expires_at = IIF(COALESCE(:status, status) = status, lease_expires_at, NULL),
                    completed_at = CASE
                        WHEN COALESCE(:status, status) = status THEN completed_at
                        WHEN :status = 'done' THEN COALESCE(completed_at, :now)
                    END,
                    updated_at = :now
                 WHERE t.id = :id AND (
                    COALESCE(:is_milestone, t.is_milestone) = 0 OR (
                        COALESCE(:status, t.status) != 'active' AND (
                            COALESCE(:status, t.status) != 'done' OR t.status = 'done' OR ",
                prerequisites_finished!(),
                "))) RETURNING *"
            ),
            named_params! {
                ":title": input.title, ":set_description": set_description, ":description": description,
                ":set_criteria": set_criteria, ":criteria": criteria, ":priority": input.priority,
                ":is_milestone": input.is_milestone, ":set_branch": set_branch, ":branch": branch,
                ":set_worktree": set_worktree, ":worktree": worktree, ":status": input.status,
                ":now": self.clock.now(), ":id": id,
            },
            id,
            |_| false,
            |_| conflict,
        )
    }

    /// Deletes a task by ID and cascades to its dependency edges. Returns true if removed.
    /// Fails with `Conflict` while subtasks still reference the task, while an agent holds
    /// the task as active, or for a milestone that tasks depend on, because the cascade
    /// would release them.
    pub fn delete(&self, id: &str) -> Result<bool> {
        db::immediate(self.conn, || {
            let deleted = db::execute(
                self.conn,
                "DELETE FROM tasks WHERE id = ?1 AND status != 'active' AND NOT (
                    is_milestone = 1
                    AND EXISTS (SELECT 1 FROM task_dependencies WHERE depends_on_id = ?1)
                 )",
                [id],
            )?;
            match (deleted, self.lookup(id)?) {
                (1, _) => Ok(true),
                (_, None) => Ok(false),
                (_, Some(task)) => {
                    let reason = if task.status == TaskStatus::Active {
                        "is active (change its status first to end the lease)"
                    } else {
                        "is a milestone with dependents (remove those dependencies first)"
                    };
                    Err(Error::Conflict(format!("task '{id}' {reason}")))
                }
            }
        })
        .map_err(|e| e.still_referenced(format!("task '{id}' still has subtasks")))
    }

    /// Returns subtasks of a parent task, ordered by priority then creation time.
    pub fn list_subtasks(&self, parent_task_id: &str) -> Result<Vec<Task>> {
        db::query_all(
            self.conn,
            "SELECT * FROM tasks WHERE parent_task_id = ?1 ORDER BY priority, created_at",
            [parent_task_id],
        )
    }

    /// Looks a task up by its primary key, or returns `None` when no task has that ID.
    fn lookup(&self, id: &str) -> Result<Option<Task>> {
        db::query_opt(self.conn, "SELECT * FROM tasks WHERE id = ?1", [id])
    }

    /// Requires `parent_id` to name an existing task in `project_id`. Runs inside the create
    /// transaction before the insert, so a task can never name itself as its parent.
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

    /// Runs a guarded `UPDATE ... RETURNING *`. When the guard rejects the write, returns
    /// the current task if `replay` recognizes the call as a retry of a write that already
    /// succeeded, and otherwise `Conflict` with the reason `conflict` gives for that task.
    pub(super) fn write_or_replay(
        &self,
        sql: &str,
        params: impl Params,
        task_id: &str,
        replay: impl FnOnce(&Task) -> bool,
        conflict: impl FnOnce(&Task) -> &'static str,
    ) -> Result<Task> {
        if let Some(task) = db::query_opt(self.conn, sql, params)? {
            return Ok(task);
        }
        let task = self.find_by_id(task_id)?;
        if replay(&task) {
            return Ok(task);
        }
        Err(Error::Conflict(format!(
            "task '{task_id}' {}",
            conflict(&task)
        )))
    }
}

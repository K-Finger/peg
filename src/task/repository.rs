// Persistence layer for tasks. Owns the SQL for task CRUD on the `tasks` table and the
// helpers the other task files build on. `TaskRepository` gets its lease operations
// (claim, renew, release, complete, recovery) in `lease.rs` and its dependency edges and
// cycle detection in `dependency.rs`.

use rusqlite::{Connection, OptionalExtension, Params, named_params, params};

use crate::db::{self, FromRow, impl_from_row, patch};
use crate::error::{Error, Result};
use crate::project::repository::ProjectRepository;
use crate::time::{self, Clock};
use crate::validate;

use super::model::{CreateTask, Task, TaskStatus, UpdateTask};
use super::rules::{self, Candidate};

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

    /// Returns up to `limit` tasks an agent may claim under `rules::CLAIM_RULES`, in claim
    /// order: priority, then creation time. A parent task is ready regardless of its
    /// subtasks; dependencies order them when that matters.
    pub fn list_ready(&self, project_id: &str, limit: u32) -> Result<Vec<Task>> {
        // Only todo tasks can pass the claim rules, so the query fetches just those through
        // the board index. The rules still decide.
        self.filter_with_prerequisites(
            "SELECT * FROM tasks WHERE project_id = ?1 AND status = 'todo' ORDER BY priority, created_at",
            project_id,
            limit as usize,
            |candidate| rules::broken_rule(candidate).is_none(),
        )
    }

    /// Returns the milestones a human can sign off now: todo milestones whose prerequisites
    /// are all finished, ordered by priority then creation time.
    pub fn list_awaiting_sign_off(&self, project_id: &str) -> Result<Vec<Task>> {
        self.filter_with_prerequisites(
            "SELECT * FROM tasks WHERE project_id = ?1 AND status = 'todo' AND is_milestone = 1
             ORDER BY priority, created_at",
            project_id,
            usize::MAX,
            |candidate| rules::prerequisites_finished(candidate.prerequisites),
        )
    }

    /// Applies the `Some` fields of `input` and returns the updated task.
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
        // The check and the write share a write transaction, so the task cannot change
        // between them.
        db::immediate(self.conn, || {
            let task = self.find_by_id(id)?;
            self.check_milestone(&task, &input)?;
            let (set_description, description) = patch(input.description);
            let (set_criteria, criteria) = patch(input.acceptance_criteria);
            let (set_branch, branch) = patch(input.git_branch);
            let (set_worktree, worktree) = patch(input.git_worktree);
            // SET expressions read the row's old values, so `status` on the right-hand side
            // is the status before this update.
            db::query_one(
                self.conn,
                "UPDATE tasks SET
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
                 WHERE id = :id RETURNING *",
                named_params! {
                    ":title": input.title, ":set_description": set_description, ":description": description,
                    ":set_criteria": set_criteria, ":criteria": criteria, ":priority": input.priority,
                    ":is_milestone": input.is_milestone, ":set_branch": set_branch, ":branch": branch,
                    ":set_worktree": set_worktree, ":worktree": worktree, ":status": input.status,
                    ":now": self.clock.now(), ":id": id,
                },
            )
        })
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

    /// Runs `sql`, which selects candidate tasks of `project_id` in order, and returns the
    /// first `limit` of them that `keep` accepts once their prerequisites are loaded.
    /// Candidates are read one at a time, so the scan stops as soon as `limit` are kept.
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

    /// Rejects an `update` that would leave `task` an active milestone, which its agent
    /// could then complete, or sign a milestone off while a prerequisite is unfinished.
    fn check_milestone(&self, task: &Task, input: &UpdateTask) -> Result<()> {
        if !input.is_milestone.unwrap_or(task.is_milestone) {
            return Ok(());
        }
        let status = input.status.unwrap_or(task.status);
        let reason = if status == TaskStatus::Active {
            "cannot become a milestone while active (change its status first to end the lease)"
        } else if status == TaskStatus::Done
            && task.status != TaskStatus::Done
            && !rules::prerequisites_finished(&self.list_dependencies(&task.id)?)
        {
            "sign-off rejected (a prerequisite is unfinished or is a canceled milestone)"
        } else {
            return Ok(());
        };
        Err(Error::Conflict(format!("task '{}' {reason}", task.id)))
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

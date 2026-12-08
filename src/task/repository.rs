// Persistence layer for tasks and task dependencies. Owns all SQL that touches the `tasks`
// and `task_dependencies` tables. `TaskRepository` handles CRUD, atomic claiming, lease
// renewal, release, and validation, dependency management, and cycle detection.
//
// Lease timestamps come only from the server-side `Clock`. Agents never send timestamps,
// so clock skew between agent machines cannot extend or shorten a lease.

use rusqlite::{Connection, OptionalExtension, Params, named_params, params};

use crate::db::{self, impl_from_row, patch};
use crate::error::{Error, Result};
use crate::project::repository::ProjectRepository;
use crate::time::{self, Clock};
use crate::validate;

use super::model::{CreateTask, Task, TaskDependency, TaskStatus, UpdateTask};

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
impl_from_row!(TaskDependency {
    id,
    task_id,
    depends_on_id,
    created_at
});

/// Ready tasks an agent-facing caller should request per `list_ready` call.
pub const DEFAULT_READY_LIMIT: u32 = 10;

/// Longest lease a claim or renewal may ask for, in seconds (30 minutes). An agent that
/// needs longer renews before expiry, so a crashed agent holds a task for at most this long.
pub const MAX_LEASE_SECS: i64 = 30 * 60;

/// Expands to a SQL predicate that holds when every prerequisite of the task aliased `t`
/// is finished: done, or canceled unless it is a milestone. A canceled milestone keeps
/// blocking, so rejecting a sign-off never releases the work behind it. `ready!` and the
/// milestone sign-off guard in `update` share it.
macro_rules! prerequisites_finished {
    () => {
        "NOT EXISTS (
            SELECT 1 FROM task_dependencies td
            JOIN tasks dep ON dep.id = td.depends_on_id
            WHERE td.task_id = t.id AND dep.status != 'done'
              AND (dep.status != 'canceled' OR dep.is_milestone = 1)
        )"
    };
}

/// Expands to a SQL predicate that holds when an agent may claim the task aliased `t`: it
/// is todo, unclaimed, not a milestone, and every prerequisite is finished.
/// `list_ready`, `claim`, and `claim_next` share it so a claim re-checks readiness.
macro_rules! ready {
    () => {
        concat!(
            "t.status = 'todo' AND t.claimed_by IS NULL AND t.is_milestone = 0 AND ",
            prerequisites_finished!()
        )
    };
}

/// `TaskRepository` provides CRUD and coordination operations for tasks.
pub struct TaskRepository<'a> {
    conn: &'a Connection,
    clock: &'a dyn Clock,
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
                && let Some(existing) =
                    db::query_opt::<Task>(self.conn, "SELECT * FROM tasks WHERE id = ?1", [id])?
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
        db::query_opt(self.conn, "SELECT * FROM tasks WHERE id = ?1", [id])?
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

    /// Atomically claims a ready task for an agent and returns it with a fresh lease.
    ///
    /// The claim re-checks dependencies, so a dependency added after `list_ready` blocks it.
    /// A repeated claim by the agent that holds a live lease returns that lease unchanged,
    /// which makes a retry after a lost response safe. Fails with `InvalidInput` unless
    /// `lease_duration_secs` is between 1 and `MAX_LEASE_SECS`, and `NotFound` when the
    /// task does not exist.
    pub fn claim(&self, task_id: &str, agent_id: &str, lease_duration_secs: i64) -> Result<Task> {
        let now = self.clock.now();
        let expires_at = lease_expiry(now, lease_duration_secs)?;
        self.write_or_replay(
            concat!(
                "UPDATE tasks AS t
                 SET status = 'active', claimed_by = ?1, lease_id = ?2, lease_expires_at = ?3, updated_at = ?4
                 WHERE t.id = ?5 AND ",
                ready!(),
                " RETURNING *"
            ),
            params![agent_id, db::new_id(), expires_at, now, task_id],
            task_id,
            |t| t.status == TaskStatus::Active && t.claimed_by.as_deref() == Some(agent_id) && t.lease_expires_at > Some(now),
            not_claimable,
        )
        .map_err(|e| e.explain_foreign_key(unknown_agent(agent_id)))
    }

    /// Atomically claims the project's next ready task, the first one `list_ready` returns,
    /// under the agent-generated `lease_id`, or returns `None` when no task is ready.
    ///
    /// Agents calling this concurrently never contend for the same task. A retry with the
    /// same `lease_id` after a lost response returns the task that lease already holds
    /// instead of claiming another, so an agent generates a fresh UUID for each new claim.
    /// Fails with `InvalidInput` for a blank `lease_id`, a `lease_duration_secs` outside
    /// 1 to `MAX_LEASE_SECS`, or an unknown agent.
    pub fn claim_next(
        &self,
        project_id: &str,
        agent_id: &str,
        lease_id: &str,
        lease_duration_secs: i64,
    ) -> Result<Option<Task>> {
        validate::non_blank("lease id", lease_id)?;
        let now = self.clock.now();
        let expires_at = lease_expiry(now, lease_duration_secs)?;
        // The lookup and the claim share a write transaction, so concurrent retries of one
        // call cannot both claim a task.
        db::immediate(self.conn, || {
            self.check_agent(agent_id)?;
            let held = db::query_opt(
                self.conn,
                "SELECT * FROM tasks
                 WHERE claimed_by = ?1 AND lease_id = ?2 AND project_id = ?3
                   AND status = 'active' AND lease_expires_at > ?4",
                params![agent_id, lease_id, project_id, now],
            )?;
            if held.is_some() {
                return Ok(held);
            }
            db::query_opt(
                self.conn,
                concat!(
                    "UPDATE tasks
                     SET status = 'active', claimed_by = ?1, lease_id = ?2, lease_expires_at = ?3, updated_at = ?4
                     WHERE id = (
                        SELECT t.id FROM tasks t
                        WHERE t.project_id = ?5 AND ",
                    ready!(),
                    " ORDER BY t.priority, t.created_at LIMIT 1
                     ) RETURNING *"
                ),
                params![agent_id, lease_id, expires_at, now, project_id],
            )
        })
    }

    /// Extends a live lease to `lease_duration_secs` from now on the server clock and keeps
    /// its lease ID, so an agent can hold a task longer than one lease by renewing before
    /// expiry. Repeating a renewal extends the lease again. Fails with `Conflict` once the
    /// lease has expired or ended or when `agent_id` does not hold it, `NotFound` when the
    /// task does not exist, and `InvalidInput` unless `lease_duration_secs` is between 1
    /// and `MAX_LEASE_SECS`.
    pub fn renew(
        &self,
        task_id: &str,
        agent_id: &str,
        lease_id: &str,
        lease_duration_secs: i64,
    ) -> Result<Task> {
        let now = self.clock.now();
        let expires_at = lease_expiry(now, lease_duration_secs)?;
        self.write_or_replay(
            "UPDATE tasks SET lease_expires_at = ?1, updated_at = ?2
             WHERE id = ?3 AND status = 'active' AND claimed_by = ?4 AND lease_id = ?5
               AND lease_expires_at > ?2
             RETURNING *",
            params![expires_at, now, task_id, agent_id, lease_id],
            task_id,
            |_| false,
            |_| "lease renewal rejected (invalid or expired lease, or held by another agent)",
        )
    }

    /// Returns a leased task to todo and unassigns it, for an agent that cannot finish it.
    ///
    /// The holder may release an expired lease that recovery has not yet reclaimed, since
    /// no other agent can hold the task before then. Repeating a release returns the task
    /// unchanged while no lease holds it. Fails with `Conflict` when another lease or agent
    /// holds the task or this lease completed it, and `NotFound` when the task does not
    /// exist.
    pub fn release(&self, task_id: &str, agent_id: &str, lease_id: &str) -> Result<Task> {
        self.write_or_replay(
            "UPDATE tasks
             SET status = 'todo', claimed_by = NULL, lease_id = NULL, lease_expires_at = NULL, updated_at = ?1
             WHERE id = ?2 AND status = 'active' AND claimed_by = ?3 AND lease_id = ?4
             RETURNING *",
            params![self.clock.now(), task_id, agent_id, lease_id],
            task_id,
            |t| t.status != TaskStatus::Active && t.lease_id.as_deref() != Some(lease_id),
            |_| "release rejected (held by another lease or agent, or completed)",
        )
    }

    /// Completes an active task. Requires the current, unexpired lease and the agent that
    /// holds it, so a stale agent cannot complete a task that expired or moved to another
    /// agent, even when both present the same lease ID. A repeated completion by the agent
    /// and lease that completed the task returns the task unchanged.
    pub fn complete(&self, task_id: &str, agent_id: &str, lease_id: &str) -> Result<Task> {
        self.write_or_replay(
            "UPDATE tasks
             SET status = 'done', lease_expires_at = NULL, completed_at = ?1, updated_at = ?1
             WHERE id = ?2 AND status = 'active' AND claimed_by = ?3 AND lease_id = ?4
               AND lease_expires_at > ?1
             RETURNING *",
            params![self.clock.now(), task_id, agent_id, lease_id],
            task_id,
            |t| {
                t.status == TaskStatus::Done
                    && t.claimed_by.as_deref() == Some(agent_id)
                    && t.lease_id.as_deref() == Some(lease_id)
            },
            |_| "completion rejected (invalid or expired lease, or held by another agent)",
        )
    }

    /// Returns active tasks whose lease has expired to todo and unassigns them.
    /// A lease expires at `lease_expires_at`, the same instant `complete` stops accepting it.
    pub fn recover_expired_leases(&self) -> Result<u64> {
        let count = db::execute(
            self.conn,
            "UPDATE tasks
             SET status = 'todo', claimed_by = NULL, lease_id = NULL, lease_expires_at = NULL, updated_at = ?1
             WHERE status = 'active' AND lease_expires_at <= ?1",
            [self.clock.now()],
        )?;
        Ok(count as u64)
    }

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
            // the new edge would close a cycle.
            let cycle: bool = self.conn.prepare_cached(
                "WITH RECURSIVE upstream(id) AS (
                    SELECT ?1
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

    /// Returns all tasks that `task_id` depends on (prerequisites).
    pub fn list_dependencies(&self, task_id: &str) -> Result<Vec<Task>> {
        db::query_all(
            self.conn,
            "SELECT t.* FROM task_dependencies td
             JOIN tasks t ON t.id = td.depends_on_id
             WHERE td.task_id = ?1
             ORDER BY t.priority, t.created_at",
            [task_id],
        )
    }

    /// Returns all tasks that depend on `task_id` (dependents that this task blocks).
    pub fn list_dependents(&self, task_id: &str) -> Result<Vec<Task>> {
        db::query_all(
            self.conn,
            "SELECT t.* FROM task_dependencies td
             JOIN tasks t ON t.id = td.task_id
             WHERE td.depends_on_id = ?1
             ORDER BY t.priority, t.created_at",
            [task_id],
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
            match (deleted, self.find_by_id(id)) {
                (1, _) => Ok(true),
                (_, Err(Error::NotFound(_))) => Ok(false),
                (_, Err(e)) => Err(e),
                (_, Ok(task)) => {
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

    /// Requires `agent_id` to name a registered agent. The foreign key on `claimed_by` only
    /// rejects an unknown agent when a task is claimed, so `claim_next` checks up front.
    fn check_agent(&self, agent_id: &str) -> Result<()> {
        let registered: bool = self
            .conn
            .prepare_cached("SELECT EXISTS (SELECT 1 FROM agents WHERE id = ?1)")?
            .query_row([agent_id], |row| row.get(0))?;
        if registered {
            Ok(())
        } else {
            Err(Error::InvalidInput(unknown_agent(agent_id)))
        }
    }

    /// Runs a guarded `UPDATE ... RETURNING *`. When the guard rejects the write, returns
    /// the current task if `replay` recognizes the call as a retry of a write that already
    /// succeeded, and otherwise `Conflict` with the reason `conflict` gives for that task.
    fn write_or_replay(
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

/// Returns when a lease of `secs` seconds starting at `now` expires. Fails with
/// `InvalidInput` unless `secs` is between 1 and `MAX_LEASE_SECS`.
fn lease_expiry(now: i64, secs: i64) -> Result<i64> {
    if !(1..=MAX_LEASE_SECS).contains(&secs) {
        return Err(Error::InvalidInput(format!(
            "lease duration must be between 1 and {MAX_LEASE_SECS} seconds, got {secs}"
        )));
    }
    Ok(now + secs)
}

/// Names why `claim` rejected `task`, which was loaded after the claim's guard failed.
fn not_claimable(task: &Task) -> &'static str {
    if task.is_milestone {
        "is a milestone and waits for human sign-off"
    } else if task.status == TaskStatus::Todo {
        "waits on unfinished prerequisites"
    } else if task.status == TaskStatus::Active {
        "is already claimed"
    } else {
        "is not todo, and only todo tasks are claimable"
    }
}

/// Message for an agent ID that names no registered agent.
fn unknown_agent(agent_id: &str) -> String {
    format!("agent '{agent_id}' does not exist")
}

// Lease operations for tasks: claiming, renewing, releasing, completing, and recovering
// expired leases. These are `TaskRepository` methods, kept apart from the task CRUD in
// `repository.rs`.
//
// Lease timestamps come only from the server-side `Clock`. Agents never send timestamps,
// so clock skew between agent machines cannot extend or shorten a lease.

use rusqlite::params;

use crate::db;
use crate::error::{Error, Result};
use crate::validate;

use super::model::{Lease, Task, TaskStatus};
use super::repository::{MAX_LEASE_SECS, TaskRepository};
use super::rules::{self, Candidate};

impl TaskRepository<'_> {
    /// Atomically claims a task for an agent and returns it with a fresh lease. The claim
    /// rules are checked in the same write transaction as the claim, so a dependency added
    /// after `list_ready` blocks it.
    ///
    /// A repeated claim by the agent that holds a live lease returns that lease unchanged,
    /// which makes a retry after a lost response safe. Fails with `Conflict` naming the
    /// first claim rule the task breaks, `InvalidInput` unless `lease_duration_secs` is
    /// between 1 and `MAX_LEASE_SECS` or for an unknown agent, and `NotFound` when the task
    /// does not exist.
    pub fn claim(&self, task_id: &str, agent_id: &str, lease_duration_secs: i64) -> Result<Task> {
        let now = self.clock.now();
        let expires_at = lease_expiry(now, lease_duration_secs)?;
        db::immediate(self.conn, || {
            let task = self.find_by_id(task_id)?;
            let retry = task.status == TaskStatus::Active
                && task.claimed_by.as_deref() == Some(agent_id)
                && task.lease_expires_at > Some(now);
            if retry {
                return Ok(task);
            }
            let prerequisites = self.list_dependencies(task_id)?;
            let candidate = Candidate {
                task: &task,
                prerequisites: &prerequisites,
            };
            if let Some(rule) = rules::broken_rule(&candidate) {
                return Err(Error::Conflict(format!("task '{task_id}' {}", rule.reason)));
            }
            self.start_lease(task_id, agent_id, &db::new_id(), expires_at, now)
        })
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
        // The lookup, the rule checks, and the claim share a write transaction, so
        // concurrent claims cannot take the same task.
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
            let Some(task) = self.list_ready(project_id, 1)?.pop() else {
                return Ok(None);
            };
            self.start_lease(&task.id, agent_id, lease_id, expires_at, now)
                .map(Some)
        })
    }

    /// Extends a live lease to `lease_duration_secs` from now on the server clock and keeps
    /// its lease ID, so an agent can hold a task longer than one lease by renewing before
    /// expiry. Repeating a renewal extends the lease again. Fails with `Conflict` once the
    /// lease has expired or ended or when its agent does not hold it, `NotFound` when the
    /// task does not exist, and `InvalidInput` unless `lease_duration_secs` is between 1
    /// and `MAX_LEASE_SECS`.
    pub fn renew(&self, lease: Lease<'_>, lease_duration_secs: i64) -> Result<Task> {
        let now = self.clock.now();
        let expires_at = lease_expiry(now, lease_duration_secs)?;
        self.write_or_replay(
            "UPDATE tasks SET lease_expires_at = ?1, updated_at = ?2
             WHERE id = ?3 AND status = 'active' AND claimed_by = ?4 AND lease_id = ?5
               AND lease_expires_at > ?2
             RETURNING *",
            params![
                expires_at,
                now,
                lease.task_id,
                lease.agent_id,
                lease.lease_id
            ],
            lease.task_id,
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
    pub fn release(&self, lease: Lease<'_>) -> Result<Task> {
        self.write_or_replay(
            "UPDATE tasks
             SET status = 'todo', claimed_by = NULL, lease_id = NULL, lease_expires_at = NULL, updated_at = ?1
             WHERE id = ?2 AND status = 'active' AND claimed_by = ?3 AND lease_id = ?4
             RETURNING *",
            params![self.clock.now(), lease.task_id, lease.agent_id, lease.lease_id],
            lease.task_id,
            |t| t.status != TaskStatus::Active && t.lease_id.as_deref() != Some(lease.lease_id),
            |_| "release rejected (held by another lease or agent, or completed)",
        )
    }

    /// Completes an active task. Requires the current, unexpired lease and the agent that
    /// holds it, so a stale agent cannot complete a task that expired or moved to another
    /// agent, even when both present the same lease ID. A repeated completion by the agent
    /// and lease that completed the task returns the task unchanged.
    pub fn complete(&self, lease: Lease<'_>) -> Result<Task> {
        self.write_or_replay(
            "UPDATE tasks
             SET status = 'done', lease_expires_at = NULL, completed_at = ?1, updated_at = ?1
             WHERE id = ?2 AND status = 'active' AND claimed_by = ?3 AND lease_id = ?4
               AND lease_expires_at > ?1
             RETURNING *",
            params![
                self.clock.now(),
                lease.task_id,
                lease.agent_id,
                lease.lease_id
            ],
            lease.task_id,
            |t| {
                t.status == TaskStatus::Done
                    && t.claimed_by.as_deref() == Some(lease.agent_id)
                    && t.lease_id.as_deref() == Some(lease.lease_id)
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

    /// Makes `task_id` active under a new lease. Callers check the claim rules first, in
    /// the same transaction.
    fn start_lease(
        &self,
        task_id: &str,
        agent_id: &str,
        lease_id: &str,
        expires_at: i64,
        now: i64,
    ) -> Result<Task> {
        db::query_one(
            self.conn,
            "UPDATE tasks
             SET status = 'active', claimed_by = ?1, lease_id = ?2, lease_expires_at = ?3, updated_at = ?4
             WHERE id = ?5 RETURNING *",
            params![agent_id, lease_id, expires_at, now, task_id],
        )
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

/// Message for an agent ID that names no registered agent.
fn unknown_agent(agent_id: &str) -> String {
    format!("agent '{agent_id}' does not exist")
}

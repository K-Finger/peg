// `lease.rs` adds the lease methods to `TaskRepository`: claim, renew, release, complete, and
// expired-lease recovery. Lease timestamps come only from the server `Clock`, so clock skew
// between agent machines cannot extend or shorten a lease.

use rusqlite::params;
use serde_json::json;

use crate::db;
use crate::error::{Error, Result};
use crate::validate;

use super::history::SYSTEM_ACTOR;
use super::model::{Actor, EventType, Lease, Task, TaskStatus};
use super::repository::{MAX_LEASE_SECS, TaskRepository};
use super::rules::{self, Candidate};

impl TaskRepository<'_> {
    /// Claims `task_id` for `agent_id` under a new lease, checking `CLAIM_RULES` in the same
    /// transaction. A retry by the current holder returns its live lease unchanged. Fails with
    /// `Conflict` naming the broken rule, `InvalidInput` for a lease outside
    /// 1..=`MAX_LEASE_SECS` or an unknown agent, and `NotFound` for a missing task.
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

    /// Claims the first task `list_ready` returns under `lease_id`, or returns `None` when
    /// none is ready. A retry with the same `lease_id` returns the task it already holds,
    /// so each new claim needs a fresh UUID. Fails with `InvalidInput` for a blank `lease_id`,
    /// a lease outside 1..=`MAX_LEASE_SECS`, or an unknown agent.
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
        // One write transaction keeps concurrent claims from taking the same task.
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

    /// Extends a live lease to expire `lease_duration_secs` from now, keeping its lease ID.
    /// Each repeat extends it again. Fails with `Conflict` when the lease expired, ended, or
    /// belongs to another agent, `NotFound` for a missing task, and `InvalidInput` for a lease
    /// outside 1..=`MAX_LEASE_SECS`.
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
            // Renewals are heartbeats, too frequent to be worth a history entry.
            |_| Ok(()),
        )
    }

    /// Returns a leased task to ready and unassigns it. The holder may release an expired
    /// lease that recovery has not reclaimed, since no other agent can claim the task first.
    /// Repeating a release returns the task unchanged while no lease holds it. Fails with
    /// `Conflict` when another lease or agent holds the task or this lease completed it, and
    /// `NotFound` for a missing task.
    pub fn release(&self, lease: Lease<'_>) -> Result<Task> {
        self.write_or_replay(
            "UPDATE tasks
             SET status = 'ready', claimed_by = NULL, lease_id = NULL, lease_expires_at = NULL, updated_at = ?1
             WHERE id = ?2 AND status = 'active' AND claimed_by = ?3 AND lease_id = ?4
             RETURNING *",
            params![self.clock.now(), lease.task_id, lease.agent_id, lease.lease_id],
            lease.task_id,
            |t| t.status != TaskStatus::Active && t.lease_id.as_deref() != Some(lease.lease_id),
            |_| "release rejected (held by another lease or agent, or completed)",
            |t| {
                let detail = json!({ "lease_id": lease.lease_id });
                self.record(&lease_holder(lease), t, EventType::TaskReleased, detail)
            },
        )
    }

    /// Marks an active task done. Repeating a completion with the same agent and lease returns
    /// the task unchanged. Fails with `Conflict` unless the lease is unexpired and held by
    /// `lease.agent_id`, so a stale agent cannot complete a reassigned task even with the same
    /// lease ID, and `NotFound` for a missing task.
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
            |t| {
                let detail = json!({ "lease_id": lease.lease_id });
                self.record(&lease_holder(lease), t, EventType::TaskCompleted, detail)
            },
        )
    }

    /// Returns expired active tasks to ready, unassigns them, and returns how many it reset.
    /// A lease expires at `lease_expires_at`, the instant `complete` stops accepting it. Each
    /// reset task gets a `lease_expired` event naming the agent that lost it.
    pub fn recover_expired_leases(&self) -> Result<u64> {
        let now = self.clock.now();
        db::immediate(self.conn, || {
            // Both statements match the same rows: the write lock keeps the set from changing.
            db::execute(
                self.conn,
                "INSERT INTO events (project_id, task_id, actor, event_type, detail, created_at)
                 SELECT project_id, id, ?2, 'lease_expired',
                        json_object('agent_id', claimed_by, 'lease_id', lease_id, 'expires_at', lease_expires_at),
                        ?1
                 FROM tasks WHERE status = 'active' AND lease_expires_at <= ?1",
                params![now, SYSTEM_ACTOR],
            )?;
            let count = db::execute(
                self.conn,
                "UPDATE tasks
                 SET status = 'ready', claimed_by = NULL, lease_id = NULL, lease_expires_at = NULL, updated_at = ?1
                 WHERE status = 'active' AND lease_expires_at <= ?1",
                [now],
            )?;
            Ok(count as u64)
        })
    }

    /// Makes `task_id` active under a new lease. Callers check `CLAIM_RULES` first in the same
    /// transaction.
    fn start_lease(
        &self,
        task_id: &str,
        agent_id: &str,
        lease_id: &str,
        expires_at: i64,
        now: i64,
    ) -> Result<Task> {
        let task = db::query_one(
            self.conn,
            "UPDATE tasks
             SET status = 'active', claimed_by = ?1, lease_id = ?2, lease_expires_at = ?3, updated_at = ?4
             WHERE id = ?5 RETURNING *",
            params![agent_id, lease_id, expires_at, now, task_id],
        )?;
        let detail = json!({ "lease_id": lease_id, "expires_at": expires_at });
        let agent = Actor::Agent(agent_id.to_owned());
        self.record(&agent, &task, EventType::TaskClaimed, detail)?;
        Ok(task)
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

/// The agent holding `lease`, whom history credits for its release or completion.
fn lease_holder(lease: Lease<'_>) -> Actor {
    Actor::Agent(lease.agent_id.to_owned())
}

/// Message for an agent ID that names no registered agent.
fn unknown_agent(agent_id: &str) -> String {
    format!("agent '{agent_id}' does not exist")
}

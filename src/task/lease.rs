//! [`TaskRepository`] manages worker leases for the CLI. Each write reads the repository clock
//! after acquiring the write lock so ownership checks use the time of the decision.

use rusqlite::params;
use serde_json::json;

use crate::db;
use crate::error::{Detail, Error, Result};
use crate::validate;

use super::history::SYSTEM_ACTOR;
use super::model::{Actor, EventType, Lease, LeaseState, Task, TaskStatus};
use super::repository::{MAX_LEASE_SECS, TaskRepository};
use super::rules::{self, CLAIM_RULES, Candidate};

/// `LeaseDecision` is what a lease operation does with the task it loaded: store a new row,
/// return the stored row as a replay of an applied call, or reject with a reason.
type LeaseDecision = std::result::Result<Option<Task>, &'static str>;

impl TaskRepository<'_> {
    /// Resumes the oldest live assignment in this project or claims ready work in the same transaction.
    pub fn resume_or_claim(
        &self,
        project_id: &str,
        agent_id: &str,
        seconds: i64,
    ) -> Result<Option<Task>> {
        check_lease_secs(seconds)?;
        db::immediate(self.conn, || {
            let now = self.clock.now();
            self.recover_at(now)?;
            if let Some(task) = db::query_opt(self.conn,
                "SELECT * FROM tasks WHERE claimed_by = ?1 AND status = 'active' AND project_id = ?2
                 ORDER BY created_at, id LIMIT 1", params![agent_id, project_id])? {
                return Ok(Some(task));
            }
            self.claim_next(project_id, agent_id, &db::new_id(), seconds)
        })
    }

    /// Claims `task_id` for `agent_id` under a new lease, checking `CLAIM_RULES` in the same
    /// transaction after recovering expired leases. A retry by the current holder returns its
    /// live lease unchanged. Fails with `Conflict` naming the broken rule, `InvalidInput` for a
    /// lease outside 1..=`MAX_LEASE_SECS` or an unknown agent, and `NotFound` for a missing task.
    pub fn claim(&self, task_id: &str, agent_id: &str, lease_duration_secs: i64) -> Result<Task> {
        check_lease_secs(lease_duration_secs)?;
        db::immediate(self.conn, || {
            let now = self.clock.now();
            self.recover_at(now)?;
            let task = self.find_by_id(task_id)?;
            if task.status == TaskStatus::Active && task.claimed_by.as_deref() == Some(agent_id) {
                return Ok(task);
            }
            let candidate = Candidate {
                task: &task,
                prerequisites: &self.list_dependencies(task_id)?,
            };
            if let Some(rule) = rules::broken_rule(&CLAIM_RULES, &candidate) {
                return Err(Error::Conflict(Detail::task(task_id, rule.reason)));
            }
            let expires_at = now + lease_duration_secs;
            self.start_lease(task_id, agent_id, &db::new_id(), expires_at, now)
        })
        .map_err(|e| e.explain_foreign_key(unknown_agent(agent_id)))
    }

    /// Claims the first task `list_ready` returns under `lease_id`, or returns `None` when
    /// none is ready. A retry with the same `lease_id` returns the task it still holds, so each
    /// new claim needs a fresh UUID. Fails with `Conflict` when `lease_id` was already used for
    /// a lease that ended or is in another project, and `InvalidInput` for a blank `lease_id`,
    /// a lease outside 1..=`MAX_LEASE_SECS`, or an unknown agent.
    pub fn claim_next(
        &self,
        project_id: &str,
        agent_id: &str,
        lease_id: &str,
        lease_duration_secs: i64,
    ) -> Result<Option<Task>> {
        validate::non_blank("lease id", lease_id)?;
        check_lease_secs(lease_duration_secs)?;
        // One write transaction keeps concurrent claims from taking the same task.
        db::immediate(self.conn, || {
            let now = self.clock.now();
            self.check_agent(agent_id)?;
            if let Some(task) = self.find_by_lease(agent_id, lease_id)? {
                return self.replay_claim(task, project_id, agent_id, lease_id, now);
            }
            // Release, review and recovery clear the task's lease. Its claim event survives.
            let used: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM events WHERE event_type = 'task_claimed'
                 AND agent_id = ?1 AND json_extract(detail, '$.lease_id') = ?2)",
                params![agent_id, lease_id],
                |row| row.get(0),
            )?;
            if used {
                return Err(Error::Conflict(
                    "request ID already used for an ended lease".into(),
                ));
            }
            self.recover_at(now)?;
            let Some(task) = self.list_ready(project_id, 1)?.pop() else {
                return Ok(None);
            };
            let expires_at = now + lease_duration_secs;
            self.start_lease(&task.id, agent_id, lease_id, expires_at, now)
                .map(Some)
        })
    }

    /// Extends a live lease to expire `lease_duration_secs` from now, keeping its lease ID.
    /// Each repeat extends it again. Fails with `Conflict` when the lease expired, ended, or
    /// belongs to another agent, `NotFound` for a missing task, and `InvalidInput` for a lease
    /// outside 1..=`MAX_LEASE_SECS`.
    pub fn renew(&self, lease: Lease<'_>, lease_duration_secs: i64) -> Result<Task> {
        check_lease_secs(lease_duration_secs)?;
        // Renewals extend task ownership without adding periodic entries to task history.
        self.with_lease(lease, None, |task, state, now| match state {
            LeaseState::Live => Ok(Some(Task {
                lease_expires_at: Some(now + lease_duration_secs),
                updated_at: now,
                ..task
            })),
            LeaseState::Expired => Err("lease renewal rejected (lease expired)"),
            _ => Err("lease renewal rejected (lease ended or held by another agent)"),
        })
    }

    /// Returns a leased task to ready and unassigns it. The holder may release an expired
    /// lease that recovery has not reclaimed, since no other agent can claim the task first.
    /// Repeating a release returns the task unchanged while no lease holds it. Fails with
    /// `Conflict` when another lease or agent holds the task or this lease completed it, and
    /// `NotFound` for a missing task.
    pub fn release(&self, lease: Lease<'_>) -> Result<Task> {
        let event = Some(EventType::TaskReleased);
        self.with_lease(lease, event, |task, state, now| match state {
            LeaseState::Live | LeaseState::Expired => Ok(Some(Task {
                status: TaskStatus::Ready,
                claimed_by: None,
                lease_id: None,
                lease_expires_at: None,
                updated_at: now,
                ..task
            })),
            LeaseState::Ended => Ok(None),
            LeaseState::CompletedByThis => Err("release rejected (this lease completed it)"),
            LeaseState::HeldByOther => Err("release rejected (held by another lease or agent)"),
        })
    }

    /// Marks an active task done. Repeating a completion with the same agent and lease returns
    /// the task unchanged. Fails with `Conflict` unless the lease is live, so a stale agent
    /// cannot complete a reassigned task even with the same lease ID, and `NotFound` for a
    /// missing task.
    pub fn complete(&self, lease: Lease<'_>) -> Result<Task> {
        let event = Some(EventType::TaskCompleted);
        self.with_lease(lease, event, |task, state, now| match state {
            LeaseState::Live => Ok(Some(Task {
                status: TaskStatus::Done,
                lease_expires_at: None,
                completed_at: Some(now),
                updated_at: now,
                ..task
            })),
            LeaseState::CompletedByThis => Ok(None),
            LeaseState::Expired => Err("completion rejected (lease expired)"),
            _ => Err("completion rejected (lease ended or held by another agent)"),
        })
    }

    /// Returns expired active tasks to ready, unassigns them, and returns how many it reset.
    /// Takes the write lock only when a lease has expired, so read-only commands and the
    /// board can call it on every load without contending with agents.
    pub fn recover_expired_leases(&self) -> Result<u64> {
        let expired: bool = self
            .conn
            .prepare_cached(
                "SELECT EXISTS (
                    SELECT 1 FROM tasks WHERE status = 'active' AND lease_expires_at <= ?1
                 )",
            )?
            .query_row([self.clock.now()], |row| row.get(0))?;
        if !expired {
            return Ok(0);
        }
        db::immediate(self.conn, || self.recover_at(self.clock.now()))
    }

    /// Resets every active task whose lease expired at or before `now`, recording a
    /// `lease_expired` event naming the agent that lost each one. A lease expires at
    /// `lease_expires_at`, the instant `complete` stops accepting it. Callers hold the write
    /// lock, so both statements match the same rows.
    fn recover_at(&self, now: i64) -> Result<u64> {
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
    }

    /// Answers a `claim_next` whose `lease_id` already names `task`: the task while that lease
    /// is live in `project_id`, and `Conflict` otherwise, so a late duplicate request never
    /// claims a second task.
    fn replay_claim(
        &self,
        task: Task,
        project_id: &str,
        agent_id: &str,
        lease_id: &str,
        now: i64,
    ) -> Result<Option<Task>> {
        let lease = Lease {
            task_id: &task.id,
            agent_id,
            lease_id,
        };
        if task.project_id == project_id && task.lease_state(lease, now) == LeaseState::Live {
            return Ok(Some(task));
        }
        Err(Error::Conflict(
            format!("lease id '{lease_id}' was already used (claim again with a fresh one)").into(),
        ))
    }

    /// Loads `lease.task_id`, classifies it against `lease`, and applies `decide`'s choice in
    /// one write transaction: `Some(task)` stores `task` and records `event` for the lease's
    /// agent, `None` returns the stored task as a replay, and a reason fails with `Conflict`.
    fn with_lease(
        &self,
        lease: Lease<'_>,
        event: Option<EventType>,
        decide: impl FnOnce(Task, LeaseState, i64) -> LeaseDecision,
    ) -> Result<Task> {
        db::immediate(self.conn, || {
            let now = self.clock.now();
            let task = self.find_by_id(lease.task_id)?;
            let state = task.lease_state(lease, now);
            match decide(task.clone(), state, now) {
                Ok(Some(next)) => {
                    let stored = self.write(&next)?;
                    if let Some(event_type) = event {
                        let holder = Actor::Agent(lease.agent_id.to_owned());
                        let detail = json!({ "lease_id": lease.lease_id });
                        self.record(&holder, &stored, event_type, detail)?;
                    }
                    Ok(stored)
                }
                Ok(None) => Ok(task),
                Err(reason) => Err(Error::Conflict(Detail::task(lease.task_id, reason))),
            }
        })
    }

    /// Returns the task `agent_id` claimed under `lease_id`, whatever its state now.
    fn find_by_lease(&self, agent_id: &str, lease_id: &str) -> Result<Option<Task>> {
        db::query_opt(
            self.conn,
            "SELECT * FROM tasks WHERE lease_id = ?2 AND claimed_by = ?1",
            params![agent_id, lease_id],
        )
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
        let agent = Actor::Agent(agent_id.to_owned());
        let detail = json!({ "lease_id": lease_id, "expires_at": expires_at });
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

/// Fails with `InvalidInput` unless `secs` is between 1 and `MAX_LEASE_SECS`.
fn check_lease_secs(secs: i64) -> Result<()> {
    if !(1..=MAX_LEASE_SECS).contains(&secs) {
        return Err(Error::InvalidInput(
            format!("lease duration must be between 1 and {MAX_LEASE_SECS} seconds, got {secs}")
                .into(),
        ));
    }
    Ok(())
}

/// Detail for an agent ID that names no registered agent.
fn unknown_agent(agent_id: &str) -> Detail {
    Detail::agent(agent_id, "does not exist")
}

//! [`AgentRepository`] stores agent identities, capabilities, and heartbeats. Worker commands use
//! it to resolve the agent that holds a lease.

use rusqlite::{Connection, params};

use crate::db::{self, impl_from_row};
use crate::error::{Detail, Error, Result};
use crate::time::{self, Clock};
use crate::validate;

use super::model::{Agent, RegisterAgent};

impl_from_row!(Agent {
    id,
    name,
    machine,
    token_budget,
    execution_limit,
    status,
    last_heartbeat_at,
    created_at
});

const ADD_CAPABILITY: &str = "INSERT OR IGNORE INTO capabilities (name) VALUES (?1)";
const LINK_CAPABILITY: &str =
    "INSERT OR IGNORE INTO agent_capabilities (agent_id, capability_name) VALUES (?1, ?2)";

/// [`AgentRepository`] provides CRUD and lifecycle operations for agents.
pub struct AgentRepository<'a> {
    conn: &'a Connection,
    clock: &'a dyn Clock,
}

impl<'a> AgentRepository<'a> {
    /// Creates an agent repository that timestamps heartbeats with the system clock.
    pub fn new(conn: &'a Connection) -> Self {
        Self::with_clock(conn, &time::SYSTEM)
    }

    /// Creates an agent repository that timestamps registrations and heartbeats with `clock`.
    pub fn with_clock(conn: &'a Connection, clock: &'a dyn Clock) -> Self {
        Self { conn, clock }
    }

    /// Registers an agent with exactly the declared capabilities in one transaction.
    ///
    /// Re-registering a name from the same machine counts as a restart: it keeps the ID,
    /// replaces limits and capabilities, and records a heartbeat. Fails with `Conflict` when
    /// another machine owns the name, and with `InvalidInput` for a blank name, machine, or
    /// capability, or a non-positive limit. Requiring the machine stops two agents from
    /// sharing a name by omitting it.
    pub fn register(&self, input: RegisterAgent) -> Result<Agent> {
        validate::non_blank("agent name", &input.name)?;
        validate::non_blank("machine", &input.machine)?;
        for cap in &input.capabilities {
            validate::non_blank("capability", cap)?;
        }
        validate::positive("token budget", input.token_budget)?;
        validate::positive("execution limit", input.execution_limit)?;
        db::immediate(self.conn, || {
            let agent: Agent = db::query_opt(
                self.conn,
                "INSERT INTO agents (id, name, machine, token_budget, execution_limit, last_heartbeat_at, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
                 ON CONFLICT (name) DO UPDATE SET
                    token_budget = excluded.token_budget,
                    execution_limit = excluded.execution_limit,
                    status = 'online',
                    last_heartbeat_at = excluded.last_heartbeat_at
                 WHERE agents.machine = excluded.machine
                 RETURNING *",
                params![db::new_id(), input.name, input.machine, input.token_budget, input.execution_limit, self.clock.now()],
            )?
            .ok_or_else(|| Error::Conflict(format!("agent name '{}' is registered from another machine", input.name).into()))?;
            db::execute(
                self.conn,
                "DELETE FROM agent_capabilities WHERE agent_id = ?1",
                [&agent.id],
            )?;
            for cap in &input.capabilities {
                db::execute(self.conn, ADD_CAPABILITY, [cap])?;
                db::execute(self.conn, LINK_CAPABILITY, [&agent.id, cap])?;
            }
            Ok(agent)
        })
    }

    /// Records a heartbeat at the server's current time and marks the agent online.
    pub fn heartbeat(&self, id: &str) -> Result<()> {
        let updated = db::execute(
            self.conn,
            "UPDATE agents SET last_heartbeat_at = ?1, status = 'online' WHERE id = ?2",
            params![self.clock.now(), id],
        )?;
        if updated == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }

    /// Finds an agent by its primary key.
    pub fn find_by_id(&self, id: &str) -> Result<Agent> {
        self.lookup(id)?.ok_or_else(|| not_found(id))
    }

    /// Finds an agent by its unique name.
    pub fn find_by_name(&self, name: &str) -> Result<Agent> {
        db::query_opt(self.conn, "SELECT * FROM agents WHERE name = ?1", [name])?
            .ok_or_else(|| Error::NotFound(format!("agent with name '{name}'").into()))
    }

    /// Returns all registered agents, ordered by name.
    pub fn list(&self) -> Result<Vec<Agent>> {
        db::query_all(self.conn, "SELECT * FROM agents ORDER BY name", [])
    }

    /// Returns the capability names assigned to an agent.
    pub fn list_capabilities(&self, agent_id: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT capability_name FROM agent_capabilities WHERE agent_id = ?1 ORDER BY capability_name",
        )?;
        let caps = stmt
            .query_map([agent_id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(caps)
    }

    /// Returns agents that have a specific capability, ordered by name.
    pub fn list_by_capability(&self, capability: &str) -> Result<Vec<Agent>> {
        db::query_all(
            self.conn,
            "SELECT a.* FROM agents a
             JOIN agent_capabilities ac ON ac.agent_id = a.id
             WHERE ac.capability_name = ?1
             ORDER BY a.name",
            [capability],
        )
    }

    /// Marks online agents offline when their last heartbeat is more than `threshold_secs`
    /// behind the server clock, and returns how many changed. Fails with `InvalidInput`
    /// unless `threshold_secs` is positive.
    pub fn mark_stale_offline(&self, threshold_secs: i64) -> Result<u64> {
        validate::positive("stale threshold", Some(threshold_secs))?;
        let cutoff = self.clock.now().saturating_sub(threshold_secs);
        let count = db::execute(
            self.conn,
            "UPDATE agents SET status = 'offline' WHERE status = 'online' AND last_heartbeat_at < ?1",
            [cutoff],
        )?;
        Ok(count as u64)
    }

    /// Deletes an agent and its `agent_capabilities` rows, returning true if it existed.
    /// Its tasks keep their state and lose `claimed_by`. Fails with `Conflict` while the
    /// agent holds a lease on an active task.
    pub fn delete(&self, id: &str) -> Result<bool> {
        db::immediate(self.conn, || {
            let deleted = db::execute(
                self.conn,
                "DELETE FROM agents WHERE id = ?1 AND NOT EXISTS (
                    SELECT 1 FROM tasks WHERE claimed_by = ?1 AND status = 'active'
                 )",
                [id],
            )?;
            match (deleted, self.lookup(id)?) {
                (1, _) => Ok(true),
                (_, None) => Ok(false),
                (_, Some(_)) => Err(Error::Conflict(Detail::agent(
                    id,
                    "holds a lease on an active task",
                ))),
            }
        })
    }

    /// Looks up an agent by primary key, returning `None` when none matches.
    fn lookup(&self, id: &str) -> Result<Option<Agent>> {
        db::query_opt(self.conn, "SELECT * FROM agents WHERE id = ?1", [id])
    }
}

fn not_found(id: &str) -> Error {
    Error::NotFound(Detail::agent(id, ""))
}

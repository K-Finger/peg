// Persistence layer for agents and their capabilities. Owns all SQL that touches the
// `agents`, `capabilities`, and `agent_capabilities` tables. `AgentRepository` handles
// registration, heartbeats, capability management, and stale agent detection.

use rusqlite::{Connection, params};

use crate::db::{self, impl_from_row};
use crate::error::{Error, Result};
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

/// `AgentRepository` provides CRUD and lifecycle operations for agents.
pub struct AgentRepository<'a> {
    conn: &'a Connection,
    clock: &'a dyn Clock,
}

impl<'a> AgentRepository<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self::with_clock(conn, &time::SYSTEM)
    }

    pub fn with_clock(conn: &'a Connection, clock: &'a dyn Clock) -> Self {
        Self { conn, clock }
    }

    /// Registers an agent with exactly the declared capabilities, in one transaction.
    ///
    /// Registering an existing name from the same machine is treated as a retry or restart
    /// of that agent: it keeps the agent's ID, replaces its limits and capabilities, and
    /// records a heartbeat. Fails with `Conflict` when the name belongs to another machine,
    /// and with `InvalidInput` for a blank name, machine, or capability or a non-positive
    /// limit. The machine is required so two agents cannot share a name by omitting it.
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
            .ok_or_else(|| Error::Conflict(format!("agent name '{}' is registered from another machine", input.name)))?;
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
        db::query_opt(self.conn, "SELECT * FROM agents WHERE id = ?1", [id])?
            .ok_or_else(|| not_found(id))
    }

    /// Finds an agent by its unique name.
    pub fn find_by_name(&self, name: &str) -> Result<Agent> {
        db::query_opt(self.conn, "SELECT * FROM agents WHERE name = ?1", [name])?
            .ok_or_else(|| Error::NotFound(format!("agent with name '{name}'")))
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
    /// older than the server clock. Returns the number of agents marked offline.
    /// Fails with `InvalidInput` unless `threshold_secs` is positive.
    pub fn mark_stale_offline(&self, threshold_secs: i64) -> Result<u64> {
        if threshold_secs <= 0 {
            return Err(Error::InvalidInput(format!(
                "stale threshold must be positive, got {threshold_secs}"
            )));
        }
        let cutoff = self.clock.now().saturating_sub(threshold_secs);
        let count = db::execute(
            self.conn,
            "UPDATE agents SET status = 'offline' WHERE status = 'online' AND last_heartbeat_at < ?1",
            [cutoff],
        )?;
        Ok(count as u64)
    }

    /// Deletes an agent by ID and cascades to `agent_capabilities`. Returns true if removed.
    /// Tasks the agent finished or was assigned keep their state and lose `claimed_by`.
    /// Fails with `Conflict` while the agent holds a lease on an active task.
    pub fn delete(&self, id: &str) -> Result<bool> {
        db::immediate(self.conn, || {
            let deleted = db::execute(
                self.conn,
                "DELETE FROM agents WHERE id = ?1 AND NOT EXISTS (
                    SELECT 1 FROM tasks WHERE claimed_by = ?1 AND status = 'active'
                 )",
                [id],
            )?;
            match (deleted, self.find_by_id(id)) {
                (1, _) => Ok(true),
                (_, Err(Error::NotFound(_))) => Ok(false),
                (_, Err(e)) => Err(e),
                (_, Ok(_)) => Err(Error::Conflict(format!(
                    "agent '{id}' holds a lease on an active task"
                ))),
            }
        })
    }
}

fn not_found(id: &str) -> Error {
    Error::NotFound(format!("agent '{id}'"))
}
